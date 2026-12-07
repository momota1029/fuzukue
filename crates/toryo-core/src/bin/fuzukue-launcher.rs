#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
use std::{io, path::Path, process::Command};

#[cfg(any(windows, test))]
fn supervisor_command(managed: &Path) -> io::Result<Command> {
    let root = managed
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other("missing managed installation root"))?;
    let mut command = Command::new(managed.join("toryo.exe"));
    command
        .current_dir(root)
        .args(["update", "start-windows"])
        .arg(root.join("update-install"))
        .arg(root.join("managed-dogfood-windows.ps1"))
        .arg("-Root")
        .arg(root)
        .arg("-Tailscale");
    Ok(command)
}

#[cfg(windows)]
fn main() -> io::Result<()> {
    use std::{fs::File, io::Write, os::windows::process::CommandExt, process::Stdio};

    let executable = std::env::current_exe()?;
    let managed = executable
        .parent()
        .ok_or_else(|| io::Error::other("missing managed launcher directory"))?;
    let mut supervisor = supervisor_command(managed)?;
    let root = supervisor
        .get_current_dir()
        .expect("supervisor working directory");
    let mut log = File::options()
        .create(true)
        .append(true)
        .open(root.join("fuzukue-launcher.log"))?;
    let started = supervisor
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn();
    if let Err(error) = started {
        writeln!(log, "Could not start the Fuzukue supervisor: {error}")?;
        return Err(error);
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The managed Fuzukue launcher requires Windows.");
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::supervisor_command;
    use std::{ffi::OsString, path::Path};

    #[test]
    fn launcher_uses_the_installed_updater_and_supervisor() {
        let root = Path::new("Managed install with spaces");
        let managed = root.join("update-bootstrap").join("managed");
        let command = supervisor_command(&managed).unwrap();
        assert_eq!(command.get_program(), managed.join("toryo.exe").as_os_str());
        assert_eq!(command.get_current_dir(), Some(root));
        let args: Vec<_> = command.get_args().collect();
        let expected: [OsString; 7] = [
            "update".into(),
            "start-windows".into(),
            root.join("update-install").into(),
            root.join("managed-dogfood-windows.ps1").into(),
            "-Root".into(),
            root.into(),
            "-Tailscale".into(),
        ];
        assert_eq!(args, expected);
    }
}
