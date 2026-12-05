use serde::{Deserialize, Serialize};

/// Maximum raw bytes in one attachment transfer frame.
pub const ATTACHMENT_CHUNK_SIZE: usize = 384 * 1024;
pub const MAX_ATTACHMENT_SIZE: u64 = 50 * 1024 * 1024;
pub const MAX_MESSAGE_ATTACHMENTS: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub thread_id: String,
    pub name: String,
    pub media_type: String,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub uploaded_at: u64,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        matches!(
            self.media_type.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        )
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    Confirm,
    AcceptEdits,
    Plan,
    Auto,
    AllowAll,
}

impl PermissionMode {
    pub const LEVELS: [Self; 5] = [Self::Confirm, Self::AcceptEdits, Self::Plan, Self::Auto, Self::AllowAll];
}

/// One JSON object per line, over a local TCP connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    ListThreads,
    WatchOpenWork { thread_id: String },
    CreateThread {
        title: String,
    },
    GetThread {
        thread_id: String,
    },
    SetPermissionMode {
        thread_id: String,
        mode: PermissionMode,
    },
    GetResult {
        thread_id: String,
        result_id: String,
    },
    PostMessage {
        thread_id: String,
        client_request_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachment_ids: Vec<String>,
    },
    ListAttachments {
        thread_id: String,
    },
    // An upload uses one connection. Closing it discards an unfinished file.
    BeginAttachment {
        thread_id: String,
        name: String,
        media_type: String,
        size: u64,
    },
    AppendAttachment {
        data: String,
    },
    FinishAttachment,
    ReadAttachment {
        thread_id: String,
        attachment_id: String,
        offset: u64,
    },
    RemoveAttachment {
        thread_id: String,
        attachment_id: String,
    },
    /// Queue one turn for a thread. The key is scoped to that thread.
    ExternalEvent {
        thread_id: String,
        idempotency_key: String,
        text: String,
    },
    Subscribe {
        thread_id: String,
        after: u64,
    },
    Answer {
        thread_id: String,
        prompt_id: String,
        text: String,
    },
    Approve {
        thread_id: String,
        prompt_id: String,
        approved: bool,
    },
    Cancel {
        thread_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub active: bool,
    pub pending: Option<Pending>,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub id: String,
    pub kind: PromptKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PromptKind {
    Question,
    Approval,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub cursor: u64,
    #[serde(flatten)]
    pub body: EventBody,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventBody {
    UserMessage {
        client_request_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
    },
    ReplyDelta {
        text: String,
    },
    Progress {
        text: String,
    },
    Question {
        prompt_id: String,
        text: String,
    },
    Approval {
        prompt_id: String,
        text: String,
    },
    Answered {
        prompt_id: String,
        text: String,
    },
    ApprovalDecided {
        prompt_id: String,
        approved: bool,
    },
    PromptClosed {
        prompt_id: String,
    },
    JobLinked {
        toryo_host: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace: Option<String>,
        job_id: String,
    },
    ResultLinked {
        toryo_host: String,
        job_id: String,
        result_id: String,
    },
    PermissionModeChanged {
        mode: PermissionMode,
    },
    AutoApproved {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_id: Option<String>,
    },
    WorkerStatus {
        job_id: String,
        workspace: String,
        status: String,
    },
    WorkerPrompt {
        job_id: String,
        prompt_id: String,
        kind: PromptKind,
        text: String,
    },
    WorkerAnswered {
        prompt_id: String,
        text: String,
    },
    /// A durable notification that opens a new desk turn.
    WorkerEvent {
        job_id: String,
        status: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt_id: Option<String>,
    },
    TurnFinished {
        outcome: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Threads { threads: Vec<ThreadSummary> },
    OpenWork { thread_id: String, work: serde_json::Value },
    Attachments { attachments: Vec<Attachment> },
    AttachmentUploadReady,
    AttachmentChunkAccepted,
    AttachmentStored { attachment: Attachment },
    AttachmentChunk { data: String, end: bool },
    AttachmentRemoved,
    Thread { thread: Thread },
    Result { result: serde_json::Value },
    Accepted { thread_id: String, cursor: u64 },
    ExternalEventAccepted { thread_id: String },
    Event { thread_id: String, event: Event },
    Error { code: String, message: String },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadSummary {
    pub id: String,
    pub title: String,
    pub active: bool,
}
