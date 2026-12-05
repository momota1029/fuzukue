use serde::{Deserialize, Serialize};

/// One JSON object per line, over a local TCP connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    ListThreads,
    CreateThread {
        title: String,
    },
    GetThread {
        thread_id: String,
    },
    GetResult {
        thread_id: String,
        result_id: String,
    },
    PostMessage {
        thread_id: String,
        client_request_id: String,
        text: String,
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
    TurnFinished {
        outcome: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Threads { threads: Vec<ThreadSummary> },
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
