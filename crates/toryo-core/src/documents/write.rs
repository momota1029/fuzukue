use super::{document_path, read_error, read_snapshot};
use crate::{ActorId, Error, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::{
    valid_document_text, DocumentRecoveryNotice, DocumentSnapshot, DocumentWriteOutcome,
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};

impl ToryoCore {
    /// Save an authorized document at the expected content revision. An absolute
    /// path with the empty document revision can create a new file.
    pub fn write_document(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        relative_path: &str,
        expected_revision: &str,
        text: String,
    ) -> Result<DocumentWriteOutcome, Error> {
        let _lock = self
            .inner
            .document_write_lock
            .lock()
            .map_err(|_| Error::Unavailable)?;
        if workspace.0 == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT {
            match super::native_document_path(relative_path) {
                Ok(path) => {
                    let parent = path.parent().ok_or(Error::InvalidInput)?;
                    return write_recoverably(parent, &path, expected_revision, text, || {}, || {});
                }
                Err(Error::NotFound) if expected_revision == DocumentSnapshot::new(String::new()).revision => {
                    return create_document(Path::new(relative_path), text);
                }
                Err(error) => return Err(error),
            }
        }
        let root = self.document_root(actor, workspace)?;
        let path = document_path(&root, relative_path)?;
        write_recoverably(&root, &path, expected_revision, text, || {}, || {})
    }
}

fn create_document(path: &Path, text: String) -> Result<DocumentWriteOutcome, Error> {
    if !valid_document_text(&text) { return Err(Error::InvalidInput); }
    let name = path.file_name().ok_or(Error::InvalidInput)?;
    if cfg!(windows) && name.to_string_lossy().contains(':') { return Err(Error::InvalidInput); }
    let parent = path.parent().and_then(Path::to_str).ok_or(Error::InvalidInput)?;
    let parent = super::native_path(parent)?;
    let path = parent.join(name);
    let mut staged = tempfile::NamedTempFile::new_in(&parent).map_err(read_error)?;
    staged.write_all(text.as_bytes()).map_err(read_error)?;
    sync_document(staged.as_file()).map_err(read_error)?;
    match staged.persist_noclobber(&path) {
        Ok(_) => {
            crate::store::sync_directory(&parent).map_err(read_error)?;
            Ok(DocumentWriteOutcome::Saved { revision: DocumentSnapshot::new(text).revision, concurrent_save: None })
        }
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            let current = read_snapshot(&path)?;
            Ok(DocumentWriteOutcome::RevisionChanged {
                current_revision: current.revision,
                latest: Some(current.text),
            })
        }
        Err(error) => Err(read_error(error.error)),
    }
}

pub(super) fn write_recoverably(
    root: &Path,
    path: &Path,
    expected_revision: &str,
    text: String,
    before_check: impl FnOnce(),
    before_replace: impl FnOnce(),
) -> Result<DocumentWriteOutcome, Error> {
    if !valid_document_text(&text) {
        return Err(Error::InvalidInput);
    }
    let updated = DocumentSnapshot::new(text);
    let parent = path.parent().ok_or(Error::OutsideWorkspace)?;
    let name = path.file_name().ok_or(Error::OutsideWorkspace)?;
    let metadata = fs::symlink_metadata(path).map_err(read_error)?;
    if !metadata.is_file() {
        return Err(Error::InvalidInput);
    }

    let recovery = tempfile::Builder::new()
        .prefix(".fuzukue-recovery-")
        .tempdir_in(parent)
        .map_err(read_error)?;
    let original_dir = recovery.path().join("original");
    fs::create_dir(&original_dir).map_err(read_error)?;
    let displaced = original_dir.join(name);
    let recovery_path = displaced
        .strip_prefix(root)
        .ok()
        .and_then(Path::to_str)
        .ok_or(Error::OutsideWorkspace)?
        .replace('\\', "/");

    // Linux and macOS exchange the staged and live paths. Windows moves the old file
    // to a separate backup path during replacement.
    #[cfg(unix)]
    let staged = &displaced;
    #[cfg(windows)]
    let replacement = recovery.path().join("replacement");
    #[cfg(windows)]
    let staged = &replacement;

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staged)
        .map_err(read_error)?;
    file.write_all(updated.text.as_bytes())
        .map_err(read_error)?;
    #[cfg(unix)]
    file.set_permissions(metadata.permissions())
        .map_err(read_error)?;
    sync_document(&file).map_err(read_error)?;
    drop(file);

    before_check();
    let current = read_snapshot(path)?;
    if current.revision != expected_revision {
        return Ok(DocumentWriteOutcome::RevisionChanged {
            current_revision: current.revision,
            latest: Some(current.text),
        });
    }
    if current.revision == updated.revision {
        return Ok(DocumentWriteOutcome::Saved {
            revision: updated.revision,
            concurrent_save: None,
        });
    }

    before_replace();
    if let Err(error) = replace(path, staged, &displaced) {
        #[cfg(windows)]
        if error.raw_os_error()
            == Some(windows_sys::Win32::Foundation::ERROR_UNABLE_TO_MOVE_REPLACEMENT_2 as i32)
        {
            // ReplaceFileW can move the old file to the backup before failing
            // to install the new one. Preserve both paths in this case.
            let _ = recovery.keep();
            return Ok(DocumentWriteOutcome::RecoveryNeeded {
                notice: DocumentRecoveryNotice {
                    message: format!(
                        "The save could not complete. On the Toryo host, open '{recovery_path}' from the workspace root and use it to restore the document after checking the current file."
                    ),
                    recovery_path,
                },
            });
        }
        return Err(read_error(error));
    }

    #[cfg(target_os = "macos")]
    if crate::store::sync_directory(parent)
        .and_then(|_| crate::store::sync_directory(&original_dir))
        .is_err()
    {
        // The exchange succeeded. Keep the original if persistence is uncertain.
        let _ = recovery.keep();
        return Ok(DocumentWriteOutcome::RecoveryNeeded {
            notice: DocumentRecoveryNotice {
                message: format!("Could not confirm the save. Compare the document with '{recovery_path}' before saving again."),
                recovery_path,
            },
        });
    }

    // An unreadable, non-text, or oversized file is retained as-is.
    let matches =
        read_snapshot(&displaced).is_ok_and(|snapshot| snapshot.revision == expected_revision);
    let concurrent_save = if matches && fs::remove_file(&displaced).is_ok() {
        None
    } else {
        let _ = recovery.keep();
        let message = if matches {
            format!(
                "The document was saved and a previous copy remains at '{recovery_path}'. Open it from the workspace root on the Toryo host to compare or recover its contents."
            )
        } else {
            format!(
                "The document was saved while another save may have changed it. On the Toryo host, open '{recovery_path}' from the workspace root and copy or merge its contents into the document to recover the earlier save."
            )
        };
        Some(DocumentRecoveryNotice {
            recovery_path,
            message,
        })
    };
    Ok(DocumentWriteOutcome::Saved {
        revision: updated.revision,
        concurrent_save,
    })
}

fn sync_document(file: &fs::File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // Flush the drive cache before exchanging names. Some volumes only
        // implement fsync. Propagate actual I/O failures without publishing.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL | libc::ENOTTY)) {
            return Err(error);
        }
        return if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        };
    }
    #[cfg(not(target_os = "macos"))]
    file.sync_all()
}

#[cfg(target_os = "macos")]
fn replace(path: &Path, staged: &Path, _displaced: &Path) -> io::Result<()> {
    super::rename_with_flags(staged, path, libc::RENAME_SWAP)
}

#[cfg(target_os = "linux")]
fn replace(path: &Path, staged: &Path, _displaced: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let path = CString::new(path.as_os_str().as_bytes())?;
    let staged = CString::new(staged.as_os_str().as_bytes())?;
    // The NUL-terminated paths remain alive for the duration of the syscall.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            staged.as_ptr(),
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::RENAME_EXCHANGE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn replace(path: &Path, staged: &Path, displaced: &Path) -> io::Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let (path, staged, displaced) = (wide(path), wide(staged), wide(displaced));
    // All three NUL-terminated paths remain alive during the call.
    let result = unsafe {
        ReplaceFileW(
            path.as_ptr(),
            staged.as_ptr(),
            displaced.as_ptr(),
            0,
            ptr::null(),
            ptr::null(),
        )
    };
    if result != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
