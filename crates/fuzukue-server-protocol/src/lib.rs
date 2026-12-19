use serde::{Deserialize, Serialize};

pub mod negotiation;
pub mod ui;
pub mod enrollment;
pub mod update;
pub mod updater;
pub mod signed_update;
pub mod server_home;
pub mod resident;
pub mod rate_limits;
mod document_edit;
pub mod document_text;
pub mod yumark_images;
pub use yumark_images::MAX_YUMARK_IMAGE_BYTES;
mod document_creation;
pub use document_creation::{DocumentCreation, DocumentGeneration, PublishedDocuments};
mod document_merge;
pub mod citations;
pub mod source_reference;
pub mod research_desk;
pub mod synctex_navigation;
pub use citations::{
    CitationDiagnostics, CitationLiterature, CitationLocation, CitationLocations, CitationMatch, CitationUsage,
    UndefinedCitation, UnusedCitation,
};
pub use synctex_navigation::{
    PageFraction, PdfRevision, PdfSourceLocation, SourceCard, SourcePdfLocation,
};
pub use document_edit::*;
pub use document_merge::preview_document_edit;
mod github;
pub use github::*;

/// Maximum raw bytes in one attachment transfer frame.
pub const ATTACHMENT_CHUNK_SIZE: usize = 384 * 1024;

/// Opt-in local diagnostics. Log durations, operation names and byte counts only.
pub fn trace_ms() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var("FUZUKUE_TRACE_MS").as_deref() == Ok("1"))
}

pub const MAX_ATTACHMENT_SIZE: u64 = 50 * 1024 * 1024;
pub const CLAUDE_IMAGE_LIMIT: u64 = 5 * 1024 * 1024;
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
    Confirm,
    #[default]
    AcceptEdits,
    Plan,
    Auto,
    AllowAll,
}

impl PermissionMode {
    pub const LEVELS: [Self; 5] = [Self::Confirm, Self::AcceptEdits, Self::Plan, Self::Auto, Self::AllowAll];
}

pub const DEFAULT_MAX_ACTIVE_JOBS_PER_THREAD: u32 = 4;
pub const ACTIVE_JOB_LIMIT_RANGE: std::ops::RangeInclusive<u32> = 1..=16;

pub const TORYO_SLOTS_PER_WORKSPACE_RANGE: std::ops::RangeInclusive<u32> = 1..=8;

pub const fn default_toryo_slots_per_workspace() -> u32 {
    3
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatDefaults {
    pub default_permission_mode: PermissionMode,
    pub max_active_jobs_per_thread: u32,
    #[serde(default = "default_toryo_slots_per_workspace")]
    pub toryo_slots_per_workspace: u32,
}

impl Default for ChatDefaults {
    fn default() -> Self {
        Self {
            default_permission_mode: PermissionMode::default(),
            max_active_jobs_per_thread: DEFAULT_MAX_ACTIVE_JOBS_PER_THREAD,
            toryo_slots_per_workspace: default_toryo_slots_per_workspace(),
        }
    }
}

/// Identifies a path on the Toryo host independently of a registered project.
pub const ENVIRONMENT_DOCUMENT_ROOT: &str = "environment";

/// Recognize an absolute Unix or Windows path independently of the client OS.
/// Toryo still validates the path with its own platform's filesystem rules.
pub fn is_environment_path(path: &str) -> bool {
    !path.contains('\0') && (path.starts_with('/') || path.starts_with("\\\\")
        || matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic()))
}

/// An environment or a legacy project workspace available for document selection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentRoot {
    pub toryo_id: String,
    pub root_id: String,
    pub name: String,
}

/// An entry in one Toryo workspace directory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub relative_path: String,
    pub is_directory: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<DocumentId>,
    /// Regular-file length in bytes, when supplied by the owning host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Last modification time in whole Unix seconds, when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
}

pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
pub const FILE_CHUNK_BYTES: usize = 384 * 1024;

/// A bounded portion of a file, tied to the revision of the complete content.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileChunk {
    pub revision: String,
    /// Build identity for a navigable PDF. Absent for plain files and older hosts.
    /// When present, every chunk must carry the same pair and match `revision`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf_revision: Option<PdfRevision>,
    pub media_type: String,
    pub size: u64,
    pub offset: u64,
    pub data: String,
}

/// A server-issued opaque document identity.
pub type DocumentId = String;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentSummary {
    pub id: DocumentId,
    pub display_name: String,
    pub locator: DocumentLocator,
}

/// A path on the selected Toryo. Legacy project locators are relative to their root.
/// Environment locators carry an absolute path on the owning host.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    Front,
    Light,
    Heavy,
    Consult,
    Bulk,
}

impl ModelRole {
    pub const ALL: [Self; 5] = [Self::Front, Self::Light, Self::Heavy, Self::Consult, Self::Bulk];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Light => "light",
            Self::Heavy => "heavy",
            Self::Consult => "consult",
            Self::Bulk => "bulk",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkRole {
    #[default]
    Light,
    Heavy,
    Bulk,
}

impl From<WorkRole> for ModelRole {
    fn from(role: WorkRole) -> Self {
        match role {
            WorkRole::Light => Self::Light,
            WorkRole::Heavy => Self::Heavy,
            WorkRole::Bulk => Self::Bulk,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunningWorkQuery {
    pub job_id: Option<String>,
    pub language: Option<String>,
}

impl RunningWorkQuery {
    /// Bind an owner proof to this request and this connection's one-use nonce.
    pub fn proof_message(&self, nonce: &[u8; 32]) -> Vec<u8> {
        let mut message = b"fuzukue:running-work-status:v1\0".to_vec();
        message.extend_from_slice(nonce);
        message.extend(serde_json::to_vec(self).expect("serializing a status query"));
        message
    }
}

/// The owner's persisted default for running-work summaries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunningWorkLanguage {
    #[default]
    #[serde(rename = "en")]
    English,
    #[serde(rename = "ja")]
    Japanese,
}

impl RunningWorkLanguage {
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Japanese => "ja",
        }
    }
}

pub fn is_japanese_running_work(language: &str) -> bool {
    language == "ja"
        || language.starts_with("ja-")
        || language == "日本語"
        || language.eq_ignore_ascii_case("japanese")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunningWorkReport {
    #[serde(default)]
    pub language: String,
    pub jobs: Vec<RunningWorkSummary>,
    pub unavailable: Vec<RunningWorkUnavailable>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningWorkSummary {
    pub job_id: String,
    pub host: String,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkActivity {
    Tests,
    Command,
    Edit { file: Option<String> },
    Search,
    Tool { name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningWorkUnavailable {
    pub host: String,
    pub job_id: Option<String>,
    pub reason: String,
}

/// A draft owned by the running turn. Only the combined delivery enters history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatFollowup {
    pub id: String,
    pub revision: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum FollowupChange {
    Queue {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachment_ids: Vec<String>,
    },
    Edit { revision: u64, text: String },
    Cancel { revision: u64 },
}

/// One JSON object per line, over a local TCP connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Read-only. Requires both research_desk_v1 and research_overview_v1.
    ResearchOverview { after: u64, through: Option<u64> },
    /// Only after negotiating research_desk_v1 on this connection.
    ResearchDesk { thread_id: String, action: research_desk::ResearchAction },
    GetRateLimits,
    /// Reopen the desk transport without submitting or regenerating a message.
    ReconnectBackend { thread_id: String, backend: ConversationBackend },
    /// Explicitly compact the existing desk session. The revision from OpenWork
    /// is single-use, including across clients, disconnects and server restarts.
    CompactContext { thread_id: String, revision: String },
    GitHubStatus,
    CreateGitHubReport { account_id: u64, repo: String, title: String, body: String },
    ListGitHubIssues { thread_id: String },
    LinkGitHubIssue { thread_id: String, reference: String },
    UnlinkGitHubIssue { thread_id: String, link: GitHubIssueLink },
    GetGitHubIssue { thread_id: String, link: GitHubIssueLink },
    ReplyToGitHubIssue { thread_id: String, link: GitHubIssueLink, account_id: u64, body: String },
    SetGitHubIntake { thread_id: String, repo: String, account_id: Option<u64> },
    ForwardGitHubIssue { thread_id: String, issue_id: u64 },
    ListGitHubInbox { thread_id: String },
    ForwardGitHubComment { thread_id: String, comment_id: u64 },
    RetryIntegration { thread_id: String, job_id: String, stopped_at: u64 },
    RunningWorkChallenge,
    RunningWorkStatus { query: RunningWorkQuery, proof: Vec<u8> },
    GetChatDefaults,
    SetChatDefaults {
        default_permission_mode: Option<PermissionMode>,
        max_active_jobs_per_thread: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        toryo_slots_per_workspace: Option<u32>,
    },
    GetRoleModelSettings { thread_id: Option<String>, #[serde(default)] discover: bool },
    /// First RoleModelSettings. A null catalog is followed by one
    /// RoleModelCatalog per provider, in completion order, even on failure.
    StreamRoleModelSettings { thread_id: Option<String> },
    SetRoleModel { thread_id: Option<String>, role: ModelRole, selection: Option<ConversationModelSelection> },
    /// Read the thread's model settings and optionally discover models through the CLIs.
    GetConversationModelSettings {
        thread_id: String,
        #[serde(default)]
        discover: bool,
    },
    SetConversationModelSettings {
        thread_id: String,
        selection: Option<ConversationModelSelection>,
    },
    /// Read configured desk-model choices for clients using the original picker.
    GetConversationModelChoices { thread_id: String },
    GetConversationModel { thread_id: String },
    SetConversationModel { thread_id: String, model: Option<String> },
    AddDevelopmentEnvironment { environment: DevelopmentEnvironment },
    ListReferenceFolders,
    AddReferenceFolder { folder: ReferenceFolder },
    ListGitHistory { #[serde(default)] skip: usize, #[serde(default)] head: Option<String> },
    Hello { #[serde(flatten)] offer: negotiation::Hello },
    UpdateStatus,
    ListThreads,
    /// The durable open tab set, in display order.
    ListEditorTabs,
    /// Documents opened in this server profile, including closed tabs. Newest first.
    ListRecentDocuments,
    RecordDocumentPreview { document_id: DocumentId },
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
    /// Apply a durable creation event to a live conversation view.
    OpenCreatedDocument {
        source: EditorTab,
        thread_id: String,
        cursor: u64,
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
    /// Read the recent conversation or the page strictly before a prior boundary.
    /// Requires thread_history_pages and returns typed document events.
    GetThreadPage {
        thread_id: String,
        #[serde(default)]
        before: Option<u64>,
        #[serde(default)]
        pending_request: Option<String>,
    },
    /// Like SubscribeEditorTab, including typed document creation events.
    SubscribeEditorTabWithDocumentEvents {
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
    /// Get full history including typed document creation events.
    GetThreadWithDocumentEvents {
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
    GetChatModels,
    GetResult {
        thread_id: String,
        result_id: String,
    },
    /// Repeat the latest completed desk request if its observed event cursor is still current.
    RegenerateReply { thread_id: String, expected_cursor: u64 },
    /// Subscribe to live completion and approval alerts across conversations.
    WatchConversationAlerts,
    WatchClientUpdates { client: update::ClientIdentity },
    FetchClientUpdate { platform: signed_update::Platform, sequence: u64 },
    ApplyManagedUpdate { sequence: u64 },
    ManagedUpdateStatus,
    /// Only after chat_followups negotiation. Reject changes after this turn ends.
    ChangeFollowup {
        thread_id: String,
        turn_cursor: u64,
        id: String,
        change: FollowupChange,
    },
    PostMessage {
        thread_id: String,
        client_request_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachment_ids: Vec<String>,
    },
    /// A dedicated connection. Only a newly admitted post can receive a
    /// single live PaperRequested frame after Accepted, or ordered UI requests
    /// with desk_ui_v1. Neither is replayed.
    PostFromEditorTab {
        source: EditorTab,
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
    ListDocuments,
    /// Accepted identifies the actual thread and turn cursor.
    /// Keep the draft until accepted and resend the same request after a lost acknowledgement.
    PostDocumentInstruction {
        document_id: DocumentId,
        client_request_id: String,
        route: DocumentRoute,
        text: String,
    },
    /// Propose an edit using the frozen context. Older servers reject this operation.
    PostDocumentEdit {
        document_id: DocumentId,
        client_request_id: String,
        route: DocumentRoute,
        text: String,
        edit: DocumentEditContext,
    },
    ListDocumentRoots,
    ListEnvironments,
    ListEnvironmentFiles { toryo_id: String, path: String },
    /// None selects the configured project. A reference selects a server-stored folder by ID.
    CreateFile { toryo_id: String, reference: Option<String>, dir: String, name: String },
    ResolveEnvironmentPath { toryo_id: String, path: String },
    ListFiles { toryo_id: String, relative_path: String },
    ListLegacyTabDocuments { toryo_id: String },
    /// Move an old client-local selection into a verified Toryo workspace.
    MigrateDocument {
        document_id: DocumentId,
        previous_locator: DocumentLocator,
        locator: DocumentLocator,
    },
    /// Move the file within its current Toryo workspace at a revision from ReadDocument.
    /// Retry a pending request with the same operation ID and arguments.
    RenameDocument {
        document_id: DocumentId,
        operation_id: String,
        destination: String,
        expected_revision: String,
    },
    /// One-based, inclusive. Up to 16 pages of an approved PDF revision.
    /// A short response means the last requested page was past EOF.
    ReadPdfBatch { document_id: DocumentId, revision: String, first: u32, last: u32 },
    /// Read one PNG or JPEG in the registered manuscript's directory.
    ReadYumarkImage { document_id: DocumentId, locator: DocumentLocator, name: String },
    /// Follow this header with exactly `size` bytes in ordered YumarkImageData frames.
    ImportYumarkImage { document_id: DocumentId, locator: DocumentLocator, name: String, size: usize },
    YumarkImageData { offset: usize, data: String },
    ReadFileChunk { document_id: DocumentId, offset: u64 },
    /// One immutable snapshot on a dedicated connection. FileChunk responses
    /// start at offset zero and end when size bytes have been received.
    ReadFileStream { document_id: DocumentId },
    WatchFile { document_id: DocumentId, revision: String },
    /// UTF-8 byte offsets. A continuation must name the first chunk's revision.
    ReadDocumentRange {
        document_id: DocumentId,
        offset: usize,
        length: usize,
        revision: Option<String>,
    },
    ReadDocument {
        document_id: DocumentId,
    },
    /// Reverse SyncTeX lookup on the displayed build.
    LocatePdf {
        /// Server-issued ID of the PDF document.
        document: DocumentId,
        /// Registered root TeX document for a custom output folder.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        manuscript: Option<DocumentId>,
        /// Identity received with the displayed PDF, including its SyncTeX data.
        pdf_revision: PdfRevision,
        /// Zero-based PDF page.
        page: usize,
        /// Horizontal fraction of page width from the left, in [0, 1].
        x: PageFraction,
        /// Vertical fraction of page height from the top, in [0, 1].
        y: PageFraction,
    },
    /// Forward SyncTeX lookup in the displayed build.
    LocateSourceInPdf {
        /// Server-issued ID of the target PDF document.
        document: DocumentId,
        /// Same association as in LocatePdf, including for an input chapter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        manuscript: Option<DocumentId>,
        /// Same build identity as in LocatePdf.
        pdf_revision: PdfRevision,
        /// Source path relative to the host-resolved manuscript root.
        file: String,
        /// One-based source line.
        line: u64,
        /// One-based UTF-8 byte column, omitted for a line-only lookup.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        column: Option<u64>,
    },
    /// Search the bibliography reachable from a manuscript.
    SearchCitations {
        /// Server-issued ID of the manuscript root document.
        document: DocumentId,
        /// Free text matched against keys and metadata. Empty matches all.
        query: String,
        /// Maximum number of matches to return, zero for none.
        limit: u32,
    },
    /// Check the saved manuscript and its included sources against its bibliography.
    CheckCitations {
        /// Server-issued ID of the manuscript root document.
        document: DocumentId,
    },
    /// Find occurrences in the saved root and its literal inputs.
    ListCitationLocations {
        document: DocumentId,
        key: String,
        /// Restrict to this declared definition when selecting from search.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bib_file: Option<String>,
        #[serde(default)]
        offset: usize,
    },
    /// Read existing kyogo groups and literature evidence for one cited entry.
    ListCitationLiterature {
        document: DocumentId,
        key: String,
        bib_file: String,
        #[serde(default)]
        offset: usize,
    },
    GetDocumentEditProposal {
        document_id: DocumentId,
        client_request_id: String,
    },
    PreviewDocumentEdit {
        document_id: DocumentId,
        base: DocumentSnapshot,
        proposal: DocumentEditProposal,
    },
    /// Save the confirmed text at the expected revision on a supported Toryo host.
    WriteDocument {
        document_id: DocumentId,
        operation_id: String,
        expected_revision: String,
        #[serde(with = "document_text")]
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

/// A chronological suffix or older segment of the event log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadPage {
    pub thread: Thread,
    /// Pass this cursor as the exclusive upper bound of the next request.
    pub older: Option<u64>,
    /// Worker prompts preceding the segment that are still open or resolved within it.
    pub worker_context: Vec<Event>,
    /// Previously missed automatic document openings from before the initial segment.
    pub unopened_documents: Vec<u64>,
    pub confirmed_post: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub id: String,
    pub kind: PromptKind,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConversationBackend {
    Codex,
    Claude,
}

impl ConversationBackend {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FastMode {
    #[default]
    Off,
    On,
    Auto,
}

impl FastMode {
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationModelSelection {
    /// Keep a concrete fallback model for peers without automatic selection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub automatic: bool,
    #[serde(default, skip_serializing_if = "FastMode::is_off")]
    pub fast: FastMode,
    // A model saved by an older client uses the configured desk backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<ConversationBackend>,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl ConversationModelSelection {
    pub fn candidates<'a>(
        &'a self, catalog: &'a [ConversationModelOption],
    ) -> impl Iterator<Item = &'a ConversationModelOption> {
        catalog.iter().filter(move |option| {
            self.backend == Some(option.backend)
                && (self.automatic || self.model == option.model)
                && self.effort.as_ref().is_none_or(|effort| option.efforts.contains(effort))
        })
    }

    pub fn supports_fast(&self, catalog: &[ConversationModelOption]) -> bool {
        self.backend == Some(ConversationBackend::Codex)
            && self.candidates(catalog).any(|model| model.supports_fast)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConversationModelOption {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub supports_fast: bool,
    pub backend: ConversationBackend,
    pub model: String,
    pub label: String,
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerModel {
    pub workspace: String,
    pub model: String,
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

/// Structured worker reports carried by the backwards-compatible progress event.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerReport {
    /// The associated desk turn failed. Older clients can display the progress text.
    BackendDisconnected { backend: ConversationBackend },
    Milestone {
        job_id: String,
        event_id: String,
        message: String,
        step: Option<u64>,
        total: Option<u64>,
    },
    Outcome {
        job_id: String,
        outcome: String,
        summary: String,
        #[serde(default)]
        evidence: Vec<WorkerEvidence>,
        reason: Option<String>,
    },
    Integration {
        job_id: String,
        event: IntegrationEvent,
    },
    Push {
        outcome: serde_json::Value,
    },
    Activity {
        job_id: String,
        tool: Option<String>,
        tool_id: Option<String>,
        completed: Option<bool>,
        total_steps: Option<u64>,
        completed_steps: Option<u64>,
    },
    AllowedCommand {
        job_id: String,
        command: String,
    },
    FileEdits {
        job_id: String,
        paths: Vec<String>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct IntegrationEvent {
    #[serde(rename = "type")]
    pub kind: String,
    pub event_id: String,
    pub cursor: u64,
    pub integration_id: String,
    pub job_id: String,
    pub attempt: u64,
    pub outcome: Option<String>,
    pub summary: String,
    pub base: Option<String>,
    pub candidate: Option<String>,
    pub result: Option<String>,
    pub test_log: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReferenceFolder {
    pub toryo_id: String,
    pub path: String,
}

impl ReferenceFolder {
    /// Select a registered root without accepting an absolute destination from a client.
    pub fn id(&self) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(self.path.as_bytes()))
    }
}

pub fn valid_creation_path(dir: &str, name: &str) -> bool {
    let component = |part: &str| !matches!(part, "" | "." | "..")
        && !part.contains(['/', '\\', '\0']) && part.as_bytes().get(1) != Some(&b':');
    component(name) && (dir.is_empty() || dir.split('/').all(component))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevelopmentEnvironment {
    pub name: String,
    pub project: String,
    pub model: String,
    pub owner_key_file: String,
    pub connection: EnvironmentConnection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EnvironmentConnection {
    ThisPc { endpoint: String },
    Wsl { distro: String, user: String, socket: String },
    Address { address: String, socket: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryCommit {
    pub hash: String,
    pub subject: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerEvidence {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventBody {
    UserMessage {
        client_request_id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
        /// The first user message for this request, when this turn replaces its reply.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        regenerates: Option<u64>,
    },
    ReplyDelta {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        document_edit: Option<DocumentEditReference>,
    },
    /// Live desk text. The final ReplyDelta replaces this preview.
    ReplyPreview {
        text: String,
        replace: bool,
    },
    Progress {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worker_report: Option<WorkerReport>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    WorkerPrompt {
        job_id: String,
        prompt_id: String,
        kind: PromptKind,
        text: String,
        /// When present, only these one-shot approve/decline choices are available.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval_choices: Option<Vec<bool>>,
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
    DocumentCreated {
        #[serde(flatten)]
        creation: DocumentCreation,
    },
    TurnFinished {
        outcome: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    PlanDestination { thread_id: String, destination: research_desk::PlanDestination },
    ResearchOverview { page: research_desk::OverviewPage },
    ResearchQuestions {
        thread_id: String,
        questions: Vec<research_desk::ResearchQuestion>,
        has_more: bool,
    },
    ResearchQuestion {
        thread_id: String,
        question: research_desk::ResearchQuestion,
        events: Vec<research_desk::ResearchEvent>,
        has_more: bool,
    },
    ResearchQuestionSaved { thread_id: String, question_id: String, revision: u64 },
    RateLimits { providers: Vec<rate_limits::RateLimits> },
    GitHubStatus { account: Option<GitHubAccount>, report_repo: String },
    GitHubReportCreated { issue: GitHubIssueLink },
    GitHubReplyPosted { comment: GitHubComment },
    GitHubIssues {
        links: Vec<GitHubIssueLink>,
        #[serde(default)]
        repositories: Vec<String>,
        #[serde(default)]
        enabled: Vec<String>,
    },
    GitHubIssue { issue: GitHubIssue, comments: Vec<GitHubComment>, account: GitHubAccount },
    GitHubInbox { items: Vec<GitHubInboxItem> },
    RunningWorkChallenge { nonce: [u8; 32] },
    RunningWorkStatus { report: RunningWorkReport },
    ConversationAlertsReady,
    ClientUpdatesReady { update: Option<update::ClientUpdate> },
    UpdateAvailable { update: update::ClientUpdate },
    ManagedUpdate { state: update::operator::State },
    ClientUpdateMetadata { metadata: update::ClientUpdateMetadata },
    ClientUpdateChunk { data: String },
    ClientUpdateComplete,
    ConversationAlert,
    ChatDefaults { settings: ChatDefaults },
    RoleModelSettings {
        defaults: std::collections::BTreeMap<ModelRole, ConversationModelSelection>,
        overrides: std::collections::BTreeMap<ModelRole, ConversationModelSelection>,
        catalog: Option<Vec<ConversationModelOption>>,
    },
    RoleModelCatalog {
        backend: ConversationBackend,
        models: Vec<ConversationModelOption>,
    },
    ConversationModelSettings {
        selection: Option<ConversationModelSelection>,
        default: ConversationModelSelection,
        next: ConversationModelSelection,
        last_used: Option<ConversationModelSelection>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        catalog: Option<Vec<ConversationModelOption>>,
    },
    ConversationModelChoices {
        models: Vec<String>,
        model: Option<String>,
        default: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        current: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        claude_image_limit: Option<u64>,
    },
    ConversationModel { model: Option<String>, default: String },
    DevelopmentEnvironmentAdded,
    ReferenceFolders { folders: Vec<ReferenceFolder> },
    GitHistory { commits: Vec<HistoryCommit>, #[serde(default)] github_url: Option<String> },
    HelloAck { #[serde(flatten)] ack: negotiation::HelloAck },
    UpdateStatus { status: Option<update::Status> },
    CursorExpired { code: String, thread: Thread, cursor: u64 },
    ChatModels { front: String, workers: Vec<WorkerModel> },
    Threads { threads: Vec<ThreadSummary> },
    EditorTabs {
        tabs: Vec<EditorTab>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pinned: Vec<EditorTab>,
    },
    EditorTabDraftSession,
    DocumentPreviewRecorded,
    UiRequested { client_request_id: String, sequence: u32, command: ui::Command },
    PaperRequested { client_request_id: String, document_id: DocumentId },
    EditorTabDraftSessionClosed,
    EditorTabDraftsSynced { reopened: bool },
    CheckEditorTabDrafts { tabs: Vec<EditorTab> },
    EditorTabDraftCheckFinished { changed: bool },
    EditorTabUseRecorded,
    SidebarItems { documents: Vec<DocumentSummary>, memos: Vec<Memo> },
    Memo { memo: Memo },
    /// The original transition result on retry. A null tab means restore found no closed tab.
    EditorTabChanged { tab: Option<EditorTab> },
    /// Replay returns only a currently open tab and suppresses repeated focus.
    CreatedDocumentTab { tab: Option<EditorTab>, focus: bool },
    OpenWork { thread_id: String, work: serde_json::Value },
    Attachments { attachments: Vec<Attachment> },
    AttachmentUploadReady,
    AttachmentChunkAccepted,
    AttachmentStored { attachment: Attachment },
    AttachmentChunk { data: String, end: bool },
    AttachmentRemoved,
    Thread { thread: Thread },
    ThreadPage { #[serde(flatten)] page: ThreadPage },
    ThreadRenamed { thread_id: String, title: String },
    ThreadTitles { titles: std::collections::BTreeMap<String, String> },
    Document { document: Document },
    Documents { documents: Vec<DocumentSummary> },
    DocumentRenamed {
        document_id: DocumentId,
        operation_id: String,
        locator: DocumentLocator,
        display_name: String,
    },
    DocumentRoots { roots: Vec<DocumentRoot> },
    FileCreated { document: Option<Document> },
    YumarkImageImported { name: String },
    LegacyTabDocuments { documents: Vec<Document> },
    FileEntries { toryo_id: String, relative_path: String, entries: Vec<FileEntry> },
    EnvironmentPath { local_path: Option<String> },
    PdfBatch { document_id: DocumentId, revision: String, first: u32, pages: Vec<String> },
    FileChunk { document_id: DocumentId, chunk: FileChunk },
    FileChanged { document_id: DocumentId, revision: Option<String> },
    DocumentRangeRead { document_id: DocumentId, chunk: DocumentChunk },
    DocumentRead {
        document_id: DocumentId,
        snapshot: DocumentSnapshot,
    },
    /// Result of LocatePdf.
    PdfSourceLocation(PdfSourceLocation),
    /// Result of LocateSourceInPdf.
    SourcePdfLocation(SourcePdfLocation),
    /// Result of SearchCitations.
    CitationMatches {
        /// At most the requested limit, most relevant first.
        matches: Vec<CitationMatch>,
    },
    /// Result of CheckCitations.
    CitationDiagnostics(CitationDiagnostics),
    CitationLocations(CitationLocations),
    CitationLiterature(CitationLiterature),
    DocumentEditPreview {
        document_id: DocumentId,
        preview: DocumentEditPreview,
    },
    DocumentWrite {
        document_id: DocumentId,
        operation_id: String,
        outcome: DocumentWriteOutcome,
    },
    DocumentEditProposal {
        document_id: DocumentId,
        edit: DocumentEditContext,
        proposal: DocumentEditProposal,
    },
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

#[cfg(test)]
mod worker_report_compatibility_tests {
    use super::*;

    #[derive(Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum OldEvent {
        Progress { text: String },
    }

    #[test]
    fn progress_reports_are_readable_by_old_clients_and_old_frames_by_new_clients() {
        let event = EventBody::Progress {
            text: "Working (2/3)".into(),
            worker_report: Some(WorkerReport::Milestone {
                job_id: "job-1".into(), event_id: "m1".into(), message: "Working".into(),
                step: Some(2), total: Some(3),
            }),
        };
        let json = serde_json::to_string(&event).unwrap();
        let OldEvent::Progress { text } = serde_json::from_str(&json).unwrap();
        assert_eq!(text, "Working (2/3)");
        let outcome = EventBody::Progress {
            text: "Worker outcome: unreported".into(),
            worker_report: Some(WorkerReport::Outcome {
                job_id: "job-1".into(),
                outcome: "unreported".into(),
                summary: String::new(),
                evidence: Vec::new(),
                reason: None,
            }),
        };
        let json = serde_json::to_string(&outcome).unwrap();
        let OldEvent::Progress { text } = serde_json::from_str(&json).unwrap();
        assert_eq!(text, "Worker outcome: unreported");
        let old = r#"{"type":"progress","text":"Working"}"#;
        assert!(matches!(serde_json::from_str::<EventBody>(old).unwrap(),
            EventBody::Progress { worker_report: None, .. }));
        let future = r#"{"type":"progress","text":"Working","worker_report":{"kind":"future_report","data":true}}"#;
        assert!(matches!(serde_json::from_str::<EventBody>(future).unwrap(),
            EventBody::Progress { worker_report: Some(WorkerReport::Unknown), .. }));
    }
}
