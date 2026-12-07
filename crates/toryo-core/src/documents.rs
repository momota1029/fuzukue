use crate::{git, paths, ActorId, Error, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::{valid_document_text, DocumentSnapshot, FileChunk, FileEntry, MAX_DOCUMENT_BYTES};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[cfg(any(target_os = "linux", windows))]
mod rename;
#[cfg(any(target_os = "linux", windows))]
mod write;
#[cfg(unix)]
mod generation;
pub(crate) mod source;

#[cfg(not(unix))]
impl ToryoCore {
    pub fn publish_documents(
        &self,
        _actor: &ActorId,
        _job: &crate::JobId,
        _generation: fuzukue_server_protocol::DocumentGeneration,
    ) -> Result<fuzukue_server_protocol::PublishedDocuments, Error> {
        Err(Error::DocumentWriteUnavailable)
    }
}

fn github_url(remote: &str) -> Option<String> {
    let path = remote.strip_prefix("https://github.com/")
        .or_else(|| remote.strip_prefix("git@github.com:"))
        .or_else(|| remote.strip_prefix("ssh://git@github.com/"))?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    let valid = |part: &str| !part.is_empty() && part.bytes().all(|byte|
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    (valid(owner) && valid(repo)).then(|| format!("https://github.com/{owner}/{repo}"))
}

impl ToryoCore {
    /// Read one page of commits reachable from the registered workspace's HEAD.
    pub fn git_history(
        &self, actor: &ActorId, workspace: &WorkspaceId, skip: usize, head: Option<&str>,
    ) -> Result<(Vec<fuzukue_server_protocol::HistoryCommit>, Option<String>), Error> {
        let root = self.document_root(actor, workspace)?;
        let remote = git::read_command(&root).args(["remote", "get-url", "origin"]).output()?;
        let github = remote.status.success().then(|| String::from_utf8_lossy(&remote.stdout))
            .and_then(|remote| github_url(remote.trim()));
        if head.is_some_and(|hash| !matches!(hash.len(), 40 | 64) || !hash.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(Error::InvalidInput);
        }
        let output = git::read_command(&root)
            .args(["log", "-128", &format!("--skip={skip}"), "--format=%H%x00%ct%x00%s", head.unwrap_or("HEAD"), "--"])
            .output()?;
        if !output.status.success() {
            let head = git::read_command(&root).args(["rev-parse", "--verify", "HEAD"]).output()?;
            return if head.status.success() { Err(Error::Unavailable) } else { Ok((Vec::new(), github)) };
        }
        let commits = String::from_utf8_lossy(&output.stdout).lines().filter_map(|line| {
            let mut fields = line.splitn(3, '\0');
            Some(fuzukue_server_protocol::HistoryCommit {
                hash: fields.next()?.to_owned(),
                timestamp: fields.next()?.parse().ok()?,
                subject: fields.next()?.chars().take(512).collect(),
            })
        }).collect();
        Ok((commits, github))
    }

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

    /// List immediate entries of a directory in the actor's registered workspace.
    pub fn list_files(&self, actor: &ActorId, workspace: &WorkspaceId, relative_path: &str) -> Result<Vec<FileEntry>, Error> {
        let root = self.document_root(actor, workspace)?;
        let dir = if relative_path.is_empty() { root.clone() } else { document_path(&root, relative_path)? };
        let mut entries = Vec::new();
        for entry in fs::read_dir(dir).map_err(read_error)? {
            let entry = entry.map_err(read_error)?;
            let kind = entry.file_type().map_err(read_error)?;
            if !kind.is_file() && !kind.is_dir() { continue; }
            let Ok(name) = entry.file_name().into_string() else { continue };
            if name.contains(['/', '\\', '\0']) || !paths::relative(Path::new(&name)) { continue; }
            let relative_path = if relative_path.is_empty() { name.clone() } else { format!("{relative_path}/{name}") };
            entries.push(FileEntry { name, relative_path, is_directory: kind.is_dir(), document_id: None });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    /// Read a bounded base64 chunk with a revision of the entire file.
    pub fn read_file_chunk(&self, actor: &ActorId, workspace: &WorkspaceId, relative_path: &str, offset: u64) -> Result<FileChunk, Error> {
        let root = self.document_root(actor, workspace)?;
        let path = document_path(&root, relative_path)?;
        if !fs::symlink_metadata(&path).map_err(read_error)?.is_file() { return Err(Error::InvalidInput); }
        let media_type = match path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
            "pdf" => "application/pdf", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif", "webp" => "image/webp", _ => return Err(Error::InvalidInput),
        };
        let mut bytes = Vec::new();
        File::open(path).map_err(read_error)?.take(50 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(read_error)?;
        if bytes.len() > 50 * 1024 * 1024 || offset > bytes.len() as u64 { return Err(Error::InvalidInput); }
        let start = offset as usize;
        let end = (start + 384 * 1024).min(bytes.len());
        Ok(FileChunk { revision: format!("{:x}", Sha256::digest(&bytes)), media_type: media_type.into(),
            size: bytes.len() as u64, offset, data: STANDARD.encode(&bytes[start..end]) })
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

fn relative_document_path(relative_path: &str) -> Result<&Path, Error> {
    let relative = Path::new(relative_path);
    if relative_path.contains(['\\', '\0'])
        || relative_path
            .split('/')
            .any(|part| matches!(part, "" | "." | ".."))
        || !paths::relative(relative)
    {
        return Err(Error::OutsideWorkspace);
    }
    Ok(relative)
}

fn document_path(root: &Path, relative_path: &str) -> Result<PathBuf, Error> {
    let relative = relative_document_path(relative_path)?;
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
