//! See docs/research-desk.md. The enclosing thread scopes every ID and cursor.
use crate::{source_reference::SourceReference, Event};
use serde::{Deserialize, Serialize};

/// Bound the entire save frame, including whitespace around nested references.
pub const MAX_SAVE_BYTES: usize = crate::source_reference::MAX_SOURCE_REFERENCE_JSON_BYTES;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResearchAction {
    /// Read recent break turns and worker reports in this chat only.
    BreakHistory,
    /// Conversation only. Never fall back to a general-purpose post.
    TakeBreak { post: BreakPost },
    /// Resolve the existing worker route without posting or granting access.
    PlanDestination { role: crate::WorkRole },
    /// Always one read-only worker with no attachments or publication.
    DispatchStep { dispatch: PlanDispatch },
    CancelStep { request_id: String },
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

/// Read-only, endpoint-wide materialized activity. A watermark bounds each sweep.
pub const OVERVIEW_PAGE: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverviewPage {
    pub generation: String,
    pub through: u64,
    pub rows: Vec<OverviewRow>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverviewRow {
    pub sequence: u64,
    pub thread_id: String,
    pub title: String,
    pub question_id: String,
    pub text: String,
    pub sources: Vec<String>,
    pub archived: bool,
    pub unseen: bool,
    pub activity: Activity,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Activity {
    pub latest: u64,
    pub running: usize,
    pub waiting: usize,
    pub accepted: usize,
    pub status: String,
    pub progress: String,
    pub outcome: String,
    /// Only a count. Evidence references stay with the originating worker report.
    pub evidence: usize,
    pub results: usize,
    pub last_result: Option<(u64, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanDestination {
    pub workspace: String,
    pub host: String,
    pub project: String,
    pub role: crate::WorkRole,
    pub selection: crate::ConversationModelSelection,
    pub permission: crate::PermissionMode,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanDispatch {
    pub request_id: String,
    pub destination: PlanDestination,
    pub instruction: String,
}

pub const BREAK_PREFIX: &str = "break:";
const DIVIDER: &str = "\n\n──\n";

/// Stored as readable chat text. Only an explicit break action assigns this
/// request namespace. The context is always the user's frozen, editable copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BreakPost {
    pub id: String,
    pub message: String,
    pub context: String,
}

impl BreakPost {
    pub fn valid(&self) -> bool {
        self.id.len() == 32 && self.id.bytes().all(|b| b.is_ascii_hexdigit())
            && Self::valid_content(&self.message, &self.context)
    }

    pub fn valid_content(message: &str, context: &str) -> bool {
        !message.trim().is_empty() && message.len() <= 8192 && context.len() <= 2048
            && !message.contains(DIVIDER) && !message.contains('\0') && !context.contains('\0')
    }

    pub fn request(&self) -> String {
        format!("{BREAK_PREFIX}{}", self.id)
    }

    pub fn text(&self) -> String {
        if self.context.is_empty() { self.message.clone() }
        else { format!("{}{DIVIDER}{}", self.message, self.context) }
    }

    pub fn split(text: &str) -> (&str, &str) {
        text.split_once(DIVIDER).unwrap_or((text, ""))
    }
}

impl ResearchAction {
    pub fn needs_break_chat(&self) -> bool {
        matches!(self, Self::BreakHistory | Self::TakeBreak { .. })
    }

    pub fn needs_plan_dispatch(&self) -> bool {
        matches!(self, Self::PlanDestination { .. } | Self::DispatchStep { .. } | Self::CancelStep { .. })
    }
}
