use super::{send, Response};
use crate::{
    AgentInput, AgentMcpConnection, AgentPermissions, AgentRequest, CommandSession, Error, EventCursor, JobId,
    RequestId, SkillSnapshot,
};
use serde::{Deserialize, Serialize};
use std::io;
use tokio::io::AsyncWrite;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentCall {
    EnvironmentInfo,
    SetWorkspaceSlots {
        workspace: Option<crate::WorkspaceId>,
        #[serde(default)]
        include_directories: bool,
        slots: std::num::NonZeroU32,
    },
    OpenDirectory {
        path: String,
        #[serde(default)]
        allow_network: bool,
        approval_workspace: Option<crate::WorkspaceId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<crate::Mode>,
        /// Also consider an already open, unapproved directory. The result
        /// still requires a separate policy check for this job.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        for_job: bool,
    },
    // Only accepted on the authenticated owner channel. Observing an input
    // never authorizes a subsequent ordinary submission.
    ObserveDirectoryJob {
        directory: crate::DirectoryJobPolicy,
    },
    SubmitDirectoryJob {
        request: RequestId,
        input: AgentRequest,
        directory: crate::DirectoryJobPolicy,
    },
    StartDirectoryJob {
        job: JobId,
        directory: crate::DirectoryJobPolicy,
    },
    Capabilities {
        runtime: crate::AgentRuntime,
        provider: crate::ModelProvider,
    },
    Enqueue { job: JobId, target: String, test: crate::TestSpec },
    Queue { workspace: crate::WorkspaceId, target: String },
    GitResult { job: JobId },
    ObservePromotion { parent: JobId },
    OrderedIntegration { job: JobId, config: crate::IntegrationConfig, after: u64, peers: Vec<JobId> },
    IntegrationPreflight { workspace: crate::WorkspaceId, config: crate::IntegrationConfig },
    IntegrationStatus { job: JobId, after: u64 },
    PrepareConflictResolution { job: JobId, attachment_id: String },
    ReconcileConflictResolution { original: JobId, resolution: JobId, after: u64 },
    RetryIntegration { job: JobId, stopped_at: u64, after: u64 },
    Integration { job: JobId, config: crate::IntegrationConfig, #[serde(default)] after: u64 },
    GitHistory { workspace: crate::WorkspaceId, skip: usize, head: Option<String> },
    Repair { item: String },
    IntegrateNext { workspace: crate::WorkspaceId, target: String },
    CheckSettings {
        model: String,
        effort: Option<String>,
        fast: bool,
    },
    PreflightDocuments { workspace: crate::WorkspaceId, #[serde(default)] offset: usize },
    ReadPdfPages {
        workspace: crate::WorkspaceId, relative_path: String, first_page: u32, last_page: u32,
    },
    ReadDocumentRange {
        workspace: crate::WorkspaceId, relative_path: String,
        offset: usize, length: usize, revision: Option<String>,
    },
    ReadDocument {
        workspace: crate::WorkspaceId,
        relative_path: String,
    },
    LocatePdf {
        workspace: crate::WorkspaceId,
        relative_path: String,
        pdf_revision: fuzukue_server_protocol::PdfRevision,
        page: usize,
        x: fuzukue_server_protocol::PageFraction,
        y: fuzukue_server_protocol::PageFraction,
    },
    LocateSourceInPdf {
        workspace: crate::WorkspaceId,
        relative_path: String,
        pdf_revision: fuzukue_server_protocol::PdfRevision,
        file: String,
        line: u64,
        column: Option<u64>,
    },
    SearchCitations {
        workspace: crate::WorkspaceId,
        relative_path: String,
        query: String,
        limit: u32,
    },
    CheckCitations { workspace: crate::WorkspaceId, relative_path: String },
    ListCitationLiterature {
        workspace: crate::WorkspaceId,
        relative_path: String,
        key: String,
        bib_file: String,
        offset: usize,
    },
    ListCitationLocations {
        workspace: crate::WorkspaceId,
        relative_path: String,
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bib_file: Option<String>,
        #[serde(default)]
        offset: usize,
    },
    ListFiles { workspace: crate::WorkspaceId, relative_path: String },
    ListEnvironmentFiles { directory: String, path: String },
    InspectSource { workspace: crate::WorkspaceId, query: super::SourceQuery },
    InspectEnvironmentSource { directory: Option<String>, query: super::SourceQuery },
    EnvironmentGitHistory { directory: String },
    PublishDocuments { job: JobId, generation: fuzukue_server_protocol::DocumentGeneration },
    ReadFileChunk {
        workspace: crate::WorkspaceId, relative_path: String, offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
    },
    ReadFileStream { workspace: crate::WorkspaceId, relative_path: String },
    WatchFileRevision { workspace: crate::WorkspaceId, relative_path: String },
    StageAttachment {
        id: String,
        size: u64,
        offset: u64,
        data: String,
    },
    Submit {
        request: RequestId,
        input: AgentRequest,
    },
    SubmitNamed {
        request: RequestId,
        input: AgentRequest,
        name: String,
        #[serde(default)]
        skills: SkillSnapshot,
        connection: Option<AgentMcpConnection>,
    },
    SubmitModel {
        request: RequestId,
        input: AgentRequest,
        selection: crate::AgentModel,
        #[serde(default)]
        skills: SkillSnapshot,
        connection: Option<AgentMcpConnection>,
    },
    Develop {
        request: RequestId,
        input: AgentRequest,
        test: crate::TestSpec,
        #[serde(default)]
        skills: SkillSnapshot,
    },
    SubmitScoped {
        request: RequestId,
        input: AgentRequest,
        connection: AgentMcpConnection,
    },
    SubmitWithSkills {
        request: RequestId,
        input: AgentRequest,
        skills: SkillSnapshot,
        connection: Option<AgentMcpConnection>,
    },
    ReconcileSubmission {
        request: RequestId,
        input: AgentRequest,
        cancel_pending: bool,
    },
    ReconcileDevelopment {
        request: RequestId,
        input: AgentRequest,
        test: crate::TestSpec,
        #[serde(default)]
        skills: SkillSnapshot,
        cancel_pending: bool,
    },
    Input {
        request: RequestId,
        job: JobId,
        input: AgentInput,
    },
    SetPermissions {
        request: RequestId,
        job: JobId,
        permissions: AgentPermissions,
    },
    Selection {
        job: JobId,
    },
    Status {
        job: JobId,
    },
    Events {
        job: JobId,
        after: Option<EventCursor>,
    },
    CommonEvents {
        job: JobId,
        after: Option<EventCursor>,
    },
    RunningJobs { job: Option<JobId> },
    WorkActivityHead { job: JobId },
    WorkActivityExpiry { jobs: Vec<JobId> },
    WorkActivityPage {
        job: JobId,
        after: Option<crate::work_activity::Cursor>,
        through: crate::work_activity::Cursor,
    },
    Result {
        job: JobId,
    },
    Cancel {
        request: RequestId,
        job: JobId,
    },
}

pub(super) async fn serve(
    writer: &mut (impl AsyncWrite + Unpin),
    session: &CommandSession,
    call: AgentCall,
    durable_replay: bool,
    writing: fuzukue_server_protocol::negotiation::WritingCapabilities,
) -> io::Result<Result<Response, Error>> {
    let response = match call {
        AgentCall::EnvironmentInfo => Ok(Response::EnvironmentReady(crate::policy::host_identity().map(|host| {
            let distro = std::env::var("WSL_DISTRO_NAME").unwrap_or_default();
            format!("{}:{host}:{distro}", std::env::consts::OS)
        }))),
        AgentCall::SetWorkspaceSlots { workspace, include_directories, slots } => session
            .call(move |core, actor| core.resize_workspaces(actor, workspace.as_ref(), include_directories, slots))
            .await.map(|()| Response::WorkspaceSlotsSet),
        AgentCall::OpenDirectory { path, allow_network, approval_workspace, mode, for_job } => session
            .call(move |core, actor| core.open_directory_for_mode(
                actor, std::path::Path::new(&path), allow_network, approval_workspace.as_ref(), mode, for_job,
            ))
            .await.map(Response::WorkspaceInfo),
        AgentCall::ObserveDirectoryJob { directory } => session
            .call(move |core, actor| {
                core.observe_directory(actor, &directory.policy.workspace, Some(&directory))
            }).await.map(|(version, _)| Response::Version(version)),
        AgentCall::SubmitDirectoryJob { request, input, directory } => session
            .call(move |core, actor| core.submit_configured_agent(
                actor, &request, input, Default::default(), None, None, None, None, Some(directory),
            )).await.map(Response::Accepted),
        AgentCall::StartDirectoryJob { job, directory } => session
            .call(move |core, actor| core.start_directory_job(actor, &job, &directory))
            .await.map(|()| Response::DirectoryJobStarted),
        AgentCall::Capabilities { runtime, provider } => Ok(Response::AgentCapabilities(
            crate::agent_capabilities(runtime, provider),
        )),
        AgentCall::Selection { job } => session
            .call(move |core, actor| core.agent_model(actor, &job))
            .await
            .map(Response::AgentSelection),
        AgentCall::GitHistory { workspace, skip, head } => session
            .call(move |core, actor| core.git_history(actor, &workspace, skip, head.as_deref()))
            .await
            .map(|(commits, github_url)| Response::GitHistory { commits, github_url }),
        AgentCall::GitResult { job } => session
            .call(move |core, actor| core.agent_git_result(actor, &job))
            .await
            .map(Response::GitResult),
        AgentCall::PrepareConflictResolution { job, attachment_id } => session
            .call(move |core, actor| core.prepare_conflict_resolution(actor, &job, &attachment_id))
            .await
            .map(Response::ConflictResolution),
        AgentCall::ReconcileConflictResolution { original, resolution, after } => session
            .call(move |core, actor| core.reconcile_conflict_resolution(actor, &original, &resolution, after))
            .await
            .map(Response::Integration),
        AgentCall::ObservePromotion { parent } => session
            .call(move |core, actor| core.observe_promotion(actor, &parent))
            .await.map(Response::Version),
        AgentCall::OrderedIntegration { job, config, after, peers } => session
            .call(move |core, actor| core.ordered_integration(actor, &job, config, after, &peers))
            .await.map(Response::Integration),
        AgentCall::IntegrationPreflight { workspace, config } => session
            .call(move |core, actor| core.integration_preflight(actor, &workspace, &config))
            .await
            .map(Response::IntegrationPreflight),
        AgentCall::IntegrationStatus { job, after } => session
            .call(move |core, actor| core.integration_status(actor, &job, after))
            .await
            .map(Response::Integration),
        AgentCall::RetryIntegration { job, stopped_at, after } => session
            .call(move |core, actor| core.retry_integration(actor, &job, stopped_at, after))
            .await
            .map(Response::Integration),
        AgentCall::Integration { job, config, after } => session
            .call(move |core, actor| core.integration(actor, &job, config, after))
            .await
            .map(Response::Integration),
        AgentCall::Repair { item } => session
            .call(move |core, actor| core.repair(actor, &item))
            .await
            .map(|item| Response::Queue(vec![item])),
        AgentCall::Enqueue { job, target, test } => session
            .call(move |core, actor| core.enqueue(actor, &job, target, test))
            .await
            .map(|item| Response::Queue(vec![item])),
        AgentCall::Queue { workspace, target } => session
            .call(move |core, actor| core.queue(actor, &workspace, &target))
            .await
            .map(Response::Queue),
        AgentCall::IntegrateNext { workspace, target } => session
            .call(move |core, actor| core.integrate_next(actor, &workspace, &target))
            .await
            .map(|item| Response::Queue(item.into_iter().collect())),
        AgentCall::CheckSettings { model, effort, fast } => session
            .check_codex_settings(model, effort, fast).await.map(Response::AgentModel),
        AgentCall::SubmitNamed { request, input, name, skills, connection } => session
            .call(move |core, actor| core.submit_named_agent(actor, &request, input, &name, skills, connection))
            .await
            .map(Response::Accepted),
        AgentCall::SubmitModel { request, input, selection, skills, connection } => session
            .call(move |core, actor| core.submit_agent_model(actor, &request, input, selection, skills, connection))
            .await
            .map(Response::Accepted),
        AgentCall::PublishDocuments { job, generation } => session
            .call(move |core, actor| core.publish_documents(actor, &job, generation))
            .await
            .map(Response::PublishedDocuments),
        AgentCall::PreflightDocuments { workspace, offset } => session
            .call(move |core, actor| core.preflight_documents(actor, &workspace, offset))
            .await.map(Response::DocumentPreflight),
        AgentCall::ReadPdfPages { workspace, relative_path, first_page, last_page } => session
            .read_pdf_pages(workspace, relative_path, first_page, last_page)
            .await.map(Response::PdfPages),
        AgentCall::ReadDocumentRange { workspace, relative_path, offset, length, revision } => session
            .call(move |core, actor| core.read_document_range(actor, &workspace, &relative_path, offset, length, revision.as_deref()))
            .await.map(Response::DocumentRange),
        AgentCall::ListFiles { workspace, relative_path } => session
            .call(move |core, actor| core.list_files(actor, &workspace, &relative_path))
            .await.map(Response::FileEntries),
        AgentCall::ListEnvironmentFiles { directory, path } => session
            .call(move |_, _| {
                let directory = std::path::Path::new(&directory);
                if !directory.is_absolute() { return Err(Error::InvalidInput); }
                let path = directory.join(path);
                crate::documents::list_native_files(path.to_str().ok_or(Error::InvalidInput)?)
            })
            .await.map(Response::FileEntries),
        AgentCall::InspectSource { workspace, query } => session
            .call(move |core, actor| core.inspect_source(actor, &workspace, query))
            .await.map(Response::SourceInspection),
        AgentCall::InspectEnvironmentSource { directory, query } => session
            .call(move |core, actor| core.inspect_source_at(actor, None, directory.as_deref(), query))
            .await.map(Response::SourceInspection),
        AgentCall::EnvironmentGitHistory { directory } => session
            .call(move |core, actor| core.git_history_at(actor, None, Some(&directory), 0, None))
            .await.map(|(commits, github_url)| Response::GitHistory { commits, github_url }),
        AgentCall::ReadFileChunk { workspace, relative_path, offset, revision } => session
            .call(move |core, actor| core.read_file_chunk_at_revision(actor, &workspace, &relative_path, offset, revision.as_deref()))
            .await.map(Response::FileChunk),
        AgentCall::WatchFileRevision { workspace, relative_path } => {
            // Stay on one authenticated bridge. The outer disconnect select
            // drops this future when the last reader goes away.
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(1));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tick.tick().await;
                let workspace = workspace.clone();
                let path = relative_path.clone();
                let result = session.call(move |core, actor| {
                    core.file_revision(actor, &workspace, &path)
                }).await;
                match result {
                    Ok(revision) => send(writer, Response::FileRevision(revision)).await?,
                    Err(cause) => break Err(cause),
                }
            }
        }
        AgentCall::ReadFileStream { workspace, relative_path } => {
            let snapshot = match session.call(move |core, actor| {
                core.binary_snapshot(actor, &workspace, &relative_path)
            }).await {
                Ok(snapshot) => snapshot,
                Err(cause) => return Ok(Err(cause)),
            };
            let mut offset = 0;
            loop {
                let chunk = match snapshot.chunk(offset) {
                    Ok(chunk) => chunk,
                    Err(cause) => break Err(cause),
                };
                offset += fuzukue_server_protocol::FILE_CHUNK_BYTES as u64;
                if offset >= chunk.size {
                    break Ok(Response::FileChunk(chunk));
                }
                send(writer, Response::FileChunk(chunk)).await?;
            }
        }
        AgentCall::LocatePdf { .. } | AgentCall::LocateSourceInPdf { .. }
            if !writing.synctex_navigation => Err(Error::NotImplemented),
        AgentCall::SearchCitations { .. } | AgentCall::CheckCitations { .. }
            if !writing.citations => Err(Error::NotImplemented),
        AgentCall::ListCitationLiterature { .. }
            if !writing.citation_literature => Err(Error::NotImplemented),
        AgentCall::ListCitationLocations { .. }
            if !writing.citation_locations => Err(Error::NotImplemented),
        AgentCall::LocatePdf { workspace, relative_path, pdf_revision, page, x, y } => session
            .call(move |core, actor| core.locate_pdf(actor, &workspace, &relative_path, pdf_revision, (page, x.into(), y.into())))
            .await.map(Response::PdfSourceLocation),
        AgentCall::LocateSourceInPdf { workspace, relative_path, pdf_revision, file, line, column } => session
            .call(move |core, actor| core.locate_source_in_pdf(actor, &workspace, &relative_path, pdf_revision, (&file, line, column)))
            .await.map(Response::SourcePdfLocation),
        AgentCall::SearchCitations { workspace, relative_path, query, limit } => session
            .call(move |core, actor| core.search_citations(actor, &workspace, &relative_path, &query, limit))
            .await.map(|mut matches| {
                if !writing.citation_locations {
                    for hit in &mut matches { hit.usage = None; }
                }
                Response::CitationMatches(matches)
            }),
        AgentCall::ListCitationLiterature { workspace, relative_path, key, bib_file, offset } => session
            .call(move |core, actor| core.citation_literature(actor, &workspace, &relative_path, &key, &bib_file, offset))
            .await.map(Response::CitationLiterature),
        AgentCall::ListCitationLocations { workspace, relative_path, key, bib_file, offset } => session
            .call(move |core, actor| core.citation_locations(actor, &workspace, &relative_path, &key, bib_file.as_deref(), offset))
            .await.map(Response::CitationLocations),
        AgentCall::CheckCitations { workspace, relative_path } => session
            .call(move |core, actor| core.check_citations(actor, &workspace, &relative_path))
            .await.map(Response::CitationDiagnostics),
        AgentCall::ReadDocument { workspace, relative_path } => session
            .call(move |core, actor| core.read_document(actor, &workspace, &relative_path))
            .await
            .map(Response::DocumentSnapshot),
        AgentCall::StageAttachment { id, size, offset, data } => session
            .call(move |core, _| core.stage_agent_attachment(&id, size, offset, &data))
            .await
            .map(|()| Response::AttachmentStaged),
        AgentCall::Submit { request, input } => session
            .submit_agent(request, input)
            .await
            .map(Response::Accepted),
        AgentCall::Develop { request, input, test, skills } => session.call(move |core, actor| {
            core.submit_configured_agent(actor, &request, input, skills, None, Some(test), None, None, None)
        }).await.map(Response::Accepted),
        AgentCall::SubmitScoped { request, input, connection } => session
            .submit_agent_scoped(request, input, connection)
            .await
            .map(Response::Accepted),
        AgentCall::SubmitWithSkills {
            request,
            input,
            skills,
            connection,
        } => session
            .submit_agent_with_skills(request, input, skills, connection)
            .await
            .map(Response::Accepted),
        AgentCall::ReconcileSubmission { request, input, cancel_pending } => session
            .reconcile_agent_submission(request, input, cancel_pending)
            .await
            .map(Response::AgentSubmission),
        AgentCall::ReconcileDevelopment { request, input, test, skills, cancel_pending } => session
            .call(move |core, actor| {
                core.reconcile_configured_submission(actor, &request, input, Some((test, skills)), cancel_pending)
            })
            .await
            .map(Response::AgentSubmission),
        AgentCall::Input {
            request,
            job,
            input,
        } => session
            .send_agent_input(request, job, input)
            .await
            .map(Response::AgentInput),
        AgentCall::SetPermissions {
            request,
            job,
            permissions,
        } => session
            .set_agent_permissions(request, job, permissions)
            .await
            .map(Response::AgentPermissions),
        AgentCall::Status { job } => session.agent_status(job).await.map(Response::AgentStatus),
        AgentCall::RunningJobs { job } => session
            .call(move |core, actor| core.running_jobs(actor, job.as_ref())).await.map(Response::RunningJobs),
        AgentCall::WorkActivityHead { job } => session
            .call(move |core, actor| core.work_activity_head(actor, &job)).await.map(Response::WorkActivityHead),
        AgentCall::WorkActivityExpiry { jobs } => session
            .call(move |core, actor| core.work_activity_expiry(actor, &jobs))
            .await.map(Response::WorkActivityExpiry),
        AgentCall::WorkActivityPage { job, after, through } => session
            .call(move |core, actor| core.work_activity_page(actor, &job, after, through))
            .await.map(Response::WorkActivityPage),
        AgentCall::Result { job } => session.agent_result(job).await.map(Response::AgentResult),
        AgentCall::Cancel { request, job } if job.0.starts_with("agent-") => {
            session.cancel(request, job).await.map(Response::Accepted)
        }
        AgentCall::Cancel { .. } => Err(Error::NotFound),
        call @ (AgentCall::CommonEvents { .. } | AgentCall::Events { .. }) => {
            let common = matches!(call, AgentCall::CommonEvents { .. });
            let (AgentCall::CommonEvents { job, after } | AgentCall::Events { job, after }) = call else {
                unreachable!();
            };
            let mut events = session.agent_events(job.clone(), after).require_full_replay(durable_replay);
            loop {
                let response = match events.next().await {
                    Ok(Some(progress)) if common => Response::CommonAgentProgress(
                        crate::CommonAgentProgress {
                            cursor: progress.cursor,
                            event: crate::CommonAgentEvent::from_agent(progress.event.clone()),
                            original: progress.event,
                        }
                    ),
                    Ok(Some(progress)) => Response::AgentProgress(progress),
                    Ok(None) => break Ok(Response::End),
                    Err(Error::CursorExpired) if durable_replay => break session.agent_status(job).await
                        .map(|status| Response::CursorExpired(super::ReplaySnapshot::Agent(status))),
                    Err(error) => break Err(error),
                };
                send(writer, response).await?;
            }
        }
    };
    Ok(response)
}

pub(super) struct OwnerKey(String);

impl OwnerKey {
    pub(super) fn generate() -> io::Result<Self> {
        use std::fmt::Write;
        let mut bytes = [0_u8; 32];
        use rand::RngCore;
        rand::rngs::OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(io::Error::other)?;
        let mut key = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            write!(&mut key, "{byte:02x}").expect("write to string");
        }
        Ok(Self(key))
    }

    pub(super) fn expose(&self) -> &str {
        &self.0
    }

    pub(super) fn matches(&self, candidate: &str) -> bool {
        candidate.len() == self.0.len()
            && candidate
                .bytes()
                .zip(self.0.bytes())
                .fold(0, |diff, (a, b)| diff | (a ^ b))
                == 0
    }
}

#[cfg(test)]
mod writing_tests {
    use super::*;
    use fuzukue_server_protocol::{negotiation::WritingCapabilities, PdfRevision};
    use serde_json::json;

    #[tokio::test]
    async fn writing_calls_reach_typed_stubs_without_accessing_files() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let session = CommandSession::new(crate::ToryoCore::open(home.path())?, "fixture".into());
        let build = PdfRevision::from_build(b"pdf", b"sync");
        let both = WritingCapabilities { synctex_navigation: true, citations: true, ..Default::default() };
        for frame in [
            json!({"op":"locate_pdf","workspace":"w","relative_path":"a.pdf",
                "page":0,"x":0.5,"y":0.25,"pdf_revision":build}),
            json!({"op":"locate_source_in_pdf","workspace":"w","relative_path":"a.pdf",
                "file":"a.tex","line":1,"column":2,"pdf_revision":build}),
            json!({"op":"search_citations","workspace":"w","relative_path":"a.tex",
                "query":"a","limit":4}),
            json!({"op":"check_citations","workspace":"w","relative_path":"a.tex"}),
            json!({"op":"list_citation_literature","workspace":"w","relative_path":"a.tex","key":"a","bib_file":"x.bib","offset":0}),
            json!({"op":"list_citation_locations","workspace":"w","relative_path":"a.tex","key":"a","offset":0}),
        ] {
            let call: AgentCall = serde_json::from_value(frame.clone())?;
            assert_eq!(serde_json::to_value(&call)?, frame);
            let implemented = match call {
                AgentCall::LocatePdf { .. } | AgentCall::LocateSourceInPdf { .. } => WritingCapabilities::IMPLEMENTED.synctex_navigation,
                AgentCall::SearchCitations { .. } | AgentCall::CheckCitations { .. } => WritingCapabilities::IMPLEMENTED.citations,
                AgentCall::ListCitationLiterature { .. } => WritingCapabilities::IMPLEMENTED.citation_literature,
                AgentCall::ListCitationLocations { .. } => WritingCapabilities::IMPLEMENTED.citation_locations,
                _ => unreachable!(),
            };
            let writing = if implemented { WritingCapabilities::default() } else { both };
            let reply = serve(&mut tokio::io::sink(), &session, call, false, writing).await?;
            assert_eq!(reply, Err(Error::NotImplemented));
        }
        Ok(())
    }
}
