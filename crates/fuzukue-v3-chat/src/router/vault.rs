//! The account is a stable identifier for this server's home, never the key.
//! These calls can prompt for a keychain unlock. Run them on a blocking thread.
use anyhow::{anyhow, ensure, Result};

const SERVICE: &str = "Fuzukue.OpenRouter";

fn check_account(account: &str) -> Result<()> {
    ensure!(
        (1..=128).contains(&account.len())
            && !account.starts_with('-')
            && account
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
        "Invalid OpenRouter credential account"
    );
    Ok(())
}

fn check_key(bytes: &[u8]) -> Result<()> {
    // Below the Windows generic credential size limit and a Linux pipe buffer.
    ensure!(
        (1..=2048).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_graphic),
        "Invalid OpenRouter credential"
    );
    Ok(())
}

pub(super) fn read(account: &str) -> Result<Option<String>> {
    check_account(account)?;
    platform::read(account)?
        .map(|bytes| {
            check_key(&bytes)?;
            String::from_utf8(bytes).map_err(|_| anyhow!("Invalid OpenRouter credential"))
        })
        .transpose()
}

pub(super) fn write(account: &str, key: &str) -> Result<()> {
    check_account(account)?;
    check_key(key.as_bytes())?;
    platform::write(account, key)
}

pub(super) fn delete(account: &str) -> Result<()> {
    check_account(account)?;
    platform::delete(account)
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::io;
    use windows_sys::Win32::{
        Foundation::ERROR_NOT_FOUND,
        Security::Credentials::{
            CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
            CRED_TYPE_GENERIC,
        },
    };

    fn target(account: &str) -> Vec<u16> {
        format!("{SERVICE}/{account}\0").encode_utf16().collect()
    }

    fn missing_or_error() -> Result<()> {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            Ok(())
        } else {
            Err(err.into())
        }
    }

    pub(super) fn read(account: &str) -> Result<Option<Vec<u8>>> {
        let name = target(account);
        let mut ptr = std::ptr::null_mut();
        // SAFETY: name is NUL-terminated. On success Windows owns one block
        // containing both the structure and its blob until CredFree.
        unsafe {
            if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) == 0 {
                missing_or_error()?;
                return Ok(None);
            }
            let credential = &*ptr;
            let bytes = if credential.CredentialBlob.is_null() {
                Vec::new()
            } else {
                std::slice::from_raw_parts(
                    credential.CredentialBlob,
                    credential.CredentialBlobSize as usize,
                )
                .to_vec()
            };
            CredFree(ptr.cast());
            Ok(Some(bytes))
        }
    }

    pub(super) fn write(account: &str, key: &str) -> Result<()> {
        let mut name = target(account);
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            CredentialBlob: key.as_ptr().cast_mut(),
            CredentialBlobSize: key.len() as u32,
            ..Default::default()
        };
        // SAFETY: CredWriteW copies the generic blob. Both input buffers
        // remain valid throughout the synchronous call.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(())
    }

    pub(super) fn delete(account: &str) -> Result<()> {
        let name = target(account);
        // SAFETY: name is a live NUL-terminated UTF-16 buffer.
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            missing_or_error()?;
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use security_framework::passwords::{self, PasswordOptions};
    use security_framework_sys::base::errSecItemNotFound;

    pub(super) fn read(account: &str) -> Result<Option<Vec<u8>>> {
        match passwords::generic_password(PasswordOptions::new_generic_password(SERVICE, account)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.code() == errSecItemNotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub(super) fn write(account: &str, key: &str) -> Result<()> {
        passwords::set_generic_password(SERVICE, account, key.as_bytes())?;
        Ok(())
    }

    pub(super) fn delete(account: &str) -> Result<()> {
        match passwords::delete_generic_password(SERVICE, account) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == errSecItemNotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use anyhow::{bail, Context};
    use std::{
        io::Write,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    const UNAVAILABLE: &str = "OpenRouter requires Secret Service and /usr/bin/secret-tool";

    fn tool() -> Command {
        // A project-provided executable on PATH must never receive the key.
        Command::new("/usr/bin/secret-tool")
    }

    fn run(
        mut cmd: Command,
        action: &str,
        account: &str,
        key: Option<&str>,
    ) -> Result<Option<Vec<u8>>> {
        cmd.env_clear();
        for var in [
            "DBUS_SESSION_BUS_ADDRESS",
            "XDG_RUNTIME_DIR",
            "HOME",
            "DISPLAY",
            "LANG",
        ] {
            if let Some(value) = std::env::var_os(var) {
                cmd.env(var, value);
            }
        }
        cmd.arg(action);
        if key.is_some() {
            cmd.arg("--label=Fuzukue OpenRouter");
        }
        let mut child = cmd
            .args(["service", SERVICE, "account", account])
            .stdin(if key.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context(UNAVAILABLE)?;
        let mut wait = || -> Result<()> {
            // EOF terminates the password. A trailing newline would become
            // part of the credential.
            if let Some(key) = key {
                child.stdin.take().unwrap().write_all(key.as_bytes())?;
            }
            let start = Instant::now();
            while child.try_wait()?.is_none() {
                ensure!(
                    start.elapsed() < Duration::from_secs(20),
                    "Secret Service timed out"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        };
        if let Err(err) = wait() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        let out = child.wait_with_output()?;
        if out.status.success() {
            return Ok(Some(out.stdout));
        }
        // libsecret returns 1 without diagnostics when no item matched.
        if action != "store"
            && out.status.code() == Some(1)
            && out.stderr.is_empty()
            && out.stdout.is_empty()
        {
            return Ok(None);
        }
        // Never include command output in a diagnostic.
        bail!(UNAVAILABLE)
    }

    pub(super) fn read(account: &str) -> Result<Option<Vec<u8>>> {
        run(tool(), "lookup", account, None)
    }

    pub(super) fn write(account: &str, key: &str) -> Result<()> {
        run(tool(), "store", account, Some(key))?;
        Ok(())
    }

    pub(super) fn delete(account: &str) -> Result<()> {
        run(tool(), "clear", account, None)?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn mock(script: &str) -> Command {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", script, "mock"]);
            cmd
        }

        #[test]
        fn piped_key_is_not_in_arguments_or_diagnostics() -> Result<()> {
            let script = r#"
                [ "$#" = 6 ] && [ "$1" = store ] &&
                [ "$3" = service ] && [ "$4" = Fuzukue.OpenRouter ] &&
                [ "$5" = account ] && [ "$6" = test-server ] || exit 2
                /bin/cat
            "#;
            let key = "dummy-value";
            let bytes = run(mock(script), "store", "test-server", Some(key))?;
            assert_eq!(bytes.as_deref(), Some(key.as_bytes()));
            let failure = mock("/bin/cat >&2; exit 1");
            let err = run(failure, "store", "test-server", Some(key)).unwrap_err();
            assert!(!format!("{err:?}").contains(key));
            Ok(())
        }

        #[test]
        fn absence_is_distinct_from_service_failure() -> Result<()> {
            for action in ["lookup", "clear"] {
                assert!(run(mock("exit 1"), action, "test-server", None)?.is_none());
                assert!(run(mock("echo locked >&2; exit 1"), action, "test-server", None).is_err());
            }
            Ok(())
        }
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod platform {
    use super::*;
    const UNSUPPORTED: &str = "OpenRouter credential storage is unavailable on this platform";
    pub(super) fn read(_: &str) -> Result<Option<Vec<u8>>> {
        Err(anyhow!(UNSUPPORTED))
    }
    pub(super) fn write(_: &str, _: &str) -> Result<()> {
        Err(anyhow!(UNSUPPORTED))
    }
    pub(super) fn delete(_: &str) -> Result<()> {
        Err(anyhow!(UNSUPPORTED))
    }
}

#[test]
fn invalid_store_input_is_rejected_before_os_access() {
    assert!(check_account("").is_err());
    assert!(check_account("--help").is_err());
    assert!(check_account("server\0other").is_err());
    assert!(check_key(b"").is_err());
    assert!(check_key(b"key\n").is_err());
    assert!(check_key(&[b'a'; 2049]).is_err());
}
