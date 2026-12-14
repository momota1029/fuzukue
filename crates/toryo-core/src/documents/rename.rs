use super::{document_path, read_error, read_snapshot, relative_document_path};
use crate::{
    expires, now, store::Operation, Accepted, ActorId, Error, RequestId, RequestState, ToryoCore,
    WorkspaceId,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

type FileIdentity = (u64, u64);

impl ToryoCore {
    /// Move a live UTF-8 document at the expected revision to a vacant workspace path.
    ///
    /// Replay with the same actor, request ID and arguments to recover the result.
    /// A pending record is reconciled against the original file's identity before
    /// Toryo attempts another move.
    pub fn rename_document(
        &self,
        actor: &ActorId,
        request: &RequestId,
        workspace: &WorkspaceId,
        source: &str,
        destination: &str,
        expected_revision: &str,
    ) -> Result<(), Error> {
        let _document_lock = self
            .inner
            .document_write_lock
            .lock()
            .map_err(|_| Error::Unavailable)?;
        let mut runtime = self.inner.lock()?;
        let native = workspace.0 == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT;
        let workspace_entry = if native { None } else { Some(runtime.state.workspace(actor, workspace)?) };
        let operation = Operation::RenameDocument {
            workspace: workspace.clone(),
            source: source.into(),
            destination: destination.into(),
            expected_revision: expected_revision.into(),
        };
        let time = now();
        let pending = if runtime
            .state
            .replay(actor, request, &operation, time)?
            .is_some()
        {
            let entry = runtime.state.request(actor, request, time)?;
            match &entry.record.state {
                RequestState::Completed => return Ok(()),
                RequestState::Failed(error) => return Err(error.clone()),
                RequestState::Pending => Some(
                    entry
                        .document_rename_file
                        .ok_or(Error::DocumentRenameUnconfirmed)?,
                ),
            }
        } else {
            None
        };

        let native_paths = |source: &str, destination: &str| -> Result<_, Error> {
            let source = Path::new(source);
            let destination = Path::new(destination);
            if !source.is_absolute() || !destination.is_absolute() || source.parent() != destination.parent() {
                return Err(Error::OutsideWorkspace);
            }
            let parent = source.parent().and_then(Path::to_str).ok_or(Error::InvalidInput)?;
            let source = source.file_name().and_then(|name| name.to_str()).ok_or(Error::InvalidInput)?.to_owned();
            let destination = destination.file_name().and_then(|name| name.to_str()).ok_or(Error::InvalidInput)?.to_owned();
            Ok((super::native_path(parent)?, source, destination))
        };
        let paths = if let Some(entry) = workspace_entry {
            let root = entry.workspace.root.clone();
            crate::git::verify(&root, &entry.identity).map(|()| (root, source.to_owned(), destination.to_owned()))
        } else {
            native_paths(source, destination)
        };
        let (root, source, destination) = paths.map_err(|error| {
            if pending.is_some() { Error::DocumentRenameUnconfirmed } else { error }
        })?;
        if let Some(identity) = pending {
            let result = reconcile(&root, &source, &destination, expected_revision, identity);
            finish(self, &mut runtime, actor, request, &result)?;
            return result;
        }

        let prepared = prepare(&root, &source, &destination, expected_revision);
        let mut state = runtime.state.clone();
        state.accept(
            actor,
            request,
            operation,
            Accepted::DocumentRename,
            match &prepared {
                Ok(_) => RequestState::Pending,
                Err(error) => RequestState::Failed(error.clone()),
            },
            expires(self.inner.retention.requests),
        );
        if let Ok((_, _, identity)) = &prepared {
            state.request_entry_mut(actor, request).document_rename_file = Some(*identity);
        }
        self.inner.commit(&mut runtime, state)?;

        let (source, destination, _) = prepared?;
        let result = move_file(&source, &destination);
        finish(self, &mut runtime, actor, request, &result)?;
        result
    }
}

fn finish(
    core: &ToryoCore,
    runtime: &mut crate::Runtime,
    actor: &ActorId,
    request: &RequestId,
    result: &Result<(), Error>,
) -> Result<(), Error> {
    let mut state = runtime.state.clone();
    let entry = state.request_entry_mut(actor, request);
    entry.document_rename_file = None;
    entry.record.state = match result {
        Ok(()) => RequestState::Completed,
        Err(error) => RequestState::Failed(error.clone()),
    };
    core.inner
        .commit(runtime, state)
        .map_err(|_| Error::DocumentRenameUnconfirmed)
}

fn prepare(
    root: &Path,
    source: &str,
    destination: &str,
    expected_revision: &str,
) -> Result<(PathBuf, PathBuf, FileIdentity), Error> {
    if source == destination {
        return Err(Error::InvalidInput);
    }
    validate_rename_path(source)?;
    let source = document_path(root, source)?;
    let destination = rename_path(root, destination)?;
    ensure_vacant(&destination)?;
    let identity = file_identity_at(&source)?.ok_or(Error::InvalidInput)?;
    check_revision(&source, expected_revision)?;
    Ok((source, destination, identity))
}

fn reconcile(
    root: &Path,
    source: &str,
    destination: &str,
    expected_revision: &str,
    identity: FileIdentity,
) -> Result<(), Error> {
    let source_path = rename_path(root, source).map_err(|_| Error::DocumentRenameUnconfirmed)?;
    let destination_path =
        rename_path(root, destination).map_err(|_| Error::DocumentRenameUnconfirmed)?;
    let source_identity =
        file_identity_at(&source_path).map_err(|_| Error::DocumentRenameUnconfirmed)?;
    if source_identity == Some(identity) {
        ensure_vacant(&destination_path)?;
        let source_path = document_path(root, source)?;
        check_revision(&source_path, expected_revision)?;
        return move_file(&source_path, &destination_path);
    }
    let destination_identity =
        file_identity_at(&destination_path).map_err(|_| Error::DocumentRenameUnconfirmed)?;
    if destination_identity == Some(identity) {
        return Ok(());
    }
    Err(Error::DocumentRenameUnconfirmed)
}

fn check_revision(path: &Path, expected_revision: &str) -> Result<(), Error> {
    if read_snapshot(path)?.revision != expected_revision {
        return Err(Error::DocumentRevisionChanged);
    }
    Ok(())
}

fn rename_path(root: &Path, path: &str) -> Result<PathBuf, Error> {
    let relative = validate_rename_path(path)?;
    let parent = match path.rsplit_once('/') {
        Some((parent, _)) => document_path(root, parent)?,
        None => root.to_owned(),
    };
    if !fs::metadata(&parent).map_err(read_error)?.is_dir() {
        return Err(Error::InvalidInput);
    }
    Ok(parent.join(relative.file_name().ok_or(Error::InvalidInput)?))
}

fn validate_rename_path(path: &str) -> Result<&Path, Error> {
    let relative = relative_document_path(path)?;
    if cfg!(windows) && path.split('/').any(|part| part.ends_with(['.', ' '])) {
        return Err(Error::InvalidInput);
    }
    Ok(relative)
}

fn ensure_vacant(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(Error::DocumentDestinationExists),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(read_error(error)),
    }
}

fn file_identity_at(path: &Path) -> Result<Option<FileIdentity>, Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => file_identity(path, &metadata).map(Some),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(read_error(error)),
    }
}

#[cfg(unix)]
fn file_identity(_path: &Path, metadata: &fs::Metadata) -> Result<FileIdentity, Error> {
    use std::os::unix::fs::MetadataExt;

    Ok((metadata.dev(), metadata.ino()))
}

#[cfg(windows)]
fn file_identity(path: &Path, _metadata: &fs::Metadata) -> Result<FileIdentity, Error> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };

    let file = fs::File::open(path).map_err(read_error)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The open handle and output buffer remain valid until the call returns.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(read_error(io::Error::last_os_error()));
    }
    Ok((
        info.dwVolumeSerialNumber.into(),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

fn move_file(source: &Path, destination: &Path) -> Result<(), Error> {
    ensure_vacant(destination)?;
    move_no_replace(source, destination).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists || fs::symlink_metadata(destination).is_ok()
        {
            return Error::DocumentDestinationExists;
        }
        match error.kind() {
            io::ErrorKind::Unsupported | io::ErrorKind::CrossesDevices => {
                Error::DocumentRenameUnavailable
            }
            _ => read_error(error),
        }
    })
}

#[cfg(target_os = "macos")]
fn move_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    super::rename_with_flags(source, destination, libc::RENAME_EXCL)
}

#[cfg(target_os = "linux")]
fn move_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let source = CString::new(source.as_os_str().as_bytes())?;
    let destination = CString::new(destination.as_os_str().as_bytes())?;
    // The NUL-terminated paths remain valid during the syscall.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn move_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let (source, destination) = (wide(source), wide(destination));
    // Flags zero forbid replacement and cross-volume copy-and-delete.
    // Both NUL-terminated paths remain valid until the call returns.
    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests;
