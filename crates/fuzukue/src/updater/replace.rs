use anyhow::{Context as _, Result};
use std::{fmt, fs, io, path::Path};

#[derive(Debug)]
pub(crate) struct RestoreFailure {
    update: anyhow::Error,
    restore: io::Error,
}

impl fmt::Display for RestoreFailure {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            output,
            "Restoring the previous executable after {:#}",
            self.update
        )
    }
}

impl std::error::Error for RestoreFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.restore)
    }
}

pub(crate) fn replace_with(
    exe: &Path,
    staged: &Path,
    backup: &Path,
    check_start: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let previous =
        tempfile::NamedTempFile::new_in(backup.parent().context("Missing rollback directory")?)?;
    fs::copy(exe, previous.path())?;
    previous.as_file().sync_all()?;
    previous.persist(backup)?;
    replace(staged, exe).context("Replacing client executable")?;
    if let Err(error) = check_start() {
        if let Err(restore) = replace(backup, exe) {
            return Err(RestoreFailure {
                update: error,
                restore,
            }
            .into());
        }
        return Err(error);
    }
    Ok(())
}

pub(crate) fn replace(source: &Path, destination: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            match fs::rename(source, destination) {
                // Windows can still hold the image mapping briefly as a process exits.
                Err(error)
                    if matches!(error.raw_os_error(), Some(5 | 32 | 33))
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                result => return result,
            }
        }
    }
    #[cfg(not(windows))]
    fs::rename(source, destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_runnable_backup_if_the_executable_path_cannot_be_restored() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join("client.exe");
        let staged = dir.path().join("staged.exe");
        let backup = dir.path().join("previous.exe");
        fs::write(&exe, b"previous client")?;
        fs::write(&staged, b"updated client")?;
        let error = replace_with(&exe, &staged, &backup, || {
            fs::remove_file(&exe)?;
            fs::create_dir(&exe)?;
            anyhow::bail!("client startup failed")
        })
        .unwrap_err();
        assert!(error.is::<RestoreFailure>());
        assert_eq!(fs::read(&backup)?, b"previous client");
        Ok(())
    }
}
