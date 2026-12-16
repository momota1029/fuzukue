use crate::{git, paths, ActorId, Error, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::{valid_document_text, DocumentSnapshot, FileChunk, FileEntry, FILE_CHUNK_BYTES, MAX_DOCUMENT_BYTES, MAX_FILE_BYTES};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod rename;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
mod write;
#[cfg(unix)]
mod generation;
mod citations;
mod synctex_navigation;
pub(crate) mod source;
mod pdf;
pub(crate) mod preflight;
mod ranges;
pub(crate) use ranges::SnapshotCache;

#[cfg(target_os = "macos")]
fn rename_with_flags(source: &Path, destination: &Path, flags: libc::c_uint) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let source = CString::new(source.as_os_str().as_bytes())?;
    let destination = CString::new(destination.as_os_str().as_bytes())?;
    // Both paths remain NUL-terminated and live through the call. Never
    // fall back to an overwriting rename on filesystems without these flags.
    if unsafe { libc::renamex_np(source.as_ptr(), destination.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) struct BinarySnapshot {
    bytes: Vec<u8>,
    pdf_revision: Option<fuzukue_server_protocol::PdfRevision>,
    revision: String,
    media_type: &'static str,
}

impl BinarySnapshot {
    pub(crate) fn chunk(&self, offset: u64) -> Result<FileChunk, Error> {
        if offset > self.bytes.len() as u64 { return Err(Error::InvalidInput); }
        let start = offset as usize;
        let end = (start + FILE_CHUNK_BYTES).min(self.bytes.len());
        Ok(FileChunk {
            pdf_revision: self.pdf_revision.clone(),
            revision: self.revision.clone(), media_type: self.media_type.into(),
            size: self.bytes.len() as u64, offset, data: STANDARD.encode(&self.bytes[start..end]),
        })
    }
}

fn binary_type(path: &Path) -> Option<&'static str> {
    Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "pdf" => "application/pdf", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif", "webp" => "image/webp", _ => return None,
    })
}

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
        self.git_history_at(actor, Some(workspace), None, skip, head)
    }

    pub(crate) fn git_history_at(
        &self, actor: &ActorId, workspace: Option<&WorkspaceId>, directory: Option<&str>,
        skip: usize, head: Option<&str>,
    ) -> Result<(Vec<fuzukue_server_protocol::HistoryCommit>, Option<String>), Error> {
        let root = self.source_root(actor, workspace, directory)?;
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
        read_snapshot_with_limit(&self.resolve_document_path(actor, workspace, relative_path)?)
    }

    /// Only the owner command can supply an environment root. The server
    /// resolves it from the user's saved folders, never from the requested path.
    pub(crate) fn create_file(
        &self, actor: &ActorId, workspace: &WorkspaceId, reference: Option<&str>, dir: &str, name: &str,
    ) -> Result<String, Error> {
        if !fuzukue_server_protocol::valid_creation_path(dir, name) {
            return Err(Error::InvalidInput);
        }
        let _lock = self.inner.document_write_lock.lock().map_err(|_| Error::Unavailable)?;
        let (root, prefix) = if workspace.0 == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT {
            let path = reference.ok_or(Error::OutsideWorkspace)?;
            (native_path(path)?, path)
        } else {
            let root = self.document_root(actor, workspace)?;
            let prefix = reference.unwrap_or_default();
            let root = if prefix.is_empty() { root } else { document_path(&root, prefix)? };
            (root, prefix)
        };
        let relative = if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") };
        create_empty_file(&root, &relative)?;
        Ok(if prefix.is_empty() { relative } else { format!("{}/{relative}", prefix.trim_end_matches(['/', '\\'])) })
    }

    /// List immediate entries of a directory in the actor's registered workspace.
    pub fn list_files(&self, actor: &ActorId, workspace: &WorkspaceId, relative_path: &str) -> Result<Vec<FileEntry>, Error> {
        if workspace.0 == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT {
            return list_native_files(relative_path);
        }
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
            let metadata = entry.metadata().ok();
            entries.push(file_entry(name, relative_path, kind.is_dir(), metadata.as_ref()));
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    /// Read a bounded base64 chunk with a revision of the entire file.
    pub fn read_file_chunk(&self, actor: &ActorId, workspace: &WorkspaceId, relative_path: &str, offset: u64) -> Result<FileChunk, Error> {
        self.read_file_chunk_at_revision(actor, workspace, relative_path, offset, None)
    }

    pub(crate) fn binary_snapshot(&self, actor: &ActorId, workspace: &WorkspaceId, relative_path: &str) -> Result<BinarySnapshot, Error> {
        Self::load_binary_snapshot(self.resolve_document_path(actor, workspace, relative_path)?)
    }

    fn load_binary_snapshot(path: PathBuf) -> Result<BinarySnapshot, Error> {
        let file = open_document_file(&path)?;
        Self::load_open_binary_snapshot(&path, file)
    }

    fn load_open_binary_snapshot(path: &Path, file: File) -> Result<BinarySnapshot, Error> {
        let media_type = binary_type(path).ok_or(Error::InvalidInput)?;
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes).map_err(read_error)?;
        if bytes.len() as u64 > MAX_FILE_BYTES { return Err(Error::DocumentTooLarge); }
        let revision = format!("{:x}", Sha256::digest(&bytes));
        let pdf_revision = (media_type == "application/pdf")
            .then(|| synctex_navigation::completed_build(path, &revision)).flatten();
        Ok(BinarySnapshot { revision, pdf_revision, bytes, media_type })
    }

    // A watcher needs a digest, not a base64 chunk or all the source text.
    pub fn file_revision(&self, actor: &ActorId, workspace: &WorkspaceId, relative_path: &str) -> Result<String, Error> {
        let path = self.resolve_document_path(actor, workspace, relative_path)?;
        if binary_type(&path).is_none() {
            return self.text_revision(path);
        }
        let mut file = open_document_file(&path)?.take(MAX_FILE_BYTES + 1);
        let mut hash = Sha256::new();
        let mut buffer = [0u8; 32768];
        loop {
            let count = file.read(&mut buffer).map_err(read_error)?;
            if count == 0 { return Ok(format!("{:x}", hash.finalize())); }
            if file.limit() == 0 { return Err(Error::DocumentTooLarge); }
            hash.update(&buffer[..count]);
        }
    }

    fn source_root(&self, actor: &ActorId, workspace: Option<&WorkspaceId>, directory: Option<&str>) -> Result<PathBuf, Error> {
        if let Some(directory) = directory {
            let root = native_path(directory)?;
            return root.is_dir().then_some(root).ok_or(Error::InvalidRoot);
        }
        self.document_root(actor, workspace.ok_or(Error::InvalidRoot)?)
    }

    fn resolve_document_path(&self, actor: &ActorId, workspace: &WorkspaceId, path: &str) -> Result<PathBuf, Error> {
        if workspace.0 == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT {
            native_document_path(path)
        } else {
            document_path(&self.document_root(actor, workspace)?, path)
        }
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

fn create_empty_file(root: &Path, relative: &str) -> Result<(), Error> {
    let path = relative_document_path(relative)?;
    let name = path.file_name().ok_or(Error::InvalidInput)?;
    let parent = match relative.rsplit_once('/') {
        Some((dir, _)) => document_path(root, dir)?,
        None => root.to_owned(),
    };
    #[cfg(unix)]
    let created = {
        use rustix::fs::{open, openat, Mode, OFlags};
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY;
        let mut fd = open(root, flags, Mode::empty()).map_err(|_| Error::OutsideWorkspace)?;
        for part in parent.strip_prefix(root).map_err(|_| Error::OutsideWorkspace)? {
            fd = openat(&fd, part, flags, Mode::empty()).map_err(|_| Error::OutsideWorkspace)?;
        }
        openat(&fd, name, OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::WRONLY | OFlags::CLOEXEC,
            Mode::from_bits_truncate(0o666)).map_err(io::Error::from)
    };
    #[cfg(not(unix))]
    let created = File::create_new(parent.join(name));
    created.map(|_| ()).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => Error::DocumentDestinationExists,
        io::ErrorKind::PermissionDenied => Error::Forbidden,
        _ => read_error(e),
    })
}

fn native_path(path: &str) -> Result<PathBuf, Error> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(Error::InvalidInput);
    }
    path.canonicalize().map_err(read_error)
}

fn native_document_path(path: &str) -> Result<PathBuf, Error> {
    let canonical = native_path(path)?;
    // Unix document IDs identify the exact path listed by the owning host.
    // A symlink inserted after listing must not redirect a registered document.
    #[cfg(unix)]
    if canonical.as_os_str() != std::ffi::OsStr::new(path) {
        return Err(Error::OutsideWorkspace);
    }
    Ok(canonical)
}

fn home_directory() -> Result<PathBuf, Error> {
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(variable).map(PathBuf::from).ok_or(Error::Unavailable)
}

pub(crate) fn list_native_files(path: &str) -> Result<Vec<FileEntry>, Error> {
    let path = if path.is_empty() {
        home_directory()?.canonicalize().map_err(read_error)?
    } else {
        native_document_path(path)?
    };
    let entry = |path: PathBuf, metadata: &Metadata| -> Option<FileEntry> {
        let name = path.file_name()?.to_str()?.to_owned();
        let display = path.to_str()?;
        #[cfg(not(windows))]
        let relative_path = display.to_owned();
        #[cfg(windows)]
        let relative_path = if let Some(unc) = display.strip_prefix(r"\\?\UNC\") {
            format!("//{}", unc.replace('\\', "/"))
        } else {
            display.strip_prefix(r"\\?\").unwrap_or(display).replace('\\', "/")
        };
        Some(file_entry(name, relative_path, metadata.is_dir(), Some(metadata)))
    };
    let kind = fs::metadata(&path).map_err(read_error)?;
    if kind.is_file() {
        return Ok(entry(path, &kind).into_iter().collect());
    }
    let mut entries = Vec::new();
    for item in fs::read_dir(path).map_err(read_error)? {
        let item = item.map_err(read_error)?;
        #[cfg(unix)]
        let metadata = fs::symlink_metadata(item.path());
        #[cfg(not(unix))]
        let metadata = fs::metadata(item.path());
        if let Ok(kind) = metadata {
            if kind.is_dir() || kind.is_file() {
                let path = item.path();
                #[cfg(not(unix))]
                let path = if kind.is_file() { path.canonicalize().map_err(read_error)? } else { path };
                entries.extend(entry(path, &kind));
            }
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

fn file_entry(name: String, relative_path: String, is_directory: bool, metadata: Option<&Metadata>) -> FileEntry {
    let size = metadata.filter(|item| item.is_file()).map(Metadata::len);
    let modified = metadata.and_then(|item| {
        let time = item.modified().ok()?;
        match time.duration_since(UNIX_EPOCH) {
            Ok(duration) => i64::try_from(duration.as_secs()).ok(),
            Err(error) => {
                let duration = error.duration();
                let seconds = i64::try_from(duration.as_secs()).ok()?;
                (-seconds).checked_sub(i64::from(duration.subsec_nanos() != 0))
            }
        }
    });
    FileEntry { name, relative_path, is_directory, document_id: None, size, modified }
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
    read_snapshot_with_limit(path).map_err(|error| match error {
        Error::DocumentTooLarge => Error::InvalidInput,
        error => error,
    })
}

fn read_snapshot_with_limit(path: &Path) -> Result<DocumentSnapshot, Error> {
    let mut bytes = Vec::new();
    open_document_file(path)?
        .take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(read_error)?;
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(Error::DocumentTooLarge);
    }
    let text = String::from_utf8(bytes).map_err(|_| Error::InvalidInput)?;
    if !valid_document_text(&text) {
        return Err(Error::InvalidInput);
    }
    Ok(DocumentSnapshot::new(text))
}

fn open_document_file(path: &Path) -> Result<File, Error> {
    #[cfg(unix)]
    let file: File = {
        use rustix::fs::{open, openat, Mode, OFlags};
        use std::path::Component;

        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let map = |error: rustix::io::Errno| read_error(error.into());
        let mut directory = open("/", flags | OFlags::DIRECTORY, Mode::empty()).map_err(map)?;
        let mut parts = path.components();
        if parts.next() != Some(Component::RootDir) {
            return Err(Error::OutsideWorkspace);
        }
        let mut parts = parts.peekable();
        loop {
            let Some(Component::Normal(name)) = parts.next() else {
                return Err(Error::OutsideWorkspace);
            };
            if parts.peek().is_none() {
                break openat(&directory, name, flags | OFlags::NONBLOCK, Mode::empty())
                    .map_err(map)?.into();
            }
            directory = openat(&directory, name, flags | OFlags::DIRECTORY, Mode::empty()).map_err(map)?;
        }
    };
    #[cfg(not(unix))]
    let file = {
        if !fs::symlink_metadata(path).map_err(read_error)?.is_file() {
            return Err(Error::InvalidInput);
        }
        File::open(path).map_err(read_error)?
    };
    if !file.metadata().map_err(read_error)?.is_file() {
        return Err(Error::InvalidInput);
    }
    Ok(file)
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
