use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fuzukue_proto::{SourceCardBody, SourceCardIndex, SourceCardsSummary};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::Bookmark;

const DIRECTORY: &str = "manuscript-previews-v1";
const MAX_BYTES: usize = 1024 * 1024;
const MAX_ENTRIES: usize = 12;
pub(super) const ROWS: usize = 12;

#[derive(Serialize, Deserialize)]
pub(super) struct Preview {
    pub summary: SourceCardsSummary,
    pub offset: usize,
    pub rows: Vec<Arc<SourceCardIndex>>,
    pub bodies: Vec<Arc<SourceCardBody>>,
    pub bookmark: Bookmark,
}

impl Preview {
    fn valid(&self) -> bool {
        !self.rows.is_empty() && self.rows.len() <= ROWS
            && self.offset.checked_add(self.rows.len()).is_some_and(|end| end <= self.summary.units)
            && self.bookmark.offset.is_finite()
            && self.bookmark.item.checked_sub(self.offset).and_then(|index| self.rows.get(index))
                .is_some_and(|row| row.key == self.bookmark.key)
            && self.bodies.len() <= self.rows.len()
            && self.bodies.iter().any(|body| body.key == self.bookmark.key)
            && self.bodies.iter().all(|body| self.rows.iter().any(|row| row.key == body.key))
    }
}

#[derive(Clone)]
pub(super) struct Cache {
    directory: PathBuf,
    file: PathBuf,
}

impl Cache {
    pub fn new(base: &Path, server: [u8; 32], workspace: &str, root: &str) -> Self {
        let directory = base.join(DIRECTORY);
        let name = Sha256::new().chain_update(server)
            .chain_update(fuzukue_proto::PROTOCOL_VERSION.to_le_bytes())
            .chain_update((workspace.len() as u64).to_le_bytes())
            .chain_update(workspace).chain_update(root).finalize();
        let file = directory.join(format!("{name:x}.preview"));
        Self { directory, file }
    }

    pub fn load(&self) -> Option<Preview> {
        if !private_directory(&self.directory, false).ok()? {
            return None;
        }
        let file = open_private(&self.file, false).ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() > MAX_BYTES || bytes.len() < 32 {
            return None;
        }
        let (hash, json) = bytes.split_at(32);
        if hash != &Sha256::digest(json)[..] {
            return None;
        }
        let preview: Preview = serde_json::from_slice(json).ok()?;
        preview.valid().then_some(preview)
    }

    pub fn save(&self, preview: &Preview) -> anyhow::Result<()> {
        if !preview.valid() {
            return Ok(());
        }
        let mut json = LimitedJson(Vec::new());
        serde_json::to_writer(&mut json, preview)?;
        if !private_directory(&self.directory, true)? {
            return Ok(());
        }
        let lock = open_private(&self.directory.join(".lock"), true)?;
        lock.lock()?;
        let mut file = tempfile::Builder::new().prefix(".manuscript-preview-").tempfile_in(&self.directory)?;
        file.write_all(&Sha256::digest(&json.0))?;
        file.write_all(&json.0)?;
        file.persist(&self.file)?;
        self.evict()?;
        Ok(())
    }

    fn evict(&self) -> std::io::Result<()> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file() {
                continue;
            }
            if entry.file_name().to_string_lossy().starts_with(".manuscript-preview-") {
                fs::remove_file(path)?;
            } else if path.extension().is_some_and(|ext| ext == "preview") {
                let info = entry.metadata()?;
                if info.len() > MAX_BYTES as u64 {
                    fs::remove_file(path)?;
                } else if path != self.file {
                    entries.push((info.modified().ok(), path));
                }
            }
        }
        entries.sort_unstable();
        let excess = (entries.len() + 1).saturating_sub(MAX_ENTRIES);
        for (_, path) in entries.into_iter().take(excess) {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

struct LimitedJson(Vec<u8>);

impl Write for LimitedJson {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > MAX_BYTES - 32 - self.0.len() {
            return Err(std::io::Error::other("Manuscript preview exceeds the disk cache limit"));
        }
        self.0.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn private_directory(path: &Path, create: bool) -> std::io::Result<bool> {
    if create {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let info = fs::symlink_metadata(path)?;
    Ok(info.is_dir() && is_private(&info))
}

fn open_private(path: &Path, lock: bool) -> std::io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(lock).create(lock);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        use rustix::fs::OFlags;
        options.mode(0o600).custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = options.open(path)?;
    let info = file.metadata()?;
    if !info.is_file() || !is_private(&info) {
        return Err(std::io::Error::other("Expected a private manuscript cache file"));
    }
    Ok(file)
}

fn is_private(info: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        info.permissions().mode() & 0o077 == 0
    }
    #[cfg(not(unix))]
    {
        let _ = info;
        true
    }
}
