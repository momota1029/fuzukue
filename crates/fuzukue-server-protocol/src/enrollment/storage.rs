use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

use anyhow::{bail, ensure, Result};
use zeroize::Zeroizing;

pub fn read_small(path: &Path, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        fs::symlink_metadata(path)?.file_type().is_file(),
        "Expected a regular enrollment file"
    );
    let mut data = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(
        data.len() <= limit,
        "Enrollment file exceeds the size limit"
    );
    Ok(data)
}

#[cfg(windows)]
pub use windows::{private_root, protect, require_interactive_session, unprotect};

#[cfg(not(windows))]
pub fn require_interactive_session() -> Result<()> {
    bail!("This command requires an interactive Windows session")
}

#[cfg(not(windows))]
pub fn private_root(_path: &Path) -> Result<()> {
    bail!("User-scoped enrollment requires Windows DPAPI")
}

#[cfg(not(windows))]
pub fn protect(_data: &[u8], _binding: &[u8]) -> Result<Vec<u8>> {
    bail!("User-scoped enrollment requires Windows DPAPI")
}

#[cfg(not(windows))]
pub fn unprotect(_data: &[u8], _binding: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    bail!("User-scoped enrollment requires Windows DPAPI")
}

#[cfg(windows)]
mod windows {
    use super::*;
    use anyhow::Context;
    use std::{
        os::windows::{ffi::OsStrExt, fs::MetadataExt},
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree, ERROR_ALREADY_EXISTS},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            Cryptography::{
                CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
            },
            GetTokenInformation, SetFileSecurityW, TokenUser, DACL_SECURITY_INFORMATION,
            OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, SECURITY_ATTRIBUTES,
            TOKEN_QUERY, TOKEN_USER,
        },
        Storage::FileSystem::{CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT},
        System::{
            RemoteDesktop::{
                ProcessIdToSessionId, WTSActive, WTSConnectState, WTSFreeMemory,
                WTSQuerySessionInformationW,
            },
            Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken},
        },
    };
    use zeroize::Zeroize;

    pub fn private_root(path: &Path) -> Result<()> {
        ensure!(
            path.is_absolute(),
            "Enrollment storage needs an absolute path"
        );
        let path_wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        ensure!(
            !path_wide[..path_wide.len() - 1].contains(&0),
            "Invalid enrollment path"
        );
        let sid = current_user_sid()?;
        let sddl: Vec<_> = format!("O:{sid}D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut descriptor = null_mut();
        let converted = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                null_mut(),
            )
        };
        if converted == 0 {
            return Err(std::io::Error::last_os_error()).context("Create enrollment ACL");
        }
        let result = (|| {
            let attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            if unsafe { CreateDirectoryW(path_wide.as_ptr(), &attributes) } == 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
                    return Err(error).context("Create private enrollment directory");
                }
                let metadata = fs::symlink_metadata(path)?;
                ensure!(
                    metadata.is_dir()
                        && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                    "Enrollment directory must be a local directory"
                );
                if unsafe {
                    SetFileSecurityW(
                        path_wide.as_ptr(),
                        OWNER_SECURITY_INFORMATION
                            | DACL_SECURITY_INFORMATION
                            | PROTECTED_DACL_SECURITY_INFORMATION,
                        descriptor,
                    )
                } == 0
                {
                    return Err(std::io::Error::last_os_error())
                        .context("Secure enrollment directory");
                }
            }
            Ok(())
        })();
        unsafe { LocalFree(descriptor) };
        result
    }

    fn current_user_sid() -> Result<String> {
        let mut token = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(std::io::Error::last_os_error()).context("Open enrollment user token");
        }
        let result = (|| {
            let mut size = 0;
            unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut size) };
            ensure!(
                size as usize >= std::mem::size_of::<TOKEN_USER>(),
                "Cannot read the enrollment user SID"
            );
            let mut buffer = vec![0_usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
            let user = buffer.as_mut_ptr().cast::<TOKEN_USER>();
            if unsafe { GetTokenInformation(token, TokenUser, user.cast(), size, &mut size) } == 0 {
                return Err(std::io::Error::last_os_error()).context("Read enrollment user token");
            }
            let mut wide = null_mut();
            if unsafe { ConvertSidToStringSidW((*user).User.Sid, &mut wide) } == 0 {
                return Err(std::io::Error::last_os_error()).context("Format enrollment user SID");
            }
            let mut len = 0;
            unsafe {
                while *wide.add(len) != 0 {
                    len += 1;
                }
            }
            let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(wide, len) });
            unsafe { LocalFree(wide.cast()) };
            Ok(sid?)
        })();
        unsafe { CloseHandle(token) };
        result
    }

    pub fn require_interactive_session() -> Result<()> {
        let mut session = 0;
        ensure!(
            unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } != 0
                && session != 0,
            "Wait for the configured user's interactive Windows logon"
        );
        let mut data = null_mut();
        let mut len = 0;
        ensure!(
            unsafe {
                WTSQuerySessionInformationW(
                    null_mut(),
                    session,
                    WTSConnectState,
                    &mut data,
                    &mut len,
                )
            } != 0,
            "Cannot verify the current Windows session"
        );
        let active = len as usize == std::mem::size_of::<i32>()
            && !data.is_null()
            && unsafe { *data.cast::<i32>() == WTSActive };
        unsafe { WTSFreeMemory(data.cast()) };
        ensure!(
            active,
            "Wait for the configured user's interactive Windows logon"
        );
        Ok(())
    }

    fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_ptr() as *mut u8,
        }
    }

    fn dpapi(data: &[u8], binding: &[u8], encrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
        let input = blob(data);
        let entropy = blob(binding);
        let mut output = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: null_mut(),
        };
        let success = unsafe {
            if encrypt {
                CryptProtectData(
                    &input,
                    null(),
                    &entropy,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    null_mut(),
                    &entropy,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
        };
        if success == 0 || output.pbData.is_null() {
            bail!("Windows DPAPI could not protect or open the enrollment key");
        }
        let raw = unsafe { std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize) };
        let result = Zeroizing::new(raw.to_vec());
        raw.zeroize();
        unsafe { LocalFree(output.pbData.cast()) };
        Ok(result)
    }

    pub fn protect(data: &[u8], binding: &[u8]) -> Result<Vec<u8>> {
        Ok(dpapi(data, binding, true)?.to_vec())
    }

    pub fn unprotect(data: &[u8], binding: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        dpapi(data, binding, false)
    }
}
