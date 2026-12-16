use crate::WorkerReports;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use std::path::PathBuf;
use thiserror::Error;

macro_rules! ids {
    ($($name:ident),+ $(,)?) => {$(
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
        pub struct $name(pub String);

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.into())
            }
        }
    )+};
}

ids!(
    ActorId,
    RequestId,
    WorkspaceId,
    RepoId,
    JobId,
    SlotId,
    SnapshotId,
    ArtifactId,
    CommitId,
    PageToken,
);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Time(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum WorkspaceState {
    Closed,
    Opening,
    Open,
    Closing,
    RecoveryRequired,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub repo: RepoId,
    #[serde(with = "crate::paths")]
    pub root: PathBuf,
    pub settings: RunSettings,
    pub state: WorkspaceState,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RunSettings {
    pub slots: NonZeroU32,
    #[serde(with = "crate::paths::many")]
    pub allowed_ignored_inputs: Vec<PathBuf>,
    /// Additional sensitive file or directory paths to exclude from input.
    #[serde(default, with = "crate::paths::many")]
    pub excluded_inputs: Vec<PathBuf>,
    /// Request network access for this workspace on a supporting runner.
    #[serde(
        default,
        alias = "network_access",
        deserialize_with = "deserialize_allow_network"
    )]
    pub allow_network: bool,
    /// Request IP loopback access. On Linux this uses the job’s private network namespace.
    #[serde(default)]
    pub allow_local_connections: bool,
}

impl Default for RunSettings {
    fn default() -> Self {
        Self {
            slots: NonZeroU32::MIN,
            allowed_ignored_inputs: Vec::new(),
            excluded_inputs: Vec::new(),
            allow_network: false,
            allow_local_connections: false,
        }
    }
}

/// Network opt-in used by the closed-workspace setter.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum NetworkAccess {
    /// Turn off the workspace's general network opt-in.
    #[default]
    Denied,
    /// Request the runner's general network opt-in, subject to policy approval.
    Full,
}

fn deserialize_allow_network<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<bool, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StoredNetworkAccess {
        Flag(bool),
        Access(NetworkAccess),
    }

    Ok(match StoredNetworkAccess::deserialize(deserializer)? {
        StoredNetworkAccess::Flag(flag) => flag,
        StoredNetworkAccess::Access(access) => access == NetworkAccess::Full,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeleteConfirmation {
    pub confirm_unregister: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeletedWorkspace {
    pub id: WorkspaceId,
    pub deleted_at: Time,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SlotRef {
    pub id: SlotId,
    pub generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SlotState {
    Idle,
    Leased,
    Cleaning,
    Quarantined,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Slot {
    pub reference: SlotRef,
    pub ws: WorkspaceId,
    pub state: SlotState,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Placement {
    Auto,
    Slot(SlotRef),
    SharedBuild,
    /// Use the owner's explicitly configured unelevated Windows build runner.
    ConfiguredBuild,
    /// Owner-only build of a pinned Git commit using the release cache.
    ReleaseBuild,
}

impl Placement {
    pub(crate) fn is_shared_build(&self) -> bool {
        matches!(self, Self::SharedBuild | Self::ConfiguredBuild | Self::ReleaseBuild)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Mode {
    ReadOnly,
    Writable,
}

/// A control’s status in a proposed launch or in a recorded execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ControlStatus {
    Planned,
    Applied,
    Missing,
    Unverified,
}

/// A control or limitation the owner sees before approving execution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ControlReport {
    pub control: String,
    pub status: ControlStatus,
    pub reason: String,
}

/// The versioned controls and limitations of a workspace’s selected launch path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExecutionPolicy {
    pub workspace: WorkspaceId,
    pub host: String,
    pub backend: String,
    pub runner: String,
    pub revision: u32,
    pub mode: Mode,
    /// Whether this policy requests network access.
    #[serde(
        default,
        alias = "network_access",
        deserialize_with = "deserialize_allow_network"
    )]
    pub allow_network: bool,
    /// Whether the workspace explicitly requested loopback access.
    #[serde(default)]
    pub allow_local_connections: bool,
    pub capabilities: crate::IsolationCapabilities,
    pub controls: Vec<ControlReport>,
    /// A prerequisite that prevents launch even with approval.
    pub unavailable: Option<String>,
}

/// A local server's decision for one directory job. Never a workspace approval.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DirectoryJobPolicy {
    pub request: RequestId,
    pub path: String,
    pub root: String,
    pub policy: ExecutionPolicy,
}

/// The current launch policy and whether this workspace has approved it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceExecution {
    pub policy: ExecutionPolicy,
    /// Applies to owner-configured shared tests on native Windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_test_runner: Option<crate::WindowsTestCapabilities>,
    pub approval_required: bool,
    pub approved: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub argv: Vec<String>,
    #[serde(with = "crate::paths")]
    pub cwd: PathBuf,
    pub mode: Mode,
    pub placement: Placement,
    /// Execution timeout in milliseconds.
    pub timeout: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Source {
    Registered,
    GitCommit,
    IntegrationTrial(String),
    JobOutput(JobId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputKind {
    Symlink,
    Gitlink,
    Other,
}

impl std::fmt::Display for InputKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Symlink => "symlink",
            Self::Gitlink => "gitlink",
            Self::Other => "other",
        })
    }
}

/// A special entry omitted from the worker copy. Paths are workspace-relative.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ExcludedInput {
    #[serde(with = "crate::paths::readable")]
    pub path: PathBuf,
    pub kind: InputKind,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub id: SnapshotId,
    pub ws: WorkspaceId,
    pub source: Source,
    /// Only present on a workspace observation. Never part of the pinned input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_limits: Option<crate::DocumentPreflight>,
    pub base_commit: Option<CommitId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_inputs: Vec<ExcludedInput>,
    pub expires_at: Time,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum JobState {
    Queued,
    Running,
    Cancelling,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
    Unknown,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running | Self::Cancelling)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: JobId,
    pub ws: WorkspaceId,
    pub actor: ActorId,
    pub input: Version,
    pub placement: Placement,
    pub slot: Option<SlotRef>,
    pub state: JobState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum JobEnd {
    Exit(i32),
    TimedOut,
    Cancelled,
    Interrupted,
    Unknown,
    StartFailed,
    SandboxUnavailable { os_error: Option<i32> },
    SaveFailed,
    ConditionsChanged,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum SavedOutput {
    None,
    Snapshot { version: Version, complete: bool },
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GitResult {
    pub commit: CommitId,
    pub reference: String,
    /// Files whose saved output differs from the pinned job input.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_paths: Vec<String>,
    /// Paths already different from the base in the pinned job input.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preexisting_paths: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct JobResult {
    pub job: JobId,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded_inputs: Vec<ExcludedInput>,
    pub end: JobEnd,
    pub output: SavedOutput,
    pub artifacts: Vec<ArtifactRef>,
    /// Whether the saved output differs from the pinned input; absent if unknown.
    #[serde(default)]
    pub changed: Option<bool>,
    /// Launch controls and process termination evidence when the supervisor recorded a start.
    #[serde(default)]
    pub execution: Option<ExecutionPolicy>,
    /// Worker reports for this job attempt, separate from the process end.
    #[serde(default, skip_serializing_if = "WorkerReports::is_empty")]
    pub worker_reports: WorkerReports,
    pub expires_at: Time,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ArtifactKind {
    Stdout,
    Stderr,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ArtifactRef {
    pub id: ArtifactId,
    pub kind: ArtifactKind,
    pub size: u64,
    pub sha256: [u8; 32],
    pub expires_at: Time,
}

/// A half-open interval of byte offsets in a saved artifact.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ByteRange {
    pub start: u64,
    pub end: u64,
}

/// The requested bytes and the reference describing the full saved artifact.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArtifactRead {
    pub reference: ArtifactRef,
    pub range: ByteRange,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PageArgs {
    pub after: Option<PageToken>,
    pub limit: NonZeroU32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<PageToken>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Receipt<T> {
    pub id: RequestId,
    pub accepted: T,
    pub expires_at: Time,
}

impl Receipt<Accepted> {
    pub(crate) fn map<T>(self, extract: impl FnOnce(Accepted) -> T) -> Receipt<T> {
        Receipt {
            id: self.id,
            accepted: extract(self.accepted),
            expires_at: self.expires_at,
        }
    }

    pub(crate) fn workspace(self) -> Receipt<Workspace> {
        self.map(|value| match value {
            Accepted::Register(ws)
            | Accepted::Open(ws)
            | Accepted::Close(ws)
            | Accepted::ApproveWeakIsolation(ws)
            | Accepted::SetWorkspaceNetworkAccess(ws) => ws,
            _ => unreachable!("workspace receipt"),
        })
    }

    pub(crate) fn job(self) -> Receipt<Job> {
        self.map(|value| match value {
            Accepted::Submit(job) | Accepted::Cancel(job) => job,
            _ => unreachable!("job receipt"),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Accepted {
    Register(Workspace),
    Open(Workspace),
    Close(Workspace),
    Delete(DeletedWorkspace),
    Submit(Job),
    Cancel(Job),
    ApproveWeakIsolation(Workspace),
    SetWorkspaceNetworkAccess(Workspace),
    AgentInput(crate::AgentInputReceipt),
    AgentPermissions(crate::AgentPermissionRevision),
    AgentSubmissionCancelled,
    DocumentRename,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum RequestState {
    Pending,
    Completed,
    Failed(Error),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RequestRecord {
    pub receipt: Receipt<Accepted>,
    pub state: RequestState,
}

#[derive(Clone, Debug, Eq, Error, PartialEq, Serialize, Deserialize)]
pub enum Error {
    #[error("writing query not implemented")]
    NotImplemented,
    #[error("invalid input")]
    InvalidInput,
    #[error("not authorized")]
    Forbidden,
    #[error("object not found")]
    NotFound,
    #[error("core or storage unavailable")]
    Unavailable,
    #[error("file exceeds the document read limit")]
    DocumentTooLarge,
    #[error("recoverable document writes are unavailable")]
    DocumentWriteUnavailable,
    #[error("exclusive document rename is unavailable")]
    DocumentRenameUnavailable,
    #[error("document destination already exists")]
    DocumentDestinationExists,
    #[error("document revision changed")]
    DocumentRevisionChanged,
    #[error("document rename could not be confirmed")]
    DocumentRenameUnconfirmed,
    #[error("management directory already in use")]
    AlreadyInUse,
    #[error("request ID was accepted with different arguments")]
    RequestConflict,
    #[error("request receipt expired")]
    RequestExpired,
    #[error("invalid Git worktree root")]
    InvalidRoot,
    #[error("workspace roots overlap")]
    RootOverlap,
    #[error("Git common directory is already registered")]
    RepositoryAlreadyRegistered,
    #[error("workspace {0:?} needs owner approval of the execution policy")]
    WorkspaceApprovalRequired(WorkspaceId),
    #[error("required command isolation is unavailable")]
    SandboxUnavailable,
    /// A runner reported a startup prerequisite failure before command admission.
    #[error("required command isolation is unavailable: {0}")]
    SandboxUnavailableWithReason(String),
    #[error("workspace needs recovery")]
    RecoveryRequired,
    #[error("workspace is busy")]
    WorkspaceBusy,
    #[error("workspace has unresolved changes or unverified work")]
    RetainedData,
    #[error("workspace is closed")]
    WorkspaceClosed,
    #[error("workspace input changed since observation")]
    StaleVersion,
    #[error("slot generation changed")]
    StaleSlot,
    #[error("slot is busy")]
    SlotBusy,
    #[error("result is pending")]
    Pending,
    #[error("result expired")]
    ResultExpired,
    #[error("path escapes the workspace or cannot be staged safely")]
    OutsideWorkspace,
    #[error("cannot stage workspace input {path:?} ({kind}) safely")]
    InputRefused { path: String, kind: InputKind },
    #[error("input version expired")]
    VersionExpired,
    #[error("invalid page position")]
    InvalidPage,
    #[error("byte range is outside the saved artifact")]
    InvalidRange,
    #[error("invalid progress cursor")]
    InvalidCursor,
    #[error("progress cursor expired")]
    CursorExpired,
    #[error("agent settings unavailable: {0}")]
    AgentSettings(String),
    #[error("agent job is no longer accepting input")]
    AgentInputClosed,
    #[error("agent question does not accept answers")]
    AgentQuestionClosed,
}

impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::Unavailable
    }
}

impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self::Unavailable
    }
}
