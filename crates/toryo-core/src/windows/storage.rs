use super::{hresult_error, null, null_mut, wide};
use crate::RunContext;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, SetEntriesInAclW, EXPLICIT_ACCESS_W, GRANT_ACCESS, TRUSTEE_IS_SID,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, GetAppContainerFolderPath,
};
use windows_sys::Win32::Security::{
    FreeSid, GetTokenInformation, InitializeSecurityDescriptor, SetSecurityDescriptorControl,
    SetSecurityDescriptorDacl, TokenUser, PSID, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
    SE_DACL_PROTECTED, SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ALL_ACCESS,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE,
    FILE_GENERIC_READ,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};

pub(super) struct Profile(PSID);

impl Profile {
    pub(super) fn create(name: &[u16]) -> io::Result<Self> {
        let mut sid = null_mut();
        // SAFETY: the strings are terminated and the result SID is freed by Drop.
        let result = unsafe {
            CreateAppContainerProfile(
                name.as_ptr(),
                windows_sys::core::w!("Toryo command"),
                windows_sys::core::w!("Private execution storage for a Toryo job"),
                null(),
                0,
                &mut sid,
            )
        };
        if result < 0 {
            return Err(hresult_error(result));
        }
        Ok(Self(sid))
    }

    pub(super) fn sid(&self) -> PSID {
        self.0
    }

    pub(super) fn folder(&self) -> io::Result<PathBuf> {
        let sid = wide(&sid_string(self.0)?);
        let mut folder = null_mut();
        // SAFETY: the API writes an allocated NUL-terminated UTF-16 path on success.
        let result = unsafe { GetAppContainerFolderPath(sid.as_ptr(), &mut folder) };
        if result < 0 {
            return Err(hresult_error(result));
        }
        // SAFETY: folder is an API-owned UTF-16 string and uses the COM allocator.
        let path = unsafe { read_wide(folder) };
        unsafe { CoTaskMemFree(folder.cast()) };
        Ok(path.into())
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        // SAFETY: this SID came from a successful CreateAppContainerProfile.
        unsafe { FreeSid(self.0) };
    }
}

/// Only the jobs for this workspace receive this filesystem capability SID.
pub(super) struct CacheCapability(PSID);

impl CacheCapability {
    pub(super) fn open(target: &Path) -> io::Result<Self> {
        use sha2::{Digest, Sha256};
        use windows_sys::Win32::Security::DeriveCapabilitySidsFromName;

        let hash = Sha256::digest(target.as_os_str().as_encoded_bytes());
        let name = wide(&OsString::from(format!("ToryoCargoCache{hash:x}")));
        let (mut groups, mut capabilities) = (null_mut(), null_mut());
        let (mut group_count, mut capability_count) = (0, 0);
        // SAFETY: name is terminated and the API fills both allocated SID arrays.
        if unsafe { DeriveCapabilitySidsFromName(name.as_ptr(), &mut groups, &mut group_count,
            &mut capabilities, &mut capability_count) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut capability = None;
        unsafe {
            for index in 0..group_count as usize {
                LocalFree((*groups.add(index)).cast());
            }
            for index in 0..capability_count as usize {
                let sid = *capabilities.add(index);
                if capability_count == 1 {
                    capability = Some(Self(sid));
                } else {
                    LocalFree(sid.cast());
                }
            }
            LocalFree(groups.cast());
            LocalFree(capabilities.cast());
        }
        let capability = capability.ok_or_else(|| io::Error::other("missing cache capability SID"))?;
        let marker = OpenOptions::new().create(true).truncate(false).read(true).write(true)
            .open(target.with_extension("appcontainer-acl"))?;
        marker.lock()?;
        if marker.metadata()?.len() == 0 {
            grant_cache_access(target, capability.sid())?;
            marker.set_len(1)?;
        }
        Ok(capability)
    }

    pub(super) fn sid(&self) -> PSID {
        self.0
    }
}

impl Drop for CacheCapability {
    fn drop(&mut self) {
        // SAFETY: this SID was allocated by DeriveCapabilitySidsFromName.
        unsafe { LocalFree(self.0.cast()) };
    }
}

fn grant_cache_access(target: &Path, sid: PSID) -> io::Result<()> {
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SetSecurityInfo,
        SE_FILE_OBJECT, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorSacl, DACL_SECURITY_INFORMATION, LABEL_SECURITY_INFORMATION,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_WRITE, READ_CONTROL, WRITE_DAC, WRITE_OWNER,
    };

    plain_directory(target)?;
    let directory = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | WRITE_OWNER)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(target)?;
    let handle = directory.as_raw_handle();
    let mut descriptor = null_mut();
    let mut acl = null_mut();
    // SAFETY: the handle is live and ACL pointers borrow their security descriptor.
    unsafe {
        win32(GetSecurityInfo(handle, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION,
            null_mut(), null_mut(), &mut acl, null_mut(), &mut descriptor))?;
        let mut entry = grant(sid, DELETE | FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE);
        let mut updated = null_mut();
        let merged = win32(SetEntriesInAclW(1, &mut entry, acl, &mut updated));
        LocalFree(descriptor.cast());
        merged?;
        let applied = win32(SetSecurityInfo(handle, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION,
            null_mut(), null_mut(), updated, null()));
        LocalFree(updated.cast());
        applied?;

        // AppContainer processes run at low integrity. Inherit that label only
        // within this target so the capability can write the cache's files.
        let mut label = null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            windows_sys::core::w!("S:(ML;OICI;NW;;;LW)"), SDDL_REVISION_1, &mut label, null_mut()) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut present = 0;
        let mut defaulted = 0;
        let mut sacl = null_mut();
        let applied = if GetSecurityDescriptorSacl(label, &mut present, &mut sacl, &mut defaulted) == 0 {
            Err(io::Error::last_os_error())
        } else {
            win32(SetSecurityInfo(handle, SE_FILE_OBJECT, LABEL_SECURITY_INFORMATION,
                null_mut(), null_mut(), null(), sacl))
        };
        LocalFree(label.cast());
        applied
    }
}

pub(crate) fn check_local_installation(root: &Path) -> io::Result<()> {
    use std::path::{Component, Prefix};
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{EqualSid, OWNER_SECURITY_INFORMATION};
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;

    let mut parts = root.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(unsupported_file());
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(unsupported_file());
    };
    let volume = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    let mut filesystem = [0; 16];
    // SAFETY: The volume is terminated and the filesystem buffer is writable.
    if unsafe {
        GetVolumeInformationW(
            volume.as_ptr(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if !filesystem.starts_with(&[
        u16::from(b'N'),
        u16::from(b'T'),
        u16::from(b'F'),
        u16::from(b'S'),
        0,
    ]) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "handoff requires a local NTFS root",
        ));
    }

    let user = current_user()?;
    let path = wide(root.as_os_str());
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: The path is terminated. The owner pointer belongs to the returned descriptor.
    let result = unsafe {
        GetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    win32(result)?;
    let owned = !owner.is_null() && unsafe { EqualSid(owner, user_sid(&user)) } != 0;
    unsafe { LocalFree(descriptor) };
    if !owned {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "handoff root belongs to another user",
        ));
    }
    Ok(())
}

pub(super) fn current_user_sid() -> io::Result<OsString> {
    let user = current_user()?;
    sid_string(user_sid(&user))
}

pub(crate) fn check_process_user(pid: u32) -> io::Result<()> {
    use windows_sys::Win32::Security::EqualSid;

    // SAFETY: no pointers are passed. On success OpenProcess transfers a handle.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return Err(io::Error::last_os_error());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    let owner = current_user()?;
    let caller = process_user(process.as_raw_handle())?;
    // SAFETY: both SID buffers remain live for the comparison.
    if unsafe { EqualSid(user_sid(&owner), user_sid(&caller)) } == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "handoff caller belongs to another user",
        ));
    }
    Ok(())
}

fn current_user() -> io::Result<Vec<usize>> {
    // SAFETY: GetCurrentProcess returns a borrowed pseudohandle.
    process_user(unsafe { GetCurrentProcess() })
}

fn process_user(process: windows_sys::Win32::Foundation::HANDLE) -> io::Result<Vec<usize>> {
    let mut token = null_mut();
    // SAFETY: token receives an owned handle on success.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut size = 0;
    // SAFETY: the first call requests the buffer size. The second supplies aligned storage.
    unsafe { GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size) };
    if (size as usize) < size_of::<TOKEN_USER>() {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(buffer)
}

fn user_sid(user: &[usize]) -> PSID {
    // SAFETY: current_user initializes the aligned buffer as TOKEN_USER, including its SID.
    unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid }
}

fn sid_string(sid: PSID) -> io::Result<OsString> {
    let mut string = null_mut();
    // SAFETY: the caller keeps the SID allocation alive for this call.
    if unsafe { ConvertSidToStringSidW(sid, &mut string) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: ConvertSidToStringSidW returns a NUL-terminated LocalAlloc string.
    let value = unsafe { read_wide(string) };
    unsafe { LocalFree(string.cast()) };
    Ok(value)
}

/// Copy the terminated UTF-16 string allocated by a Windows API.
unsafe fn read_wide(string: *const u16) -> OsString {
    let mut len = 0;
    while unsafe { *string.add(len) } != 0 {
        len += 1;
    }
    OsString::from_wide(unsafe { std::slice::from_raw_parts(string, len) })
}

pub(super) fn create_private_directory(directory: &Path, app: Option<PSID>) -> io::Result<()> {
    create_app_directory(
        directory,
        app.map(|sid| (sid, FILE_GENERIC_READ | FILE_GENERIC_EXECUTE)),
    )
}

pub(super) fn create_private_writable_directory(directory: &Path, app: PSID) -> io::Result<()> {
    create_app_directory(directory, Some((app, FILE_ALL_ACCESS)))
}

fn create_app_directory(directory: &Path, app: Option<(PSID, u32)>) -> io::Result<()> {
    let path = wide(directory.as_os_str());
    let user = current_user()?;
    let mut entries = vec![grant(user_sid(&user), FILE_ALL_ACCESS)];
    if let Some((sid, access)) = app {
        entries.push(grant(sid, access));
    }
    let mut acl = null_mut();
    // SAFETY: trustees reference live SIDs and SetEntriesInAcl allocates the returned ACL.
    let result =
        unsafe { SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), null(), &mut acl) };
    win32(result)?;
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let ptr = (&mut descriptor as *mut SECURITY_DESCRIPTOR).cast();
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: ptr,
        bInheritHandle: 0,
    };
    // SAFETY: the descriptor, ACL, and path remain valid through directory creation.
    // Protection prevents broader ACEs on the parent from entering this directory.
    let result = unsafe {
        if InitializeSecurityDescriptor(ptr, SECURITY_DESCRIPTOR_REVISION) == 0
            || SetSecurityDescriptorDacl(ptr, 1, acl, 0) == 0
            || SetSecurityDescriptorControl(ptr, SE_DACL_PROTECTED, SE_DACL_PROTECTED) == 0
            || CreateDirectoryW(path.as_ptr(), &attributes) == 0
        {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    };
    unsafe { LocalFree(acl.cast()) };
    result
}

fn grant(sid: PSID, access: u32) -> EXPLICIT_ACCESS_W {
    let mut entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: access,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        ..Default::default()
    };
    entry.Trustee.TrusteeForm = TRUSTEE_IS_SID;
    entry.Trustee.ptstrName = sid.cast();
    entry
}

fn win32(result: u32) -> io::Result<()> {
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(result as i32))
    }
}

fn copy_file(source: &Path, target: &Path) -> io::Result<()> {
    let mut input = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(source)?;
    // SAFETY: the handle is live and the API fills this fixed-size structure.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
    if unsafe { GetFileInformationByHandle(input.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || info.nNumberOfLinks != 1 {
        return Err(unsupported_file());
    }
    // Copy only the default stream; the new file inherits the supervisor's ACL.
    io::copy(&mut input, &mut File::create_new(target)?)?;
    Ok(())
}

/// Populate the container before its process starts, using independent files.
pub(super) fn copy_input(from: &Path, to: &Path) -> io::Result<()> {
    copy_contents(from, to, false)
}

// The container may have modified links before import. Validate the complete
// set of targets again, and keep rejecting all other reparse points.
fn copy_contents(from: &Path, to: &Path, skip_generated: bool) -> io::Result<()> {
    let mut links = crate::git::SpecialInputs::default();
    let mut files = Vec::new();
    let mut directories = vec![PathBuf::new()];
    while let Some(relative) = directories.pop() {
        let directory = from.join(&relative);
        plain_directory(&directory)?;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let path = relative.join(entry.file_name());
            if skip_generated && crate::build_copies::generated(&path) {
                continue;
            }
            let source = entry.path();
            let target = to.join(&path);
            let metadata = fs::symlink_metadata(&source)?;
            if metadata.is_symlink() {
                links
                    .links
                    .insert(path, crate::git::Link::read(&source, metadata.file_type())?);
            } else if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(unsupported_file());
            } else if metadata.is_dir() {
                fs::create_dir(&target)?;
                links.directories.insert(path.clone());
                directories.push(path);
            } else if metadata.is_file() {
                files.push((source, target));
            } else {
                return Err(unsupported_file());
            }
        }
    }
    links.filter(&crate::RunSettings::default());
    if !links.excluded.is_empty() {
        return Err(unsupported_file());
    }
    let chunk_size = files.len().div_ceil(32).max(1);
    std::thread::scope(|scope| -> io::Result<()> {
        let workers: Vec<_> = files
            .chunks(chunk_size)
            .map(|chunk| {
                scope.spawn(move || {
                    for (source, target) in chunk {
                        copy_file(source, target)?;
                    }
                    Ok::<_, io::Error>(())
                })
            })
            .collect();
        for worker in workers {
            worker
                .join()
                .map_err(|_| io::Error::other("input copy worker failed"))??;
        }
        Ok(())
    })?;
    links.write_links(to).map_err(io::Error::other)
}

pub(super) fn import_output(
    profile: &Path,
    work: &Path,
    context: &RunContext<'_>,
    skip_generated: bool,
) -> io::Result<()> {
    // Recheck every directory the child could have changed before traversing it.
    plain_directory(profile.parent().ok_or_else(unsupported_file)?)?;
    plain_directory(profile)?;
    plain_directory(work.parent().ok_or_else(unsupported_file)?)?;
    let import = context.scratch.join("import");
    fs::create_dir(&import)?;
    copy_contents(work, &import, skip_generated)?;
    remove_tree(context.working_tree)?;
    fs::rename(import, context.working_tree)
}

pub(super) fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn plain_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(unsupported_file());
    }
    Ok(())
}

fn unsupported_file() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Toryo requires plain directories and singly linked regular files",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_input_copy_preserves_contents_and_rejects_hardlinks() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let output = temp.path().join("output");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&output).unwrap();
        fs::create_dir(source.join("nested")).unwrap();
        for i in 0..16 {
            fs::write(source.join("nested").join(i.to_string()), i.to_string()).unwrap();
        }
        copy_input(&source, &output).unwrap();
        for i in 0..16 {
            assert_eq!(
                fs::read_to_string(output.join("nested").join(i.to_string())).unwrap(),
                i.to_string()
            );
        }
        fs::write(output.join("nested/0"), "changed").unwrap();
        assert_eq!(fs::read_to_string(source.join("nested/0")).unwrap(), "0");
        fs::hard_link(source.join("nested/0"), source.join("link")).unwrap();
        let rejected = temp.path().join("rejected");
        fs::create_dir(&rejected).unwrap();
        assert!(copy_input(&source, &rejected).is_err());
        let rejected_import = temp.path().join("rejected-import");
        fs::create_dir(&rejected_import).unwrap();
        assert!(copy_contents(&source, &rejected_import, false).is_err());
    }
}
