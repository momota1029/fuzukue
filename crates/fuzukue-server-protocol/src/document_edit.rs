use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Leaves room for escaped text in the 1 MiB server and Toryo request frames.
pub const MAX_DOCUMENT_BYTES: usize = 64 * 1024;

/// The exact UTF-8 text and opaque content revision returned by Toryo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentSnapshot {
    pub revision: String,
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
    pub text: String,
}

/// One proposed change withheld from the merge. The range refers to the base.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentEditConflict {
    pub base_range: DocumentRange,
    pub proposed_text: String,
}

/// A preview against the latest read. Conflicting areas keep their latest text.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentEditPreview {
    pub current_revision: String,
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
    },
    RecoveryNeeded {
        notice: DocumentRecoveryNotice,
    },
}
