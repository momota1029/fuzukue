#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
use std::{io, path::Path, process::Command};

#[cfg(windows)]
mod shortcut;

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

#[cfg(any(windows, test))]
fn self_update_command(root: &Path, powershell: &Path) -> Command {
    let mut command = Command::new(powershell);
    command
        .current_dir(root)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(root.join("start-self-update-windows.ps1"))
        .arg("-Root")
        .arg(root);
    command
}

#[cfg(windows)]
fn main() -> io::Result<()> {
    use std::{fs::File, io::Write, os::windows::process::CommandExt, process::Stdio};

    let executable = std::env::current_exe()?;
    let mut args = std::env::args_os().skip(1);
    if let Some(flag) = args.next() {
        let shortcut = args
            .next()
            .filter(|_| flag == "--write-shortcut" && args.next().is_none())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected --write-shortcut PATH",
                )
            })?;
        return shortcut::write(Path::new(&shortcut), &executable).map_err(io::Error::other);
    }
    let bootstrap = executable
        .parent()
        .ok_or_else(|| io::Error::other("missing launcher directory"))?;
    let self_update = bootstrap
        .file_name()
        .is_some_and(|name| name == "update-bootstrap");
    let mut supervisor = if self_update {
        let root = bootstrap
            .parent()
            .ok_or_else(|| io::Error::other("missing installation root"))?;
        let system =
            std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("missing SystemRoot"))?;
        let powershell = Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        self_update_command(root, &powershell)
    } else {
        supervisor_command(bootstrap)?
    };
    if self_update {
        supervisor.env("FUZUKUE_STABLE_WINDOWS_LAUNCHER", &executable);
    }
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
    use super::{self_update_command, supervisor_command};
    use std::{ffi::OsString, path::Path};

    #[test]
    fn self_update_passes_the_root_as_one_argument() {
        let root = Path::new("Installation with spaces 日本語");
        let powershell = Path::new("powershell.exe");
        let command = self_update_command(root, powershell);
        assert_eq!(command.get_program(), powershell.as_os_str());
        assert_eq!(command.get_current_dir(), Some(root));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args[5],
            root.join("start-self-update-windows.ps1").as_os_str()
        );
        assert_eq!(args[6], "-Root");
        assert_eq!(args[7], root.as_os_str());
    }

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
