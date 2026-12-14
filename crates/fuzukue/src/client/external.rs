use std::ffi::OsStr;

#[cfg(windows)]
use anyhow::ensure;
use anyhow::Result;

#[cfg(not(windows))]
pub(super) fn open(target: &OsStr) -> Result<()> {
    Ok(open::that_detached(target)?)
}

#[cfg(windows)]
pub(super) fn open(target: &OsStr) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::PCWSTR,
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };

    let wide: Vec<u16> = target.encode_wide().chain([0]).collect();
    // The argument points to a NUL-terminated target for the duration of the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!(result.0 as isize > 32, "Windows could not open the target");
    Ok(())
}
