//! A taskbar or Dock relaunch only knows the GUI executable. Resolve the
//! supervisor from that executable, never from the user's current directory.
//! The supervisor supplies a profile and connection on re-entry.

use std::{env, ffi::OsStr, io, path::Path};

#[cfg(windows)]
mod windows;

#[cfg(any(windows, test))]
fn windows_start(exe: &Path, arg: Option<&OsStr>) -> Option<bool> {
    if !exe.file_name()?.eq_ignore_ascii_case("Start.exe") {
        return None;
    }
    match arg {
        None => Some(false),
        Some(flag) if flag == "--wsl" => Some(true),
        _ => None,
    }
}

#[cfg(any(unix, test))]
fn unix_script(exe: &Path, first: Option<&OsStr>) -> Option<std::path::PathBuf> {
    let bin = exe.parent()?;
    let base = match (bin.file_name()?.to_str()?, exe.file_name()?.to_str()?) {
        ("MacOS", "fuzukue") if bin.parent()?.ends_with("Contents") => {
            bin.parent()?.join("Resources")
        }
        ("linux", "fuzukue-v3-client") => bin.parent()?.to_owned(),
        _ => return None,
    };
    match first {
        None => {}
        Some(arg)
            if matches!(
                arg.to_str()?,
                "--help" | "-h" | "--demo" | "--codex" | "--agents" | "--connect"
            ) => {}
        _ => return None,
    }
    Some(base.join("scripts/start-v3-linux.sh"))
}

pub(super) fn start() -> io::Result<bool> {
    let exe = env::current_exe()?;
    let mut args = env::args_os().skip(1);
    let first = args.next();
    #[cfg(windows)]
    {
        if let Some(wsl) = windows_start(&exe, first.as_deref()) {
            if args.next().is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Usage: Start.exe [--wsl]",
                ));
            }
            windows::run(exe.parent().expect("executable directory"), wsl);
            return Ok(true);
        }
        if first.as_deref() == Some(OsStr::new("--github-login")) {
            windows::attach_terminal();
        }
    }
    #[cfg(unix)]
    if let Some(script) = unix_script(&exe, first.as_deref()) {
        use std::{os::unix::process::CommandExt, process::Command};
        return Err(Command::new("/bin/bash")
            .arg(script)
            .args(first)
            .args(args)
            .exec());
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_can_start_the_same_exe_without_process_arguments() {
        let exe = Path::new("Programs/Fuzukue v3/Start.exe");
        assert_eq!(windows_start(exe, None), Some(false));
        assert_eq!(windows_start(exe, Some(OsStr::new("--wsl"))), Some(true));
        for flag in ["--profile", "--choose-chat", "--github-login", "--connect"] {
            assert_eq!(windows_start(exe, Some(OsStr::new(flag))), None);
        }
        assert_eq!(
            windows_start(Path::new("target/release/fuzukue-v3-client.exe"), None),
            None
        );
    }

    #[test]
    fn dock_and_cli_share_the_bundle_but_children_do_not_restart_it() {
        let exe = Path::new("Fuzukue v3.app/Contents/MacOS/fuzukue");
        let script = Path::new("Fuzukue v3.app/Contents/Resources/scripts/start-v3-linux.sh");
        assert_eq!(unix_script(exe, None).as_deref(), Some(script));
        for flag in ["--demo", "--codex", "--agents", "--connect", "--help"] {
            assert_eq!(
                unix_script(exe, Some(OsStr::new(flag))).as_deref(),
                Some(script)
            );
        }
        for flag in ["--profile", "--choose-chat", "--github-login", "--local"] {
            assert_eq!(unix_script(exe, Some(OsStr::new(flag))), None);
        }
        assert_eq!(
            unix_script(Path::new("data/linux/fuzukue-v3-client"), None).as_deref(),
            Some(Path::new("data/scripts/start-v3-linux.sh"))
        );
        assert_eq!(
            unix_script(Path::new("target/release/fuzukue-v3-client"), None),
            None
        );
    }
}
