//! Create direct client shortcuts through the Windows shell.

use anyhow::{ensure, Context, Result};
use std::{
    ffi::{OsStr, OsString},
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use windows::{
    core::{Interface, PCWSTR},
    Win32::{
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
        },
        UI::Shell::{
            FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath, ShellLink, KNOWN_FOLDER_FLAG,
        },
    },
};

const START_MENU_MARK: &str = "handoff-start-menu";
const START_MENU_LINK: &str = "Fuzukue Native.lnk";

/// Register the opted-in client's shortcut in the current user's Start Menu.
pub fn install_start_menu(root: &Path) -> Result<()> {
    ensure!(
        super::super::probe::native_orchestration_enabled(root)?,
        "native orchestration has not been enabled"
    );
    let _installation = crate::update_channel::HandoffInstallation::lock(root)?;
    super::client::initialize_shortcut(root)?;
    let path = start_menu_path()?;
    super::super::store::check_file(&root.join(super::SHORTCUT))?;
    let bytes = crate::update_channel::read_bytes(&root.join(super::SHORTCUT))?;
    match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let stage = crate::update_channel::stage_write(&path, &bytes)?;
            stage.persist_noclobber(&path)?;
        }
        Err(error) => return Err(error).context("inspect Start Menu shortcut"),
        Ok(_) => {
            super::super::store::check_file(&path)?;
            ensure!(
                crate::update_channel::read_bytes(&path)? == bytes,
                "Start Menu shortcut already belongs to another installation"
            );
        }
    }
    crate::update_channel::atomic_write(
        &root.join(START_MENU_MARK),
        super::super::probe::install_id(root)?.as_bytes(),
    )
}

pub(super) fn installed_start_menu(root: &Path) -> Result<Option<PathBuf>> {
    let mark = root.join(START_MENU_MARK);
    match std::fs::symlink_metadata(&mark) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("inspect Start Menu enrollment"),
        Ok(_) => super::super::store::check_file(&mark)?,
    }
    ensure!(
        crate::update_channel::read_bytes(&mark)?
            == super::super::probe::install_id(root)?.as_bytes(),
        "Start Menu enrollment belongs to a different installation"
    );
    Ok(Some(start_menu_path()?))
}

fn start_menu_path() -> Result<PathBuf> {
    // SAFETY: The shell returns an owned, terminated string allocated by COM.
    let folder = unsafe {
        let folder = SHGetKnownFolderPath(&FOLDERID_Programs, KNOWN_FOLDER_FLAG(0), None)?;
        let path = OsString::from_wide(folder.as_wide());
        CoTaskMemFree(Some(folder.0.cast()));
        PathBuf::from(path)
    };
    super::super::store::check_directory(&folder)?;
    Ok(folder.join(START_MENU_LINK))
}

pub(super) fn create(root: &Path, client: &Path) -> Result<Vec<u8>> {
    let directory = tempfile::tempdir_in(root)?;
    let output = directory.path().join("client.lnk");
    let client = wide(client.as_os_str());
    let arguments = wide(OsStr::new(&arguments(root)?));
    let output_name = wide(output.as_os_str());

    // SAFETY: The thread owns the COM apartment and each argument stays
    // terminated and valid for the duration of its call.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let _apartment = Apartment;
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(PCWSTR(client.as_ptr()))?;
        link.SetArguments(PCWSTR(arguments.as_ptr()))?;
        link.cast::<IPersistFile>()?
            .Save(PCWSTR(output_name.as_ptr()), false)?;
    }
    crate::update_channel::read_bytes(&output)
}

pub(super) fn verify(shortcut: &Path, root: &Path, client: &Path) -> Result<()> {
    let path = wide(shortcut.as_os_str());
    let mut target = [0u16; 32768];
    let mut actual_args = [0u16; 32768];
    // SAFETY: The COM apartment and both buffers are owned by this thread.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let _apartment = Apartment;
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?
            .Load(PCWSTR(path.as_ptr()), STGM_READ)?;
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        link.GetArguments(&mut actual_args)?;
    }
    let terminated = |buffer: &[u16]| {
        OsString::from_wide(
            &buffer[..buffer
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(buffer.len())],
        )
    };
    ensure!(
        std::fs::canonicalize(terminated(&target))? == std::fs::canonicalize(client)?
            && terminated(&actual_args) == arguments(root)?.as_str(),
        "shortcut no longer selects this installation's native client"
    );
    Ok(())
}

fn arguments(root: &Path) -> Result<String> {
    let root = root.to_str().context("installation path is not Unicode")?;
    ensure!(!root.contains('"'), "invalid installation path");
    Ok(format!(
        r#"--local-install "{}""#,
        root.trim_end_matches(['\\', '/'])
    ))
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: This balances successful COM initialization on this thread.
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_link_carries_the_direct_client_and_unicode_install_path() -> Result<()> {
        let sandbox = tempfile::tempdir()?;
        let root = sandbox.path().join("Installation 日本語");
        std::fs::create_dir(&root)?;
        let client = root.join("fuzukue-client.exe");
        std::fs::write(&client, b"test shortcut target")?;
        let link = root.join("native.lnk");
        std::fs::write(&link, create(&root, &client)?)?;
        verify(&link, &root, &client)?;
        let unrelated = root.join("other.exe");
        std::fs::write(&unrelated, b"other target")?;
        assert!(verify(&link, &root, &unrelated).is_err());
        Ok(())
    }
}
