//! Local lifecycle controls for managed Windows sessions and Mac Dev.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind},
    path::Path,
};

const ENABLED: &str = "resident-server";
const OPEN_CLIENT: &str = "open-resident-client";
pub const PROFILE_ENV: &str = "FUZUKUE_RESIDENT_PROFILE";

pub fn enabled(root: &Path) -> io::Result<bool> {
    root.join(ENABLED).try_exists()
}

pub fn request_client(root: &Path) -> io::Result<()> {
    create_marker(root, OPEN_CLIENT)
}

fn create_marker(root: &Path, name: &str) -> io::Result<()> {
    match File::create_new(root.join(name)) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(any(windows, target_os = "macos", test))]
fn remove_marker(root: &Path, name: &str) -> io::Result<()> {
    match fs::remove_file(root.join(name)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Hold this lease before opening the database or starting any workers.
/// The OS releases the lock when the process dies, even if the file remains.
pub fn server_lease(home: &Path) -> io::Result<File> {
    fs::create_dir_all(home)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(home.join("server-instance.lock"))?;
    lock.try_lock().map_err(|error| match error {
        fs::TryLockError::WouldBlock => {
            io::Error::new(ErrorKind::AlreadyExists, "a server already owns this home")
        }
        fs::TryLockError::Error(error) => error,
    })?;
    Ok(lock)
}

/// Login is a separate opt-in managed by the installed Mac Dev launcher.
#[cfg(any(target_os = "macos", all(test, not(windows))))]
pub fn set_enabled(root: &Path, value: bool) -> io::Result<()> {
    let _guard = settings_lock(root)?;
    save_setting(root, value)
}

#[cfg(windows)]
pub fn set_enabled(root: &Path, value: bool) -> io::Result<()> {
    use std::{os::windows::process::CommandExt, path::PathBuf, process::Command};

    const REGISTER: &str = r#"
$ErrorActionPreference = 'Stop'
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$root = $env:FUZUKUE_TASK_ROOT
$name = $env:FUZUKUE_TASK_NAME
if ($env:FUZUKUE_TASK_ENABLE -eq '1') {
    $launcher = Join-Path $root 'start-self-update-windows.ps1'
    if (!(Test-Path -LiteralPath $launcher -PathType Leaf)) { throw 'Missing Fuzukue launcher' }
    $arguments = '-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + $launcher + '" -Root "' + $root + '" -Background'
    $action = New-ScheduledTaskAction -Execute (Join-Path $PSHOME 'powershell.exe') -Argument $arguments
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
    $principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew
    Register-ScheduledTask -TaskName $name -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
} elseif (Get-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue) {
    Unregister-ScheduledTask -TaskName $name -Confirm:$false
}
"#;

    let root = fs::canonicalize(root)?;
    // Strip the extended-length prefix for Windows PowerShell's filesystem provider.
    let root = root
        .to_str()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "invalid Windows profile path"))?;
    let root = root.strip_prefix(r"\\?\").unwrap_or(root);
    use sha2::{Digest, Sha256};
    let task_name = format!(
        "Fuzukue resident server {:x}",
        Sha256::digest(root.as_bytes())
    );
    let root = Path::new(root);
    let system = std::env::var_os("SystemRoot")
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "missing SystemRoot"))?;
    let _guard = settings_lock(root)?;
    let before = enabled(root)?;
    save_setting(root, value)?;
    let result =
        Command::new(PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
            .args(["-NoProfile", "-NonInteractive", "-Command", REGISTER])
            .env("FUZUKUE_TASK_ROOT", root)
            .env("FUZUKUE_TASK_NAME", task_name)
            .env("FUZUKUE_TASK_ENABLE", if value { "1" } else { "0" })
            .creation_flags(0x0800_0000)
            .output()
            .and_then(|output| {
                if output.status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other(
                        String::from_utf8_lossy(&output.stderr).trim().to_owned(),
                    ))
                }
            });
    if result.is_err() {
        save_setting(root, before)?;
    }
    result
}

#[cfg(any(windows, target_os = "macos", test))]
fn settings_lock(root: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("resident-settings.lock"))?;
    lock.lock()?;
    Ok(lock)
}

#[cfg(any(windows, target_os = "macos", test))]
fn save_setting(root: &Path, value: bool) -> io::Result<()> {
    if value {
        create_marker(root, ENABLED)
    } else {
        remove_marker(root, ENABLED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn mac_residency_only_changes_the_selected_profile() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let profile = root.path().join("Dev & テスト");
        fs::create_dir(&profile)?;
        set_enabled(&profile, true)?;
        assert!(enabled(&profile)?);
        assert!(!enabled(root.path())?);
        assert_eq!(fs::read_dir(&profile)?.count(), 2); // marker and lock
        set_enabled(&profile, false)?;
        assert!(!enabled(&profile)?);
        assert!(set_enabled(&profile.join("missing"), true).is_err());
        Ok(())
    }

    #[test]
    fn resident_mode_defaults_off_and_can_be_disabled() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        assert!(!enabled(root.path())?);
        save_setting(root.path(), true)?;
        save_setting(root.path(), true)?;
        assert!(enabled(root.path())?);
        save_setting(root.path(), false)?;
        save_setting(root.path(), false)?;
        assert!(!enabled(root.path())?);
        Ok(())
    }

    #[test]
    fn an_existing_lease_file_does_not_prevent_restarting() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let first = server_lease(root.path())?;
        assert_eq!(
            server_lease(root.path()).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        drop(first);
        server_lease(root.path())?;
        Ok(())
    }

    #[test]
    fn simultaneous_client_requests_coalesce() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        request_client(root.path())?;
        request_client(root.path())?;
        assert!(root.path().join(OPEN_CLIENT).is_file());
        Ok(())
    }
}
