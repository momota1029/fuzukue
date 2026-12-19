//! One newline-delimited JSON request per authenticated local connection.

#[cfg(windows)]
mod pipe;
#[cfg(windows)]
pub use pipe::{connect_pipe, discover_pipe, LocalServer};
mod agent;
mod embedded;
pub use embedded::Embedded;
pub use agent::AgentCall;
pub use crate::documents::source::{SourceInspection, SourceQuery};

#[cfg(unix)]
use crate::{ActorId, ToryoCore};
use crate::{
    AgentInputReceipt, AgentPermissionRevision, AgentProgress, AgentResult, AgentStatus,
    ArtifactId, Command, CommandSession, CommitId, Error, EventCursor, ExecutionPolicy, Job, JobId,
    JobProgress, JobResult, Mode, Receipt, RequestId, RunSettings, SnapshotId, Version, Workspace,
    WorkspaceExecution, WorkspaceId,
};
use fuzukue_server_protocol::negotiation::{self, Hello, HelloAck};
use serde::{Deserialize, Serialize};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
#[cfg(unix)]
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixListener;

const MAX_REQUEST_BYTES: u64 = fuzukue_server_protocol::DOCUMENT_FRAME_BYTES as u64;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(windows)]
pub(crate) const WINDOWS_ENDPOINT_FILE: &str = "endpoint";

/// Operations available to the actor configured by the server owner.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Hello { offer: Hello },
    Agent {
        owner_key: String,
        call: AgentCall,
    },
    OwnerCommand {
        owner_key: String,
        command: Box<Request>,
    },
    OwnJob {
        owner_key: String,
        target: OwnedJobRequest,
    },
    Push { push: crate::PushCommand },
    RegisterWorkspace {
        request: RequestId,
        #[serde(with = "crate::paths")]
        root: PathBuf,
        settings: RunSettings,
    },
    GetWorkspace {
        workspace: WorkspaceId,
    },
    OpenWorkspace {
        request: RequestId,
        workspace: WorkspaceId,
    },
    CloseWorkspace {
        request: RequestId,
        workspace: WorkspaceId,
    },
    WorkspaceExecution {
        workspace: WorkspaceId,
        mode: Mode,
    },
    ApproveWeakIsolation {
        request: RequestId,
        workspace: WorkspaceId,
        reviewed: ExecutionPolicy,
    },
    ObserveWorkspace {
        workspace: WorkspaceId,
    },
    ObserveCommit {
        workspace: WorkspaceId,
        commit: CommitId,
    },
    Submit {
        request: RequestId,
        workspace: WorkspaceId,
        snapshot: SnapshotId,
        command: Command,
    },
    Status {
        job: JobId,
    },
    Events {
        job: JobId,
        after: Option<EventCursor>,
    },
    Result {
        job: JobId,
    },
    ReadLog {
        artifact: ArtifactId,
        bytes: u64,
    },
    ImportYumarkImage {
        workspace: WorkspaceId,
        relative_path: String,
        names: Vec<String>,
        size: usize,
    },
    ReadYumarkImage {
        workspace: WorkspaceId,
        relative_path: String,
        name: String,
    },
    CreateFile {
        workspace: WorkspaceId,
        reference: Option<String>,
        dir: String,
        name: String,
    },
    WriteDocument {
        workspace: WorkspaceId,
        relative_path: String,
        expected_revision: String,
        #[serde(with = "fuzukue_server_protocol::document_text")]
        text: String,
    },
    RenameDocument {
        request: RequestId,
        workspace: WorkspaceId,
        source: String,
        destination: String,
        expected_revision: String,
    },
    ReadSavedFile {
        snapshot: SnapshotId,
        #[serde(with = "crate::paths")]
        path: PathBuf,
        offset: u64,
        bytes: u64,
    },
    Cancel {
        request: RequestId,
        job: JobId,
    },
}

/// Submit a command or take ownership of an existing command job.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OwnedJobRequest {
    Existing(JobId),
    Submit {
        request: RequestId,
        workspace: WorkspaceId,
        snapshot: SnapshotId,
        command: Command,
    },
}

/// The authentication greeting, a reply, or an item in a progress subscription.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Response {
    Authenticated,
    EnvironmentReady(Option<String>),
    HelloAck(HelloAck),
    IncompatibleVersion(String),
    CursorExpired(ReplaySnapshot),
    Workspace(Receipt<Workspace>),
    WorkspaceInfo(Workspace),
    WorkspaceSlotsSet,
    WorkspaceExecution(WorkspaceExecution),
    Version(Version),
    Accepted(Receipt<Job>),
    JobOwned(JobId),
    Progress(JobProgress),
    Result(JobResult),
    Log(Vec<u8>),
    SavedFile(Vec<u8>),
    AttachmentStaged,
    AgentModel(String),
    AgentSelection(crate::AgentModel),
    AgentCapabilities(crate::AgentCapabilities),
    DocumentSnapshot(fuzukue_server_protocol::DocumentSnapshot),
    PdfSourceLocation(fuzukue_server_protocol::PdfSourceLocation),
    SourcePdfLocation(fuzukue_server_protocol::SourcePdfLocation),
    CitationMatches(Vec<fuzukue_server_protocol::CitationMatch>),
    CitationDiagnostics(fuzukue_server_protocol::CitationDiagnostics),
    CitationLocations(fuzukue_server_protocol::CitationLocations),
    CitationLiterature(fuzukue_server_protocol::CitationLiterature),
    FileEntries(Vec<fuzukue_server_protocol::FileEntry>),
    SourceInspection(SourceInspection),
    DocumentPreflight(crate::DocumentPreflight),
    DocumentRange(fuzukue_server_protocol::DocumentChunk),
    PdfPages(Vec<String>),
    FileChunk(fuzukue_server_protocol::FileChunk),
    FileRevision(String),
    DocumentWrite(fuzukue_server_protocol::DocumentWriteOutcome),
    FileCreated(String),
    DocumentRenamed,
    Queue(Vec<crate::QueueItem>),
    IntegrationPreflight(Option<String>),
    Integration(crate::IntegrationReport),
    ConflictResolution(crate::ConflictResolution),
    PushOutcome(crate::PushOutcome),
    GitResult(crate::GitResult),
    GitHistory { commits: Vec<fuzukue_server_protocol::HistoryCommit>, github_url: Option<String> },
    AgentSubmission(Option<Receipt<Job>>),
    AgentInput(Receipt<AgentInputReceipt>),
    AgentPermissions(Receipt<AgentPermissionRevision>),
    AgentProgress(AgentProgress),
    CommonAgentProgress(crate::CommonAgentProgress),
    AgentStatus(AgentStatus),
    RunningJobs(Vec<JobId>),
    WorkActivityHead(crate::work_activity::Head),
    WorkActivityExpiry(std::collections::BTreeMap<JobId, crate::Time>),
    WorkActivityPage(crate::work_activity::Page),
    AgentResult(AgentResult),
    PublishedDocuments(fuzukue_server_protocol::PublishedDocuments),
    End,
    Error(Error),
}

/// A terminal progress snapshot after older events have expired.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "stream", content = "snapshot", rename_all = "snake_case")]
pub enum ReplaySnapshot {
    Agent(AgentStatus),
    Command(JobProgress),
}

#[cfg(unix)]
/// A local listener that trusts peers with the owner's effective Unix UID.
///
/// The socket has a private parent directory. Each connection's kernel-reported
/// UID is checked before any request is read, and the actor is fixed at bind time.
pub struct LocalServer {
    listener: UnixListener,
    session: CommandSession,
    uid: libc::uid_t,
    owner_key: Option<Arc<agent::OwnerKey>>,
    path: PathBuf,
    _directory: TempDir,
}

#[cfg(unix)]
fn command_socket_directory(temp: &Path) -> io::Result<TempDir> {
    use std::os::unix::net::SocketAddr;
    let mut builder = tempfile::Builder::new();
    builder.prefix("toryo-").rand_bytes(6)
        .permissions(std::fs::Permissions::from_mode(0o700));
    // Darwin's sun_path is 104 bytes including the terminator. Test the
    // encoded pathname before creating anything in a deeply nested TMPDIR.
    let example = temp.join("toryo-XXXXXX/commands.sock");
    if !temp.is_absolute() || SocketAddr::from_pathname(&example).is_err() {
        return builder.tempdir_in("/tmp");
    }
    builder.tempdir_in(temp)
}

#[cfg(all(test, unix))]
#[test]
fn long_multibyte_tmpdir_uses_a_short_private_socket_directory() -> io::Result<()> {
    let root = Path::new("/tmp").join("あ".repeat(36));
    let directory = command_socket_directory(&root)?;
    assert_eq!(directory.path().parent(), Some(Path::new("/tmp")));
    assert_eq!(directory.path().metadata()?.permissions().mode() & 0o777, 0o700);
    let path = directory.path().join("commands.sock");
    assert!(path.as_os_str().len() < 104);
    let _listener = std::os::unix::net::UnixListener::bind(path)?;
    Ok(())
}

#[cfg(unix)]
impl LocalServer {
    pub fn bind(core: ToryoCore, actor: ActorId) -> io::Result<Self> {
        let directory = command_socket_directory(&std::env::temp_dir())?;
        let path = directory.path().join("commands.sock");
        let listener = UnixListener::bind(&path)?;
        // SAFETY: geteuid takes no arguments and reads this process's effective UID.
        let uid = unsafe { libc::geteuid() };
        Ok(Self {
            listener,
            session: CommandSession::new(core, actor),
            uid,
            owner_key: None,
            path,
            _directory: directory,
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.path
    }

    /// Enable the agent API and require the server-lifetime owner key for all
    /// requests. Share the key only with the user-side client.
    pub fn enable_agent_access(&mut self) -> io::Result<&str> {
        if self.owner_key.is_none() {
            self.owner_key = Some(Arc::new(agent::OwnerKey::generate()?));
        }
        Ok(self
            .owner_key
            .as_deref()
            .expect("owner key enabled")
            .expose())
    }

    pub async fn serve(self) -> io::Result<()> {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = self.listener.accept() => {
                    let (stream, _) = accepted?;
                    let session = self.session.clone();
                    let authorized = stream.peer_cred().is_ok_and(|peer| peer.uid() == self.uid);
                    let owner_key = self.owner_key.clone();
                    let (reader, writer) = stream.into_split();
                    connections.spawn(serve_connection(reader, writer, authorized, session, owner_key));
                }
                // Connection failures are independent of jobs and of other peers.
                _ = connections.join_next(), if !connections.is_empty() => {}
            }
        }
    }
}

async fn serve_connection(
    reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    authorized: bool,
    session: CommandSession,
    owner_key: Option<Arc<agent::OwnerKey>>,
) -> io::Result<()> {
    if !authorized {
        return send(&mut writer, Response::Error(Error::Forbidden)).await;
    }
    let local = Hello::local(&[
        negotiation::DURABLE_REPLAY, negotiation::INTEGRATION_QUEUE, negotiation::JOB_ORCHESTRATION,
        negotiation::INTEGRATION_PREFLIGHT, negotiation::INTEGRATION_RETRY, negotiation::CONFLICT_RESOLUTION,
        negotiation::FILE_STREAM, negotiation::PDF_BATCH, negotiation::DIRECTORY_MODE,
    ]).with_writing();
    // Version 1 reads the authentication tag and ignores extra greeting fields.
    send(&mut writer, serde_json::json!({"type":"authenticated", "hello":local})).await?;

    let mut reader = BufReader::new(reader);
    let mut orchestration = false;
    let mut durable_replay = false;
    let mut writing = negotiation::WritingCapabilities::default();
    let request = match read_request(&mut reader).await? {
        Some(Ok(Request::Hello { offer })) => {
            let Some(ack) = local.negotiate(&offer) else {
                return send(&mut writer, Response::IncompatibleVersion(negotiation::UPDATE_REQUIRED.into())).await;
            };
            orchestration = ack.supports(negotiation::JOB_ORCHESTRATION);
            durable_replay = ack.supports(negotiation::DURABLE_REPLAY);
            writing = ack.writing();
            send(&mut writer, Response::HelloAck(ack)).await?;
            read_request(&mut reader).await?
        }
        request => request,
    };
    let Some(request) = request else {
        return Ok(());
    };
    let request = match request {
        Ok(request) => request,
        Err(error) => return send(&mut writer, Response::Error(error)).await,
    };

    if let Request::OwnJob { owner_key: key, target } = request {
        if !owner_key.as_deref().is_some_and(|owner| owner.matches(&key)) {
            return send(&mut writer, Response::Error(Error::Forbidden)).await;
        }
        return serve_owned_job(&mut reader, &mut writer, &session, target).await;
    }

    // Consume continuation frames on this connection before the usual
    // disconnect monitor starts reading. No partial file or upload ID exists.
    if let Request::OwnerCommand { owner_key: key, command } = &request {
        if let Request::ImportYumarkImage { workspace, relative_path, names, size } = command.as_ref() {
            if !owner_key.as_deref().is_some_and(|owner| owner.matches(key)) {
                return send(&mut writer, Response::Error(Error::Forbidden)).await;
            }
            if !writing.yumark_images {
                return send(&mut writer, Response::Error(Error::NotImplemented)).await;
            }
            let Ok(data) = fuzukue_server_protocol::yumark_images::receive(&mut reader, *size).await else {
                return send(&mut writer, Response::Error(Error::InvalidInput)).await;
            };
            let (workspace, path, names) = (workspace.clone(), relative_path.clone(), names.clone());
            let result = session.call(move |core, actor| {
                core.import_yumark_image(actor, &workspace, &path, &names, &data)
            }).await;
            return send(&mut writer, result.map(Response::FileCreated).unwrap_or_else(Response::Error)).await;
        }
    }
    let can_ack = durable_replay && match &request {
        Request::Agent { call: AgentCall::Events { .. } | AgentCall::CommonEvents { .. }, .. }
        | Request::Events { .. } => true,
        Request::OwnerCommand { command, .. } => matches!(command.as_ref(), Request::Events { .. }),
        _ => false,
    };
    tokio::select! {
        biased;
        response = serve_request(&mut writer, &session, request, owner_key.as_deref(), durable_replay, writing, orchestration) => response,
        disconnected = wait_for_disconnect(&mut reader, can_ack) => disconnected,
    }
}

async fn serve_owned_job(
    reader: &mut BufReader<impl AsyncRead + Unpin>,
    writer: &mut (impl AsyncWrite + Unpin),
    session: &CommandSession,
    target: OwnedJobRequest,
) -> io::Result<()> {
    // Submission can commit after the client disconnects. Wait for its receipt
    // before acting on EOF so an acceptance can never escape cancellation.
    let job = match target {
        OwnedJobRequest::Submit { request, workspace, snapshot, command } => session
            .submit(request, workspace, snapshot, command)
            .await
            .map(|receipt| receipt.accepted.id),
        OwnedJobRequest::Existing(job) if !job.0.starts_with("agent-") => {
            session.status(job).await.map(|progress| progress.job.id)
        }
        OwnedJobRequest::Existing(_) => Err(Error::Forbidden),
    };
    let job = match job {
        Ok(job) => job,
        Err(error) => return send(writer, Response::Error(error)).await,
    };

    let disconnected = tokio::select! {
        disconnected = wait_for_disconnect(reader, false) => disconnected,
        sent = send(writer, Response::JobOwned(job.clone())) => match sent {
            Ok(()) => wait_for_disconnect(reader, false).await,
            Err(error) => Err(error),
        },
    };
    let cancelled = async {
        if !session.status(job.clone()).await?.job.state.is_terminal() {
            let request = RequestId(format!("owned-cancel-{:032x}", rand::random::<u128>()));
            session.cancel(request, job).await?;
        }
        Ok::<_, Error>(())
    }
    .await;
    if let Err(error) = cancelled {
        eprintln!("Could not cancel the disconnected Toryo job: {error}");
        return Err(io::Error::other(error));
    }
    disconnected
}

async fn wait_for_disconnect(
    reader: &mut BufReader<impl AsyncRead + Unpin>,
    can_ack: bool,
) -> io::Result<()> {
    if !can_ack {
        return reader.fill_buf().await.map(|_| ());
    }
    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case")]
    enum Control {
        Ack { cursor: u64 },
    }
    // Acknowledgements are cumulative on this stream. The receiving server owns
    // the durable checkpoint; Toryo retains history according to result expiry.
    let mut acknowledged = 0;
    loop {
        let mut frame = Vec::new();
        reader.take(MAX_REQUEST_BYTES).read_until(b'\n', &mut frame).await?;
        if !frame.ends_with(b"\n") {
            return Ok(());
        }
        match serde_json::from_slice(&frame) {
            Ok(Control::Ack { cursor }) if cursor >= acknowledged => acknowledged = cursor,
            _ => return Ok(()),
        }
    }
}

async fn read_request(
    reader: &mut BufReader<impl AsyncRead + Unpin>,
) -> io::Result<Option<Result<Request, Error>>> {
    let mut frame = Vec::new();
    tokio::time::timeout(
        REQUEST_TIMEOUT,
        reader.take(MAX_REQUEST_BYTES).read_until(b'\n', &mut frame),
    )
    .await??;
    if frame.is_empty() {
        return Ok(None);
    }
    let request = frame.ends_with(b"\n")
        .then(|| serde_json::from_slice(&frame).ok())
        .flatten()
        .ok_or(Error::InvalidInput);
    Ok(Some(request))
}

async fn serve_request(
    writer: &mut (impl AsyncWrite + Unpin),
    session: &CommandSession,
    request: Request,
    owner: Option<&agent::OwnerKey>,
    durable_replay: bool,
    writing: negotiation::WritingCapabilities,
    orchestration: bool,
) -> io::Result<()> {
    let request = match request {
        Request::Agent { owner_key, call } => {
            let reply = if owner.is_some_and(|owner| owner.matches(&owner_key)) {
                if !orchestration && matches!(call, AgentCall::ObservePromotion { .. } | AgentCall::OrderedIntegration { .. }) {
                    return send(writer, Response::Error(Error::InvalidInput)).await;
                }
                let mut reply = agent::serve(writer, session, call, durable_replay, writing).await?;
                if !orchestration {
                    if let Ok(Response::Integration(report)) = &mut reply {
                        report.conflicting_paths.clear();
                    }
                }
                reply
            } else {
                Err(Error::Forbidden)
            };
            return send(writer, reply.unwrap_or_else(Response::Error)).await;
        }
        Request::OwnerCommand { owner_key, command }
            if owner.is_some_and(|owner| owner.matches(&owner_key)) =>
        {
            *command
        }
        // Saved snapshots and changes to live documents require an owner key.
        request
            if owner.is_none()
                && !matches!(
                    request,
                    Request::Push { .. }
                        | Request::ObserveCommit { .. }
                        | Request::Submit { command: crate::Command { placement: crate::Placement::ConfiguredBuild | crate::Placement::ReleaseBuild, .. }, .. }
                        | Request::ReadSavedFile { .. }
                        | Request::ImportYumarkImage { .. }
                        | Request::ReadYumarkImage { .. }
                        | Request::CreateFile { .. }
                        | Request::WriteDocument { .. }
                        | Request::RenameDocument { .. }
                ) => request,
        _ => return send(writer, Response::Error(Error::Forbidden)).await,
    };
    let reply = match request {
        Request::Hello { .. }
        | Request::Agent { .. }
        | Request::OwnerCommand { .. }
        | Request::OwnJob { .. } => Err(Error::InvalidInput),
        Request::Status { ref job }
        | Request::Result { ref job }
        | Request::Events { ref job, .. }
        | Request::Cancel { ref job, .. }
            if job.0.starts_with("agent-") =>
        {
            Err(Error::Forbidden)
        }
        Request::Push { push } => session
            .call(move |core, actor| core.approved_push(actor, push))
            .await
            .map(Response::PushOutcome),
        Request::RegisterWorkspace {
            request,
            root,
            settings,
        } => session
            .register_workspace(request, root, settings)
            .await
            .map(Response::Workspace),
        Request::GetWorkspace { workspace } => session
            .get_workspace(workspace)
            .await
            .map(Response::WorkspaceInfo),
        Request::OpenWorkspace { request, workspace } => session
            .open_workspace(request, workspace)
            .await
            .map(Response::Workspace),
        Request::CloseWorkspace { request, workspace } => session
            .close_workspace(request, workspace)
            .await
            .map(Response::Workspace),
        Request::WorkspaceExecution { workspace, mode } => session
            .workspace_execution(workspace, mode)
            .await
            .map(Response::WorkspaceExecution),
        Request::ApproveWeakIsolation {
            request,
            workspace,
            reviewed,
        } => session
            .approve_weak_isolation(request, workspace, reviewed)
            .await
            .map(Response::Workspace),
        Request::ObserveWorkspace { workspace } => session
            .call(move |core, actor| core.observe_workspace_with_limits(actor, &workspace))
            .await
            .map(|(version, limits)| Response::Version(Version {
                document_limits: Some(limits.page(0)), ..version
            })),
        Request::ObserveCommit { workspace, commit } => session
            .observe_commit(workspace, commit)
            .await
            .map(Response::Version),
        Request::Submit {
            request,
            workspace,
            snapshot,
            command,
        } => session
            .submit(request, workspace, snapshot, command)
            .await
            .map(Response::Accepted),
        Request::Status { job } => session.status(job).await.map(Response::Progress),
        Request::Result { job } => session.result(job).await.map(Response::Result),
        Request::ReadLog { artifact, bytes } => {
            session.read_log(artifact, bytes).await.map(Response::Log)
        }
        Request::ImportYumarkImage { .. } => Err(Error::InvalidInput),
        Request::ReadYumarkImage { .. } if !writing.yumark_images => Err(Error::NotImplemented),
        Request::ReadYumarkImage { workspace, relative_path, name } => {
            let snapshot = match session.call(move |core, actor| {
                core.read_yumark_image(actor, &workspace, &relative_path, &name)
            }).await {
                Ok(snapshot) => snapshot,
                Err(error) => return send(writer, Response::Error(error)).await,
            };
            let mut offset = 0;
            loop {
                let chunk = match snapshot.chunk(offset) {
                    Ok(chunk) => chunk,
                    Err(error) => break Err(error),
                };
                offset += fuzukue_server_protocol::FILE_CHUNK_BYTES as u64;
                if offset >= chunk.size { break Ok(Response::FileChunk(chunk)); }
                send(writer, Response::FileChunk(chunk)).await?;
            }
        }
        Request::CreateFile { workspace, reference, dir, name } => session
            .call(move |core, actor| core.create_file(actor, &workspace, reference.as_deref(), &dir, &name))
            .await.map(Response::FileCreated),
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        Request::WriteDocument { ref text, .. } if text.len() > writing.document_limit() =>
            Err(Error::DocumentTooLarge),
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        Request::WriteDocument { workspace, relative_path, expected_revision, text } => session
            .call(move |core, actor| {
                core.write_document(actor, &workspace, &relative_path, &expected_revision, text)
            })
            .await
            .map(|outcome| Response::DocumentWrite(outcome.for_peer(writing))),
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        Request::WriteDocument { .. } => Err(Error::DocumentWriteUnavailable),
        #[cfg(any(target_os = "linux", target_os = "macos", windows))]
        Request::RenameDocument {
            request,
            workspace,
            source,
            destination,
            expected_revision,
        } => session
            .call(move |core, actor| {
                core.rename_document(
                    actor, &request, &workspace, &source, &destination, &expected_revision,
                )
            })
            .await
            .map(|()| Response::DocumentRenamed),
        #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
        Request::RenameDocument { .. } => Err(Error::DocumentRenameUnavailable),
        Request::ReadSavedFile { snapshot, path, offset, bytes } => session
            .read_saved_file(snapshot, path, offset, bytes)
            .await
            .map(Response::SavedFile),
        Request::Cancel { request, job } => {
            session.cancel(request, job).await.map(Response::Accepted)
        }
        Request::Events { job, after } => {
            let mut events = session.events(job.clone(), after).require_full_replay(durable_replay);
            loop {
                match events.next().await {
                    Ok(Some(progress)) => send(writer, Response::Progress(progress)).await?,
                    Ok(None) => break Ok(Response::End),
                    Err(Error::CursorExpired) if durable_replay => break session.status(job).await
                        .map(|status| Response::CursorExpired(ReplaySnapshot::Command(status))),
                    Err(error) => break Err(error),
                }
            }
        }
    };
    send(writer, reply.unwrap_or_else(Response::Error)).await
}

async fn send(writer: &mut (impl AsyncWrite + Unpin), response: impl Serialize) -> io::Result<()> {
    let mut frame = serde_json::to_vec(&response)?;
    frame.push(b'\n');
    writer.write_all(&frame).await
}
