//! View-only reads. Writes and edit validation always reopen the original file.
use super::{binary_type, read_error, BinarySnapshot};
use crate::{git::FileStamp, ActorId, Error, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::{
    DocumentChunk, DocumentSnapshot, FileChunk, DOCUMENT_CHUNK_BYTES, MAX_DOCUMENT_VIEW_BYTES, MAX_FILE_BYTES,
};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::Read,
    path::PathBuf,
    sync::Arc,
};

pub(super) enum Snapshot {
    Text(DocumentSnapshot),
    Binary(BinarySnapshot),
}

impl Snapshot {
    fn revision(&self) -> &str {
        match self {
            Self::Text(snapshot) => &snapshot.revision,
            Self::Binary(snapshot) => &snapshot.revision,
        }
    }

    fn capacity(&self) -> usize {
        match self {
            Self::Text(snapshot) => snapshot.text.capacity(),
            Self::Binary(snapshot) => snapshot.bytes.capacity(),
        }
    }
}

struct Cached {
    path: PathBuf,
    stamp: FileStamp,
    snapshot: Arc<Snapshot>,
}

/// File identity and timestamps index the last content revision for each resolved path.
#[derive(Default)]
pub(crate) struct SnapshotCache(VecDeque<Cached>);

impl SnapshotCache {
    fn insert(&mut self, item: Cached) {
        self.0.retain(|old| old.path != item.path);
        self.0.push_front(item);
        while self.0.len() > 8
            || self.0.iter().map(|s| s.snapshot.capacity()).sum::<usize>() > MAX_FILE_BYTES as usize
        {
            self.0.pop_back();
        }
    }
}

impl ToryoCore {
    // Callers must authorize and resolve the path even on cache hits.
    pub(super) fn view_snapshot(
        &self,
        path: PathBuf,
        revision: Option<&str>,
        reuse: bool,
    ) -> Result<Arc<Snapshot>, Error> {
        let metadata = fs::symlink_metadata(&path).map_err(read_error)?;
        if !metadata.is_file() {
            return Err(Error::InvalidInput);
        }
        let size = metadata.len();
        let binary = binary_type(&path).is_some();
        let limit = if binary {
            MAX_FILE_BYTES
        } else {
            MAX_DOCUMENT_VIEW_BYTES as u64
        };
        if size > limit {
            return Err(Error::DocumentTooLarge);
        }
        let stamp = FileStamp::of(metadata);
        let cache = || {
            self.inner
                .document_snapshots
                .lock()
                .map_err(|_| Error::Unavailable)
        };
        if reuse {
            let cache = cache()?;
            if let Some(hit) = cache
                .0
                .iter()
                .find(|item| item.path == path && item.stamp == stamp)
            {
                if revision.is_some_and(|id| id != hit.snapshot.revision()) {
                    return Err(Error::DocumentRevisionChanged);
                }
                return Ok(Arc::clone(&hit.snapshot));
            }
        }

        let snapshot = if binary {
            let mut file = Self::load_binary_snapshot(path.clone())?;
            file.bytes.shrink_to_fit();
            Snapshot::Binary(file)
        } else {
            let mut text = String::with_capacity(size as usize);
            let count = File::open(&path)
                .map_err(read_error)?
                .take(size)
                .read_to_string(&mut text)
                .map_err(read_error)?;
            if count as u64 != size {
                return Err(Error::DocumentRevisionChanged);
            }
            if text.contains('\0') {
                return Err(Error::InvalidInput);
            }
            Snapshot::Text(DocumentSnapshot::new(text))
        };
        if FileStamp::of(fs::symlink_metadata(&path).map_err(read_error)?) != stamp
            || revision.is_some_and(|id| id != snapshot.revision())
        {
            return Err(Error::DocumentRevisionChanged);
        }
        let snapshot = Arc::new(snapshot);
        cache()?.insert(Cached {
            path,
            stamp,
            snapshot: Arc::clone(&snapshot),
        });
        Ok(snapshot)
    }

    pub(super) fn text_revision(&self, path: PathBuf) -> Result<String, Error> {
        Ok(self.view_snapshot(path, None, true)?.revision().to_owned())
    }

    pub fn read_document_range(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        relative_path: &str,
        offset: usize,
        length: usize,
        revision: Option<&str>,
    ) -> Result<DocumentChunk, Error> {
        if !(1..=DOCUMENT_CHUNK_BYTES).contains(&length) || (offset != 0 && revision.is_none()) {
            return Err(Error::InvalidInput);
        }
        let path = self.resolve_document_path(actor, workspace, relative_path)?;
        if binary_type(&path).is_some() {
            return Err(Error::InvalidInput);
        }
        let snapshot = self.view_snapshot(path, revision, true)?;
        let Snapshot::Text(DocumentSnapshot { text, revision }) = snapshot.as_ref() else {
            return Err(Error::InvalidInput);
        };
        if !text.is_char_boundary(offset) {
            return Err(Error::InvalidInput);
        }
        let end = text.floor_char_boundary(offset + length);
        // Reject too short a request instead of returning a non-advancing cursor.
        if end == offset && end < text.len() {
            return Err(Error::InvalidInput);
        }
        Ok(DocumentChunk {
            revision: revision.clone(),
            offset,
            total_bytes: text.len(),
            text: text[offset..end].to_owned(),
            has_more: end < text.len(),
        })
    }

    pub fn read_file_chunk_at_revision(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        relative_path: &str,
        offset: u64,
        revision: Option<&str>,
    ) -> Result<FileChunk, Error> {
        let path = self.resolve_document_path(actor, workspace, relative_path)?;
        if binary_type(&path).is_none() {
            return Err(Error::InvalidInput);
        }
        // Start an unbound transfer with fresh document metadata, including any sidecar.
        let snapshot = self.view_snapshot(path, revision, offset != 0 || revision.is_some())?;
        let Snapshot::Binary(file) = snapshot.as_ref() else {
            return Err(Error::InvalidInput);
        };
        file.chunk(offset)
    }
}
