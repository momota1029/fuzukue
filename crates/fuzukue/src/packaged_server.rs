//! Lifecycle of the local server installed with the desktop package.

use std::{path::PathBuf, process::Command};

#[cfg(not(target_os = "linux"))]
const LABEL: &str = "com.fuzukue.desktop.server";

pub(super) struct PackagedServer {
    #[cfg(not(target_os = "linux"))]
    plist: PathBuf,
    base: PathBuf,
    script: PathBuf,
}

impl PackagedServer {
    #[cfg(not(target_os = "linux"))]
    pub(super) fn installed() -> Option<Self> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let home = dirs::home_dir()?;
        let app = home.join("Applications/fuzukue.app/Contents");
        let installer = home.join("Library/Application Support/fuzukue/desktop-install");
        let plist = home.join(format!("Library/LaunchAgents/{LABEL}.plist"));
        let script = app.join("Resources/install.sh");
        let expected = app.join("MacOS/fuzukue").canonicalize().ok()?;
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        (exe == expected
            && script.is_file()
            && installer.join("release").is_file()
            && plist.is_file())
        .then_some(Self {
            plist,
            base: installer,
            script,
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn installed() -> Option<Self> {
        let base = dirs::home_dir()?.join(".local/share/fuzukue/desktop-install");
        let script = base.join("current/install.sh");
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        let matches = |slot: &str| {
            base.join(slot).join("fuzukue").canonicalize().is_ok_and(|path| path == exe)
        };
        (script.is_file() && base.join("current/release").is_file()
            && (matches("current")
                || (base.join("package-update-trial").is_file() && matches("pending"))))
            .then_some(Self { base, script })
    }

    pub(super) fn script(&self) -> &std::path::Path {
        &self.script
    }

    pub(super) fn data_path(&self, name: &str) -> PathBuf {
        self.base.join(name)
    }

    pub(super) fn recovery_pending(&self) -> bool {
        cfg!(target_os = "linux") && self.data_path("pending").is_symlink()
    }

    pub(super) fn peer_header() -> &'static str {
        if cfg!(target_os = "linux") {
            fuzukue_proto::LINUX_PACKAGE_PID_HEADER
        } else {
            fuzukue_proto::MACOS_PACKAGE_PID_HEADER
        }
    }

    // Match the loaded job's path, as the installer does. A missing, unloaded
    // or replaced job must not be started by the app.
    #[cfg(not(target_os = "linux"))]
    fn loaded_job(&self) -> Option<(String, Option<u32>)> {
        let owner = Command::new("/usr/bin/plutil")
            .args(["-extract", "FuzukueInstaller", "raw", "-o", "-"])
            .arg(&self.plist)
            .output()
            .ok()?;
        if !owner.status.success() || std::str::from_utf8(&owner.stdout).ok()?.trim() != "one-line" {
            return None;
        }
        let uid = Command::new("/usr/bin/id").arg("-u").output().ok()?;
        if !uid.status.success() {
            return None;
        }
        let uid = std::str::from_utf8(&uid.stdout).ok()?.trim().parse::<u32>().ok()?;
        let service = format!("gui/{uid}/{LABEL}");
        let job = Command::new("/bin/launchctl").args(["print", &service]).output().ok()?;
        if !job.status.success() {
            return None;
        }
        let pid = loaded_pid(std::str::from_utf8(&job.stdout).ok()?, self.plist.to_str()?)?;
        Some((service, pid))
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn owns_peer(&self, pid: u32) -> bool {
        pid > 0 && self.loaded_job().is_some_and(|(_, running)| running == Some(pid))
    }

    #[cfg(not(target_os = "linux"))]
    pub(super) fn start_if_stopped(&self) -> bool {
        let Some((service, None)) = self.loaded_job() else {
            return false;
        };
        // The update helper owns startup until it commits or restores the pair.
        if self.data_path("install.lock").exists() {
            return false;
        }
        // Without -k, an agent that started since print is left alone.
        Command::new("/bin/launchctl")
            .args(["kickstart", &service])
            .output()
            .is_ok_and(|result| result.status.success())
    }
    #[cfg(target_os = "linux")]
    pub(super) fn owns_peer(&self, pid: u32) -> bool {
        use std::{fs, os::unix::fs::MetadataExt as _};

        let Ok(expected) = fs::metadata(self.base.join("current/secretaire")) else {
            return false;
        };
        pid > 0 && fs::metadata(format!("/proc/{pid}/exe")).is_ok_and(|peer| {
            (peer.dev(), peer.ino()) == (expected.dev(), expected.ino())
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn start_if_stopped(&self) -> bool {
        Command::new("/bin/sh")
            .arg(&self.script)
            .arg("--start-server")
            .output()
            .is_ok_and(|result| result.status.success())
    }
}

#[cfg(any(not(target_os = "linux"), test))]
fn loaded_pid(status: &str, plist: &str) -> Option<Option<u32>> {
    let field = |key| {
        status.lines().filter_map(|line| line.trim().split_once(" = "))
            .find_map(|(name, value)| (name == key).then_some(value))
    };
    if field("path") != Some(plist) {
        return None;
    }
    match field("pid") {
        Some(pid) => pid.parse().ok().filter(|&pid| pid > 0).map(Some),
        None => Some(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_server_requires_the_installer_job_path_and_a_valid_pid() {
        let plist = "/Users/a b/Library/LaunchAgents/com.fuzukue.desktop.server.plist";
        assert_eq!(loaded_pid(&format!("\tpath = {plist}\n\tpid = 42\n"), plist), Some(Some(42)));
        assert_eq!(loaded_pid(&format!("\tpath = {plist}\n\tstate = not running\n"), plist), Some(None));
        assert_eq!(loaded_pid(&format!("\tpath = {plist}\n\tpid = ?\n"), plist), None);
        assert_eq!(loaded_pid("\tpath = /other.plist\n\tpid = 42\n", plist), None);
        assert_eq!(loaded_pid("\tpid = 42\n", plist), None);
    }
}
