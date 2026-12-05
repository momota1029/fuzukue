use crate::{git, paths, ActorId, Error, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::{valid_document_text, DocumentSnapshot, MAX_DOCUMENT_BYTES};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[cfg(any(target_os = "linux", windows))]
mod write;

impl ToryoCore {
    /// Read a UTF-8 file from the owning actor's registered workspace.
    pub fn read_document(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        relative_path: &str,
    ) -> Result<DocumentSnapshot, Error> {
        let root = self.document_root(actor, workspace)?;
        read_snapshot(&document_path(&root, relative_path)?)
    }

    fn document_root(&self, actor: &ActorId, workspace: &WorkspaceId) -> Result<PathBuf, Error> {
        let (root, identity) = {
            let runtime = self.inner.lock()?;
            let entry = runtime.state.workspace(actor, workspace)?;
            (entry.workspace.root.clone(), entry.identity.clone())
        };
        git::verify(&root, &identity)?;
        Ok(root)
    }
}

fn document_path(root: &Path, relative_path: &str) -> Result<PathBuf, Error> {
    let relative = Path::new(relative_path);
    if relative_path.contains(['\\', '\0'])
        || relative_path
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
        || !paths::relative(relative)
    {
        return Err(Error::OutsideWorkspace);
    }
    let mut path = root.to_owned();
    for part in relative.components() {
        path.push(part);
        if fs::symlink_metadata(&path)
            .map_err(read_error)?
            .is_symlink()
        {
            return Err(Error::OutsideWorkspace);
        }
    }
    let canonical = path.canonicalize().map_err(read_error)?;
    if !canonical.strip_prefix(root).is_ok_and(paths::relative) {
        return Err(Error::OutsideWorkspace);
    }
    Ok(canonical)
}

fn read_snapshot(path: &Path) -> Result<DocumentSnapshot, Error> {
    if !fs::symlink_metadata(path).map_err(read_error)?.is_file() {
        return Err(Error::InvalidInput);
    }
    let mut text = String::new();
    File::open(path)
        .map_err(read_error)?
        .take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(read_error)?;
    if !valid_document_text(&text) {
        return Err(Error::InvalidInput);
    }
    Ok(DocumentSnapshot::new(text))
}

fn read_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::NotFound => Error::NotFound,
        io::ErrorKind::PermissionDenied => Error::Forbidden,
        io::ErrorKind::InvalidData => Error::InvalidInput,
        _ => Error::Unavailable,
    }
}

#[cfg(test)]
mod tests;
