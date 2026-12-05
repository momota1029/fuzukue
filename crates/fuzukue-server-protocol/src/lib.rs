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

/// A server-issued opaque document identity.
pub type DocumentId = String;

/// A canonical relative path supplied by the Toryo that owns the authorized root.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentLocator {
    pub toryo_id: String,
    pub root_id: String,
    pub relative_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Document {
    pub id: DocumentId,
    pub locator: DocumentLocator,
    pub display_name: String,
    pub parent: Option<DocumentParent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentParent {
    pub thread_id: String,
    pub title: String,
    pub archived: bool,
}

/// The parent the client displayed when the user confirmed or sent the request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DocumentParentExpectation {
    Unassigned,
    Thread { thread_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DocumentRoute {
    Parent { expected_parent: DocumentParentExpectation },
    /// An instruction from an existing conversation leaves the document's parent alone.
    Thread { thread_id: String },
}

/// Stable identity of a tab across close, restore, and restart.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EditorTabTarget {
    Conversation { thread_id: String },
    Document { document_id: DocumentId },
    Memo { memo_id: String },
}

/// A server-owned note, independent of file roots and conversations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Memo {
    pub id: String,
    pub text: String,
    pub revision: i64,
}

/// A registered file available to reopen by its durable document identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentSummary {
    pub id: DocumentId,
    pub display_name: String,
    pub locator: DocumentLocator,
}

/// One opening of a stable tab. Old view subscriptions expire when it closes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditorTab {
    pub target: EditorTabTarget,
    pub generation: i64,
}

/// Local protection for a tab opening in one editor window. Draft contents stay local.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditorTabProtection {
    pub tab: EditorTab,
    pub draft: bool,
    pub pending_save: bool,
}

/// One JSON object per line, over a local TCP connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    ListThreads,
    /// The durable open tab set, in display order.
    ListEditorTabs,
    /// Dedicated connection for one draft-capable editor window.
    WatchEditorTabDrafts {
        #[serde(default)]
        window_id: Option<String>,
    },
    /// Replace the window's protection snapshot. Revisions increase across reconnects.
    SyncEditorTabDrafts {
        window_id: String,
        revision: i64,
        protected: Vec<EditorTabProtection>,
    },
    /// Retire a window after it has discarded its local editor state.
    CloseEditorTabDraftSession { window_id: String },
    /// Reply on that connection for the outstanding check. Omitted tabs are held.
    EditorTabDraftCheck { clean: Vec<EditorTab> },
    RecordEditorTabUse { tab: EditorTab },
    SetEditorTabPinned {
        tab: EditorTab,
        pinned: bool,
        client_request_id: String,
    },
    ListSidebarItems,
    CreateMemo {
        client_request_id: String,
    },
    GetMemo {
        memo_id: String,
    },
    SaveMemo {
        tab: EditorTab,
        expected_revision: i64,
        text: String,
    },
    OpenEditorTab {
        target: EditorTabTarget,
        client_request_id: String,
    },
    /// A document client sends this after a successful save or resolved discard.
    CloseEditorTab {
        tab: EditorTab,
        client_request_id: String,
    },
    /// Pop the newest closed tab for Ctrl+Shift+T.
    RestoreEditorTab {
        client_request_id: String,
    },
    /// Streams for a single tab opening. A document may stream its current parent.
    SubscribeEditorTab {
        tab: EditorTab,
        thread_id: String,
        after: u64,
    },
    /// Watch one tab opening's thread work until the view ends.
    WatchEditorTabOpenWork {
        tab: EditorTab,
        thread_id: String,
    },
    WatchOpenWork { thread_id: String },
    CreateThread {
        title: String,
    },
    GetThread {
        thread_id: String,
    },
    RenameThread {
        thread_id: String,
        title: String,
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
    /// Register a Toryo file. Only a newly registered file can inherit an origin.
    RegisterDocument {
        locator: DocumentLocator,
        display_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_thread_id: Option<String>,
    },
    GetDocument {
        document_id: DocumentId,
    },
    /// Accepted identifies the actual thread and turn cursor.
    /// Keep the draft until accepted and resend the same request after a lost acknowledgement.
    PostDocumentInstruction {
        document_id: DocumentId,
        client_request_id: String,
        route: DocumentRoute,
        text: String,
    },
    ReconnectDocument {
        document_id: DocumentId,
        client_request_id: String,
        expected_parent: DocumentParentExpectation,
        thread_id: String,
    },
    NewDocumentConversation {
        document_id: DocumentId,
        client_request_id: String,
        expected_parent: DocumentParentExpectation,
    },
    SetThreadArchived {
        thread_id: String,
        archived: bool,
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
    EditorTabs {
        tabs: Vec<EditorTab>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pinned: Vec<EditorTab>,
    },
    EditorTabDraftSession,
    EditorTabDraftSessionClosed,
    EditorTabDraftsSynced { reopened: bool },
    CheckEditorTabDrafts { tabs: Vec<EditorTab> },
    EditorTabDraftCheckFinished { changed: bool },
    EditorTabUseRecorded,
    SidebarItems { documents: Vec<DocumentSummary>, memos: Vec<Memo> },
    Memo { memo: Memo },
    /// The original transition result on retry. A null tab means restore found no closed tab.
    EditorTabChanged { tab: Option<EditorTab> },
    OpenWork { thread_id: String, work: serde_json::Value },
    Attachments { attachments: Vec<Attachment> },
    AttachmentUploadReady,
    AttachmentChunkAccepted,
    AttachmentStored { attachment: Attachment },
    AttachmentChunk { data: String, end: bool },
    AttachmentRemoved,
    Thread { thread: Thread },
    ThreadRenamed { thread_id: String, title: String },
    Document { document: Document },
    /// A retry returns the original result. GetDocument reads the current association.
    DocumentParentChanged { document_id: DocumentId, thread_id: String },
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
