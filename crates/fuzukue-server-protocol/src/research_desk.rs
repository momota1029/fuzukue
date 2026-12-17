//! See docs/research-desk.md. The enclosing thread scopes every ID and cursor.
use crate::{source_reference::SourceReference, Event};
use serde::{Deserialize, Serialize};

/// Bound the entire save frame, including whitespace around nested references.
pub const MAX_SAVE_BYTES: usize = crate::source_reference::MAX_SOURCE_REFERENCE_JSON_BYTES;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResearchAction {
    List {
        after: Option<String>,
    },
    Get {
        question_id: String,
        #[serde(default)]
        after: u64,
    },
    /// Full replacement. Use revision zero only for creation.
    Save {
        question_id: String,
        expected_revision: u64,
        content: QuestionContent,
    },
    /// Explicit chat send. Neither sources nor open points are implicit inputs.
    Post {
        question_id: String,
        expected_revision: u64,
        client_request_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachment_ids: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionContent {
    pub text: String,
    #[serde(default)]
    pub open_points: Vec<String>,
    #[serde(default)]
    pub sources: Vec<SourceReference>,
    /// Zero or an actual event cursor of this question, chosen by the user.
    #[serde(default)]
    pub reviewed_through: u64,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResearchQuestion {
    pub question_id: String,
    pub revision: u64,
    pub content: QuestionContent,
    /// Zero before the first accepted handoff.
    pub latest_cursor: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResearchEvent {
    /// The Accepted cursor and question revision of the original post.
    pub handoff_cursor: u64,
    pub revision: u64,
    /// The producing desk turn, or the originating turn for worker events.
    pub turn_cursor: u64,
    /// Local worker ID. ResultLinked.job_id inside the event is the remote ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    pub event: Event,
}
