use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Legacy peers only accept a JSON string up to this many UTF-8 bytes.
pub const LEGACY_DOCUMENT_BYTES: usize = 64 * 1024;
/// Inclusive limit per file. See document_text for the two-text frame budget.
pub const MAX_DOCUMENT_BYTES: usize = 256 * 1024;
/// Includes the terminating newline on both hops.
pub const DOCUMENT_FRAME_BYTES: usize = 1024 * 1024;

/// View-only text never travels in a single frame or an edit context.
pub const MAX_DOCUMENT_VIEW_BYTES: usize = 4 * 1024 * 1024;
/// Even six bytes of JSON escaping per byte fit a 1 MiB frame.
pub const DOCUMENT_CHUNK_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentChunk {
    pub revision: String,
    pub offset: usize,
    pub total_bytes: usize,
    pub text: String,
    pub has_more: bool,
}

impl DocumentChunk {
    /// Check the frame before appending. The receiver still verifies the final digest.
    pub fn matches_request(&self, offset: usize, length: usize, revision: Option<&str>) -> bool {
        self.offset == offset
            && (1..=DOCUMENT_CHUNK_BYTES).contains(&length)
            && self.total_bytes <= MAX_DOCUMENT_VIEW_BYTES
            && self.text.len() <= length
            && !self.text.contains('\0')
            && self.revision.len() == 64
            && self.revision.bytes().all(|b| b.is_ascii_hexdigit())
            && revision.map_or(offset == 0, |id| id == self.revision)
            && offset.checked_add(self.text.len()).is_some_and(|end| {
                end <= self.total_bytes && self.has_more == (end < self.total_bytes)
                    && (!self.has_more || !self.text.is_empty())
            })
    }
}

/// The exact UTF-8 text and opaque content revision returned by Toryo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentSnapshot {
    pub revision: String,
    #[serde(with = "crate::document_text")]
    pub text: String,
}

impl DocumentSnapshot {
    pub fn new(text: String) -> Self {
        Self {
            revision: format!("{:x}", Sha256::digest(text.as_bytes())),
            text,
        }
    }

    pub fn is_valid(&self) -> bool {
        valid_document_text(&self.text)
            && self.revision == format!("{:x}", Sha256::digest(self.text.as_bytes()))
    }
}

pub fn valid_document_text(text: &str) -> bool {
    text.len() <= MAX_DOCUMENT_BYTES && !text.contains('\0')
}

/// A half-open UTF-8 byte range in the send-time document text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentRange {
    pub start: usize,
    pub end: usize,
}

/// The client's frozen edit context when submitting an instruction.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentEditContext {
    pub base: DocumentSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<DocumentRange>,
}

impl DocumentEditContext {
    pub fn is_valid(&self) -> bool {
        self.base.is_valid()
            && self
                .selection
                .as_ref()
                .is_none_or(|range| self.base.text.get(range.start..range.end).is_some())
    }
}

/// Locates a completed edit proposal in conversation history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct DocumentEditReference {
    pub document_id: String,
    pub client_request_id: String,
}

/// Replacement text expressed against the base revision of the instruction.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentEditProposal {
    pub base_revision: String,
    #[serde(with = "crate::document_text")]
    pub text: String,
}

/// One proposed change withheld from the merge. The range refers to the base.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentEditConflict {
    pub base_range: DocumentRange,
    #[serde(with = "crate::document_text")]
    pub proposed_text: String,
}

/// A preview against the latest read. Conflicting areas keep their latest text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentEditPreview {
    pub current_revision: String,
    #[serde(with = "crate::document_text")]
    pub text: String,
    pub conflicts: Vec<DocumentEditConflict>,
}

/// How to recover the file displaced by a document save on its Toryo host.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentRecoveryNotice {
    /// Path relative to the registered workspace root.
    pub recovery_path: String,
    pub message: String,
}

/// The outcome of a conditional document write.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DocumentWriteOutcome {
    Saved {
        revision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        concurrent_save: Option<DocumentRecoveryNotice>,
    },
    RevisionChanged {
        current_revision: String,
        /// Only sent to peers that negotiated document_conflict_snapshot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[serde(with = "crate::document_text::optional")]
        latest: Option<String>,
    },
    RecoveryNeeded {
        notice: DocumentRecoveryNotice,
    },
}

impl DocumentWriteOutcome {
    /// Each hop negotiates independently. A missing snapshot never weakens the check.
    pub fn for_peer(mut self, writing: crate::negotiation::WritingCapabilities) -> Self {
        if let Self::RevisionChanged { latest, .. } = &mut self {
            if !writing.conflict_snapshot
                || latest.as_ref().is_some_and(|text| text.len() > writing.document_limit())
            {
                *latest = None;
            }
        }
        self
    }
}

#[cfg(test)]
#[test]
fn range_metadata_must_match_the_request_and_make_progress() {
    let revision = DocumentSnapshot::new("本文".into()).revision;
    let mut chunk = DocumentChunk {
        revision: revision.clone(), offset: 3, total_bytes: 6, text: "文".into(), has_more: false,
    };
    assert!(chunk.matches_request(3, 3, Some(&revision)));
    assert!(!chunk.matches_request(3, 3, None));
    assert!(!chunk.matches_request(3, 3, Some("other")));
    assert!(!chunk.matches_request(3, 2, Some(&revision)));
    assert!(!chunk.matches_request(0, 3, None));
    chunk.has_more = true;
    assert!(!chunk.matches_request(3, 3, Some(&revision)));
    chunk.total_bytes = MAX_DOCUMENT_VIEW_BYTES + 1;
    assert!(!chunk.matches_request(3, 3, Some(&revision)));
    chunk.total_bytes = 6;
    chunk.text.clear();
    assert!(!chunk.matches_request(3, 3, Some(&revision)));
}
