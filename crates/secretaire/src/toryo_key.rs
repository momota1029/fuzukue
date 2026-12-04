//! Linux startup and self-update handoff for the Toryo owner credential.
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::{fs::OpenOptionsExt, net::UnixStream, process::CommandExt};
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use rustix::io::{fcntl_setfd, FdFlags};

const KEY_ENV: &str = "FUZUKUE_TORYO_OWNER_KEY";
const FILE_ENV: &str = "FUZUKUE_TORYO_OWNER_KEY_FILE";
const FD_ENV: &str = "FUZUKUE_TORYO_OWNER_KEY_FD";
const READY: [u8; 1] = [1];
static OWNER_KEY: OnceLock<String> = OnceLock::new();

pub(crate) fn get() -> Option<&'static str> {
    OWNER_KEY.get().map(String::as_str)
}

/// Take the credential before starting threads or launching any workers.
pub(crate) fn take() -> Result<()> {
    let file = std::env::var_os(FILE_ENV);
    let fd = std::env::var_os(FD_ENV);
    let legacy = std::env::var_os(KEY_ENV);
    if file.is_none() && fd.is_none() && legacy.is_none() {
        return Ok(());
    }
    // Removing an environment variable leaves its starter bytes in /proc.
    rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)
        .context("protect the Toryo owner credential")?;
    for name in [FILE_ENV, FD_ENV, KEY_ENV] {
        std::env::remove_var(name);
    }
    let key = match (file, fd, legacy) {
        (Some(path), None, None) => {
            use std::os::unix::fs::PermissionsExt;
            let mut file = OpenOptions::new().read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path)
                .context("open Toryo owner key file")?;
            let meta = file.metadata()?;
            ensure!(meta.is_file() && meta.permissions().mode() & 0o177 == 0,
                "invalid Toryo owner key file");
            std::fs::remove_file(&path).context("remove Toryo owner key file")?;
            let mut key = String::new();
            file.read_to_string(&mut key)?;
            key
        }
        (None, Some(fd), None) => {
            let fd: RawFd = fd.to_str().and_then(|fd| fd.parse().ok())
                .filter(|fd| *fd > 2).context("invalid Toryo owner key descriptor")?;
            // The updater created and passed this socket through exec.
            ensure!(unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0, "invalid Toryo owner key descriptor");
            let mut stream = unsafe { UnixStream::from_raw_fd(fd) };
            fcntl_setfd(&stream, FdFlags::CLOEXEC)?;
            stream.write_all(&READY)?;
            let mut key = String::new();
            stream.read_to_string(&mut key)?;
            key
        }
        (None, None, Some(key)) => key.into_string().ok().context("invalid Toryo owner key")?,
        _ => anyhow::bail!("multiple Toryo owner key sources were provided"),
    };
    let key = key.trim();
    ensure!(!key.is_empty(), "Toryo owner key is empty");
    OWNER_KEY.set(key.to_owned()).map_err(|_| anyhow::anyhow!("Toryo owner key is already loaded"))
}

/// The child acknowledges the socket after protecting itself, then receives the key.
pub(crate) fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    let Some(key) = get() else { return cmd.spawn() };
    spawn_with_key(cmd, key)
}

fn spawn_with_key(cmd: &mut Command, key: &str) -> std::io::Result<Child> {
    let (mut parent, child_end) = UnixStream::pair()?;
    parent.set_read_timeout(Some(Duration::from_secs(5)))?;
    let fd = child_end.as_raw_fd();
    cmd.env(FD_ENV, fd.to_string());
    // Only fcntl runs between fork and exec. The parent still owns child_end.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    drop(child_end);
    let handoff = (|| {
        let mut ready = [0];
        parent.read_exact(&mut ready)?;
        if ready != READY {
            return Err(std::io::Error::other("invalid Toryo owner key handoff"));
        }
        parent.write_all(key.as_bytes())
    })();
    if let Err(error) = handoff {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGE: &str = "FUZUKUE_TORYO_KEY_TEST_STAGE";
    const KEY: &str = "owner-key-isolation-fixture";

    fn child(stage: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "toryo_key::tests::owner_key_isolation", "--nocapture"])
            .env(STAGE, stage);
        cmd
    }

    #[test]
    fn owner_key_isolation() -> Result<()> {
        if let Ok(stage) = std::env::var(STAGE) {
            if stage == "worker" {
                for name in [KEY_ENV, FILE_ENV, FD_ENV] {
                    assert!(std::env::var_os(name).is_none());
                }
                let parent = rustix::process::getppid().context("worker parent")?;
                let error = std::fs::read(format!("/proc/{parent}/environ")).unwrap_err();
                assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
                return Ok(());
            }

            let key_file = std::env::var_os(FILE_ENV);
            take()?;
            assert!(get() == Some(KEY));
            if let Some(path) = key_file {
                assert!(!std::path::Path::new(&path).exists());
            }
            assert!(child("worker").status()?.success());
            if let Some(next) = match stage.as_str() {
                "server" => Some("supervisor"),
                "supervisor" => Some("replacement"),
                _ => None,
            } {
                assert!(spawn(&mut child(next))?.wait()?.success());
            }
        } else {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("owner-key");
            OpenOptions::new().write(true).create_new(true).mode(0o600)
                .open(&path)?.write_all(KEY.as_bytes())?;
            assert!(child("server").env(FILE_ENV, &path).status()?.success());
            assert!(child("server").env(KEY_ENV, KEY).status()?.success());
        }
        Ok(())
    }
}
