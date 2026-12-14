//! Size diagnostics only. A passing size check says nothing about encoding or PDF validity.
use super::{binary_type, read_error};
use crate::{paths, ActorId, Error, ToryoCore, WorkspaceId};
use fuzukue_server_protocol::{MAX_DOCUMENT_BYTES, MAX_DOCUMENT_VIEW_BYTES, MAX_FILE_BYTES};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DocumentLimit {
    #[serde(with = "crate::paths::readable")]
    pub relative_path: PathBuf,
    pub size: u64,
    pub limit: u64,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct DocumentPreflight {
    pub files: Vec<DocumentLimit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
}

impl DocumentPreflight {
    pub(crate) fn record(&mut self, path: &Path, size: u64) {
        if size <= MAX_DOCUMENT_BYTES as u64 {
            return;
        }
        let mut check = |limit, reason: &str| {
            if size > limit {
                self.files.push(DocumentLimit {
                    relative_path: path.to_owned(),
                    size,
                    limit,
                    reason: reason.into(),
                });
            }
        };
        match binary_type(path) {
            Some("application/pdf") => check(MAX_FILE_BYTES, "pdf_view"),
            Some(_) => check(MAX_FILE_BYTES, "image_view"),
            None => {
                check(MAX_DOCUMENT_BYTES as u64, "text_edit");
                check(MAX_DOCUMENT_VIEW_BYTES as u64, "text_view");
            }
        }
    }

    /// Leave room for the surrounding version and escaped paths on the wire.
    pub(crate) fn page(self, offset: usize) -> Self {
        let mut page = Self::default();
        let mut budget = 128 * 1024;
        for file in self.files.into_iter().skip(offset) {
            let len = serde_json::to_vec(&file).expect("serializable path").len() + 1;
            if len > budget && !page.files.is_empty() {
                page.next_offset = Some(offset + page.files.len());
                break;
            }
            budget = budget.saturating_sub(len);
            page.files.push(file);
        }
        page
    }
}

/// Local migration check, including untracked and ignored files. Never follow links.
pub fn preflight_documents(root: &Path) -> Result<DocumentPreflight, Error> {
    let mut report = DocumentPreflight::default();
    let mut pending = vec![PathBuf::new()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(root.join(&dir)).map_err(read_error)? {
            let entry = entry.map_err(read_error)?;
            let path = dir.join(entry.file_name());
            if !paths::relative(&path) {
                continue;
            }
            let kind = entry.file_type().map_err(read_error)?;
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() {
                report.record(&path, entry.metadata().map_err(read_error)?.len());
            }
        }
    }
    report.files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(report)
}

impl ToryoCore {
    pub fn preflight_documents(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        offset: usize,
    ) -> Result<DocumentPreflight, Error> {
        Ok(preflight_documents(&self.document_root(actor, workspace)?)?.page(offset))
    }
}
