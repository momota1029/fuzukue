//! State shared by the opt-in Toryo delegation route.
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use toryo_core::{AgentRequest, JobId, RequestId};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Backend {
    Existing,
    Toryo,
}

pub(super) fn backend(value: Option<&str>) -> Result<Backend> {
    match value {
        None | Some("") => Ok(Backend::Existing),
        Some("toryo") => Ok(Backend::Toryo),
        Some(_) => anyhow::bail!("Unsupported delegation backend selector"),
    }
}

/// Durable submission identity. Credentials and the scoped MCP endpoint stay in memory.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Submission {
    pub delegate: String,
    pub socket: PathBuf,
    pub request_id: RequestId,
    pub input: AgentRequest,
    pub job: Option<JobId>,
    #[serde(default)]
    finished: bool,
}

fn path(dir: &Path, delegate: &str) -> PathBuf {
    let digest = Sha256::digest(delegate.as_bytes());
    dir.join("toryo-delegates").join(format!("{digest:x}.json"))
}

pub(super) fn load(dir: &Path, delegate: &str) -> Result<Option<Submission>> {
    let path = path(dir, delegate);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let record: Submission = serde_json::from_slice(&bytes).context("Invalid Toryo submission record")?;
    ensure!(record.delegate == delegate, "Toryo submission belongs to a different delegation");
    Ok(Some(record))
}

pub(super) fn save(dir: &Path, record: &Submission) -> Result<()> {
    write_record(&path(dir, &record.delegate), record)
}

fn cancel_path(dir: &Path, delegate: &str) -> PathBuf {
    path(dir, delegate).with_extension("cancel")
}

pub(super) fn request_cancel(dir: &Path, delegate: &str) -> Result<()> {
    write_record(&cancel_path(dir, delegate), &delegate)
}

fn cancel_requested(dir: &Path, delegate: &str) -> Result<bool> {
    Ok(cancel_path(dir, delegate).try_exists()?)
}

fn clear_cancel(dir: &Path, delegate: &str) -> Result<()> {
    match std::fs::remove_file(cancel_path(dir, delegate)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn pending(dir: &Path, delegate: &str) -> Result<bool> {
    Ok(load(dir, delegate)?.is_some_and(|record| !record.finished))
}

fn write_record(path: &Path, record: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("Missing Toryo record directory")?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, record)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    #[cfg(unix)]
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use toryo_core::{AgentAdapter, AgentPermissions, Mode, SnapshotId, WorkspaceId};

    #[test]
    fn selector_defaults_to_existing_and_rejects_unknown_values() {
        assert_eq!(backend(None).unwrap(), Backend::Existing);
        assert_eq!(backend(Some("toryo")).unwrap(), Backend::Toryo);
        assert!(backend(Some("unknown")).is_err());
    }

    #[test]
    fn association_keeps_submission_identity_across_updates() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = Submission {
            delegate: "delegate:fixture".into(),
            socket: "/run/user/1000/toryo.sock".into(),
            request_id: RequestId("stable-submit".into()),
            input: AgentRequest {
                workspace: WorkspaceId("workspace".into()),
                snapshot: SnapshotId("snapshot".into()),
                adapter: AgentAdapter::Codex,
                model: "model".into(),
                instruction: "inspect".into(),
                commit_message: None,
                todo_title: None,
                attachments: Vec::new(),
                developer_instructions: None,
                effort: None,
                mcp_tools: None,
                mcp_auto_approve: Vec::new(),
                plan: false,
                codex_approval: None,
                claude_prompts: false,
                claude_manual: false,
                fast: false,
                permissions: AgentPermissions { mode: Mode::ReadOnly, allow_network: false },
            },
            job: None,
            finished: false,
        };
        save(dir.path(), &record).unwrap();
        assert_eq!(load(dir.path(), &record.delegate).unwrap(), Some(record.clone()));
        record.job = Some(JobId("agent-1".into()));
        save(dir.path(), &record).unwrap();
        assert_eq!(load(dir.path(), &record.delegate).unwrap(), Some(record));
    }
}

#[cfg(all(test, target_os = "linux"))]
const OWNER_KEY_ENV: &str = "FUZUKUE_TORYO_OWNER_KEY";
#[cfg(target_os = "linux")]
struct Config {
    endpoint: toryo_core::client::Endpoint,
    socket: PathBuf,
    owner: String,
    workspace: toryo_core::WorkspaceId,
}

#[cfg(target_os = "linux")]
impl Config {
    fn from_env() -> Result<Self> {
        let socket = PathBuf::from(std::env::var_os("FUZUKUE_TORYO_SOCKET").context("FUZUKUE_TORYO_SOCKET is required")?);
        ensure!(socket.is_absolute(), "Toryo socket must be an absolute path");
        let owner = crate::toryo_key::get().map(str::to_owned);
        #[cfg(test)]
        let owner = owner.or_else(|| std::env::var(OWNER_KEY_ENV).ok());
        let owner = owner.context("Toryo owner key is required")?;
        let workspace = std::env::var("FUZUKUE_TORYO_WORKSPACE").context("FUZUKUE_TORYO_WORKSPACE is required")?;
        ensure!(!owner.is_empty() && !workspace.is_empty(), "Toryo owner key and workspace are required");
        Ok(Self {
            endpoint: toryo_core::client::Endpoint::Unix(socket.clone()),
            socket,
            owner,
            workspace: toryo_core::WorkspaceId(workspace),
        })
    }
}

#[cfg(target_os = "linux")]
async fn send_input(config: &Config, job: &JobId, id: RequestId, input: toryo_core::AgentInput) -> Result<()> {
    use toryo_core::local::{AgentCall, Response};
    let call = AgentCall::Input { request: id, job: job.clone(), input };
    let response = match config.endpoint.agent_call(&config.owner, call.clone()).await {
        Ok(response) => response,
        Err(_) => config.endpoint.agent_call(&config.owner, call).await
            .context("Toryo input delivery was not confirmed")?,
    };
    match response {
        Response::AgentInput(_) => Ok(()),
        _ => anyhow::bail!("Toryo returned an unexpected input receipt"),
    }
}

#[cfg(target_os = "linux")]
async fn cancel(config: &Config, job: &JobId, delegate: &str) -> Result<toryo_core::JobEnd> {
    use toryo_core::local::{AgentCall, Response};
    let call = AgentCall::Cancel {
        request: RequestId(format!("{delegate}:cancel")),
        job: job.clone(),
    };
    let response = match config.endpoint.agent_call(&config.owner, call.clone()).await {
        Ok(response) => response,
        Err(_) => config.endpoint.agent_call(&config.owner, call).await
            .context("Toryo cancellation was not confirmed")?,
    };
    ensure!(matches!(response, Response::Accepted(_)), "Toryo did not accept cancellation");
    Ok(terminal_result(config, job).await?.job.end)
}

#[cfg(target_os = "linux")]
async fn terminal_result(config: &Config, job: &JobId) -> Result<toryo_core::AgentResult> {
    use toryo_core::local::{AgentCall, Response};
    match config.endpoint.agent_call(&config.owner, AgentCall::Result { job: job.clone() }).await? {
        Response::AgentResult(result) => Ok(result),
        _ => anyhow::bail!("Toryo did not confirm a terminal result"),
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug)]
struct CompletedBeforeCancel;

#[cfg(target_os = "linux")]
impl std::fmt::Display for CompletedBeforeCancel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Toryo completed with Exit(0) before cancellation; the report will be recovered")
    }
}

#[cfg(target_os = "linux")]
impl std::error::Error for CompletedBeforeCancel {}

#[derive(Debug)]
pub(super) struct CancelUnconfirmed(pub Option<String>);

impl std::fmt::Display for CancelUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Toryo cancellation was not confirmed")?;
        if let Some(detail) = &self.0 { write!(f, ": {detail}")?; }
        Ok(())
    }
}
impl std::error::Error for CancelUnconfirmed {}

#[cfg(target_os = "linux")]
async fn prepare(
    config: &Config,
    state_dir: &Path,
    cwd: &Path,
    delegate: &str,
    model: String,
    effort: Option<String>,
    approval: toryo_core::CodexApproval,
    prompt: String,
    instructions: String,
    tools: Vec<String>,
) -> Result<Submission> {
    use toryo_core::local::{Request, Response};
    use toryo_core::{AgentAdapter, AgentPermissions, Mode, WorkspaceState};

    let response = config.endpoint.owner_call(&config.owner, Request::GetWorkspace {
        workspace: config.workspace.clone(),
    }).await?;
    let Response::WorkspaceInfo(workspace) = response else {
        anyhow::bail!("Toryo did not return workspace information");
    };
    ensure!(std::fs::canonicalize(&workspace.root)? == std::fs::canonicalize(cwd)?,
        "Toryo workspace does not match the delegated checkout");
    ensure!(workspace.state == WorkspaceState::Open, "Toryo workspace must be open");
    ensure!(!workspace.settings.allow_network, "Toryo workspace network access is unsupported");
    let expected = |snapshot| AgentRequest {
        workspace: config.workspace.clone(),
        snapshot,
        adapter: AgentAdapter::Codex,
        model: model.clone(),
        instruction: prompt.clone(),
        commit_message: None,
        todo_title: None,
        attachments: Vec::new(),
        developer_instructions: Some(instructions.clone()),
        effort: effort.clone(),
        mcp_tools: Some(tools.clone()),
        mcp_auto_approve: crate::mcp::codex_tool_policy(Some(&tools)).as_object().into_iter().flat_map(|policy| policy.iter())
            .filter(|(name, value)| tools.contains(name) && value["approval_mode"] == "approve")
            .map(|(name, _)| name.clone()).collect(),
        plan: true,
        codex_approval: Some(approval),
        claude_prompts: false,
        claude_manual: false,
        fast: false,
        permissions: AgentPermissions { mode: Mode::ReadOnly, allow_network: false },
    };

    let Response::Version(version) = config.endpoint.owner_call(&config.owner, Request::ObserveWorkspace {
        workspace: config.workspace.clone(),
    }).await? else {
        anyhow::bail!("Toryo did not return a workspace snapshot");
    };
    let record = Submission {
        delegate: delegate.into(),
        socket: config.socket.clone(),
        request_id: RequestId(format!("{delegate}:submit")),
        input: expected(version.id),
        job: None,
        finished: false,
    };
    save(state_dir, &record)?;
    Ok(record)
}

#[cfg(target_os = "linux")]
async fn reconcile(config: &Config, record: &Submission, cancel_pending: bool) -> Result<Option<JobId>> {
    use toryo_core::local::{AgentCall, Response};
    ensure!(record.socket == config.socket, "The original Toryo server is unavailable");
    let call = AgentCall::ReconcileSubmission {
        request: record.request_id.clone(), input: record.input.clone(), cancel_pending,
    };
    match config.endpoint.agent_call(&config.owner, call).await? {
        Response::AgentSubmission(receipt) => Ok(receipt.map(|receipt| receipt.accepted.id)),
        _ => anyhow::bail!("Toryo returned an unexpected reconciliation response"),
    }
}

#[cfg(target_os = "linux")]
fn associate(dir: &Path, record: &mut Submission, job: JobId) {
    record.job = Some(job);
    if let Err(error) = save(dir, record) {
        tracing::warn!(delegate = %record.delegate, %error, "Could not save the Toryo job ID; the request ID is still available");
    }
}

#[cfg(target_os = "linux")]
fn finish(dir: &Path, record: &mut Submission) -> Result<()> {
    record.finished = true;
    if let Err(error) = save(dir, record) {
        record.finished = false;
        return Err(error);
    }
    if let Err(error) = clear_cancel(dir, &record.delegate) {
        tracing::debug!(delegate = %record.delegate, %error, "Could not remove resolved Toryo cancellation intent");
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn mark_reported(dir: &Path, delegate: &str) -> Result<()> {
    if let Some(mut record) = load(dir, delegate)? {
        finish(dir, &mut record)?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
async fn cancel_submission(config: &Config, dir: &Path, record: &mut Submission) -> Result<()> {
    if record.finished {
        return clear_cancel(dir, &record.delegate);
    }
    ensure!(record.socket == config.socket, "The original Toryo server is unavailable");
    if record.job.is_none() {
        if let Some(job) = reconcile(config, record, true).await? {
            associate(dir, record, job);
        }
    }
    let end = match &record.job {
        Some(job) => Some(cancel(config, job, &record.delegate).await?),
        None => None,
    };
    if end == Some(toryo_core::JobEnd::Exit(0)) {
        return Err(CompletedBeforeCancel.into());
    }
    finish(dir, record)?;
    match end {
        None | Some(toryo_core::JobEnd::Cancelled) => Ok(()),
        Some(end) => anyhow::bail!("Toryo completed with {end:?} before cancellation"),
    }
}

#[cfg(target_os = "linux")]
pub(super) async fn recover_cancellations(app: &super::App) {
    let Ok(config) = Config::from_env() else { return };
    let dir = &app.state_dir;
    let Ok(entries) = std::fs::read_dir(dir.join("toryo-delegates")) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("cancel") {
            continue;
        }
        let result = (|| -> Result<_> {
            let delegate: String = serde_json::from_slice(&std::fs::read(&path)?)?;
            ensure!(path == cancel_path(dir, &delegate), "Invalid Toryo cancellation record");
            if app.delegates.running.lock().unwrap().contains_key(&delegate) {
                return Ok(None);
            }
            if let Some(record) = load(dir, &delegate)?.filter(|record| !record.finished) {
                return Ok(Some(record));
            }
            clear_cancel(dir, &delegate)?;
            Ok(None)
        })();
        match result {
            Ok(Some(mut record)) => {
                let result = tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    cancel_submission(&config, dir, &mut record),
                ).await;
                match result {
                    Ok(result) if record.finished => report_recovered_cancellation(app, &record.delegate, result),
                    Ok(Err(error)) if error.is::<CompletedBeforeCancel>() => {
                        if let Err(error) = app.drain.replay_toryo(dir, &record.delegate)
                            .and_then(|()| clear_cancel(dir, &record.delegate))
                        {
                            tracing::debug!(delegate = %record.delegate, %error, "Toryo report recovery");
                        }
                    }
                    Ok(Err(error)) => tracing::debug!(delegate = %record.delegate, %error, "Toryo cancellation recovery"),
                    _ => {}
                }
            }
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, "Could not read Toryo cancellation intent"),
        }
    }
}

#[cfg(target_os = "linux")]
fn report_recovered_cancellation(app: &super::App, delegate: &str, result: Result<()>) {
    let Ok(records) = app.drain.records(&app.state_dir) else { return };
    let Some(record) = records.into_iter().find(|record| record.id == delegate) else { return };
    let text = match result {
        Ok(()) => format!("Toryo confirmed cancellation for {delegate}."),
        Err(error) => format!("Toryo cancellation for {delegate}: {error}"),
    };
    app.hub.publish(fuzukue_proto::ServerEvent::LocalNotice {
        session: record.session.clone(), item: crate::mail::session_key(), text, localized: None,
    });
    app.drain.finish(&app.state_dir, &record.session, delegate, None);
}

#[cfg(target_os = "linux")]
async fn submit(
    config: &Config,
    state_dir: &Path,
    record: &mut Submission,
    connection: toryo_core::AgentMcpConnection,
    stop: &crate::cancellation::Cancellation,
    restoring: bool,
    can_resubmit: bool,
    report_uncertain: impl FnOnce() + Send,
) -> Result<JobId> {
    use toryo_core::local::{AgentCall, Response};
    let mut lookup = restoring;
    let mut attempted = false;
    let mut report_uncertain = Some(report_uncertain);
    loop {
        if stop.check().is_err() || cancel_requested(state_dir, &record.delegate)? {
            request_cancel(state_dir, &record.delegate)?;
            cancel_submission(config, state_dir, record).await?;
            return Err(crate::cancellation::Cancelled.into());
        }
        if let Some(job) = &record.job {
            return Ok(job.clone());
        }
        if lookup {
            let result = tokio::select! {
                _ = stop.cancelled() => continue,
                result = reconcile(config, record, false) => result,
            };
            match result {
                Ok(Some(job)) => {
                    associate(state_dir, record, job);
                    continue;
                }
                Ok(None) if !can_resubmit => {
                    // A delayed original submit might still be in flight.
                    request_cancel(state_dir, &record.delegate)?;
                    cancel_submission(config, state_dir, record).await?;
                    anyhow::bail!("The saved Toryo assignment can no longer be submitted with its original permissions and tools");
                }
                Ok(None) => lookup = false,
                Err(error) if matches!(error.downcast_ref::<toryo_core::Error>(),
                    Some(toryo_core::Error::RequestExpired | toryo_core::Error::RequestConflict)) => {
                    return Err(error.context("Toryo submission is still unconfirmed"));
                }
                Err(_) => {}
            }
        }
        if !lookup {
            let call = AgentCall::SubmitScoped {
                request: record.request_id.clone(), input: record.input.clone(), connection: connection.clone(),
            };
            let result = tokio::select! {
                _ = stop.cancelled() => continue,
                result = config.endpoint.agent_call(&config.owner, call) => result,
            };
            match result {
                Ok(Response::Accepted(receipt)) => {
                    associate(state_dir, record, receipt.accepted.id);
                    continue;
                }
                Err(error) if !attempted && !restoring
                    && error.downcast_ref::<toryo_core::Error>().is_some_and(|error| !matches!(error, toryo_core::Error::Unavailable)) => {
                    finish(state_dir, record)?;
                    return Err(error);
                }
                _ if !attempted && !restoring => {
                    attempted = true;
                    continue;
                }
                _ => lookup = true,
            }
        }
        if let Some(report) = report_uncertain.take() {
            report();
        }
        tokio::select! {
            _ = stop.cancelled() => {}
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
        }
    }
}

#[cfg(target_os = "linux")]
struct CancelOnDrop<'a> {
    dir: &'a Path,
    delegate: &'a str,
    armed: bool,
}

#[cfg(target_os = "linux")]
impl Drop for CancelOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            if let Err(error) = request_cancel(self.dir, self.delegate) {
                tracing::warn!(delegate = self.delegate, %error, "Could not save Toryo cancellation intent");
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) async fn run(
    app: &std::sync::Arc<super::App>,
    cwd: &Path,
    session: &str,
    delegate: &str,
    settings: fuzukue_proto::ChatSettings,
    approval: toryo_core::CodexApproval,
    prompt: &str,
    steering: &mut super::JobInput,
    launch: &super::WorkerLaunch,
    metadata: &mut crate::agent_usage::RunMetadata,
    on_model: impl Fn(&crate::agent_usage::RunMetadata) + Send,
    reconciling: &std::sync::atomic::AtomicBool,
    terminal_result_received: &mut bool,
) -> Result<String> {
    use fuzukue_proto::{Actor, PermissionMode, ServerEvent};
    use toryo_core::local::{AgentCall, Response};
    use toryo_core::{AgentEvent, AgentInput, JobEnd};

    ensure!(settings.permission_mode == PermissionMode::Plan, "Toryo currently supports plan-only assignments");
    let url = launch.mcp_url.clone().context("Toryo requires the job-scoped MCP server")?;
    ensure!(!launch.tools.is_empty() && !launch.key.is_empty(), "Toryo requires scoped worker tools");
    let config = Config::from_env()?;
    let dir = &app.state_dir;
    let stop = steering.cancellation();
    let saved = load(dir, delegate)?;
    let restoring = saved.is_some();
    let mut record = if let Some(record) = saved {
        ensure!(!record.finished, "This Toryo submission already reached a terminal state");
        ensure!(record.socket == config.socket, "The original Toryo server is unavailable");
        record
    } else {
        stop.check()?;
        let model = settings.model.clone().context("Toryo requires an explicit Codex model")?;
        prepare(&config, dir, cwd, delegate, model, settings.effort.clone(), approval,
            prompt.into(), launch.instructions.clone(), launch.tools.clone()).await?
    };
    let can_resubmit = record.input.codex_approval == Some(approval)
        && settings.model.as_ref() == Some(&record.input.model) && record.input.effort == settings.effort
        && record.input.workspace == config.workspace
        && record.input.mcp_tools.as_ref() == Some(&launch.tools);
    let connection = toryo_core::AgentMcpConnection { url, bearer: launch.key.clone() };
    let job = submit(&config, dir, &mut record, connection, &stop, restoring, can_resubmit, || {
        reconciling.store(true, std::sync::atomic::Ordering::Release);
        app.hub.publish(ServerEvent::LocalNotice {
            session: session.into(), item: crate::mail::session_key(),
            text: format!("Toryo submission for {delegate} is unconfirmed. Reconciliation will retry with the saved request ID."),
            localized: None,
        });
    }).await;
    reconciling.store(false, std::sync::atomic::Ordering::Release);
    let job = job?;
    let mut cancel_guard = CancelOnDrop { dir, delegate, armed: true };
    let replay_status = if restoring {
        match config.endpoint.agent_call(&config.owner, AgentCall::Status { job: job.clone() }).await {
            Ok(Response::AgentStatus(status)) => Some(status),
            _ => None,
        }
    } else {
        None
    };
    if replay_status.as_ref().is_some_and(|status| status.job.state.is_terminal()) {
        cancel_guard.armed = false;
    }
    let actor = Actor::Codex { thread_id: job.0.clone(), parent_tool_use: Some(delegate.into()) };
    let mut cursor = None;
    let mut answer = String::new();
    let mut streamed = std::collections::BTreeSet::new();
    let (reply_tx, mut replies) = tokio::sync::mpsc::unbounded_channel::<Result<(RequestId, AgentInput)>>();
    let mut failures = 0;
    loop {
        let events = config.endpoint.agent_call(&config.owner, AgentCall::Events { job: job.clone(), after: cursor });
        tokio::select! {
            _ = stop.cancelled() => {
                request_cancel(dir, delegate)?;
                cancel_guard.armed = false;
                cancel_submission(&config, dir, &mut record).await?;
                return Err(crate::cancellation::Cancelled.into());
            }
            Some(text) = steering.recv() => {
                let id = RequestId(format!("{delegate}:input:{}", crate::mail::session_key()));
                send_input(&config, &job, id, AgentInput::Instruction { text }).await?;
            }
            Some(reply) = replies.recv() => {
                let (id, input) = reply?;
                send_input(&config, &job, id, input).await?;
            }
            response = events => {
                let response = match response {
                    Ok(response) => { failures = 0; response }
                    Err(error) => {
                        failures += 1;
                        if error.to_string().contains("Timed out waiting for Toryo") { failures = 0; }
                        if failures >= 3 { return Err(error.context("Toryo progress was interrupted; cancellation will be requested")); }
                        continue;
                    }
                };
                let terminal = match response {
                    Response::End => true,
                    Response::AgentProgress(progress) => {
                        cursor = Some(progress.cursor);
                        let mut finished = false;
                        match progress.event {
                            AgentEvent::CommandStarted { .. } => answer.clear(),
                            AgentEvent::Native { method, details, .. } => {
                                let item = details["itemId"].as_str()
                                    .or_else(|| details["item"]["id"].as_str()).unwrap_or("progress");
                                let item_id = format!("{delegate}:toryo:{item}");
                                if matches!(method.as_str(), "item/agentMessage/delta" | "item/plan/delta") {
                                    if let Some(text) = details["delta"].as_str() {
                                        streamed.insert(item_id.clone());
                                        answer.push_str(text);
                                        app.hub.publish(ServerEvent::TextDelta {
                                            session: session.into(), item: item_id, actor: actor.clone(), text: text.into(),
                                        });
                                    }
                                } else if method == "item/completed"
                                    && matches!(details["item"]["type"].as_str(), Some("agentMessage" | "plan"))
                                {
                                    if let Some(text) = details["item"]["text"].as_str().filter(|text| !text.is_empty()) {
                                        answer = text.into();
                                        if !streamed.contains(&item_id) {
                                            app.hub.publish(ServerEvent::TextDelta {
                                                session: session.into(), item: item_id, actor: actor.clone(), text: text.into(),
                                            });
                                        }
                                    }
                                } else if method == "item/started" {
                                    let item = &details["item"];
                                    let name = match item["type"].as_str() {
                                        Some("commandExecution") => Some("exec".to_owned()),
                                        Some("mcpToolCall") => Some(format!("{}.{}", item["server"].as_str().unwrap_or("?"), item["tool"].as_str().unwrap_or("?"))),
                                        _ => None,
                                    };
                                    if let Some(name) = name {
                                        app.hub.publish(ServerEvent::ToolCall {
                                            session: session.into(), item: item_id, actor: actor.clone(), name,
                                            input: if item["type"] == "commandExecution" { serde_json::json!({"command":item["command"]}) } else { item["arguments"].clone() },
                                        });
                                    }
                                } else if method == "item/completed" && matches!(details["item"]["type"].as_str(), Some("commandExecution" | "mcpToolCall")) {
                                    let item = &details["item"];
                                    let ok = if item["type"] == "commandExecution" { item["exitCode"].as_i64() == Some(0) } else { item["status"] != "failed" && item["error"].is_null() };
                                    app.hub.publish(ServerEvent::ToolResult {
                                        session: session.into(), item: item_id, ok,
                                        output: item["aggregatedOutput"].as_str().unwrap_or("").chars().take(4000).collect(),
                                        images: Vec::new(),
                                    });
                                }
                            }
                            AgentEvent::Question { question } => {
                                // Report replay also sees questions the worker already resolved.
                                if replay_status.as_ref().is_some_and(|status|
                                    progress.cursor.0 <= status.cursor.0
                                        && !status.questions.iter().any(|open| open.id == question.id))
                                {
                                    continue;
                                }
                                if question.method == "item/tool/requestUserInput" {
                                    let app = app.clone();
                                    let session = session.to_owned();
                                    let delegate = delegate.to_owned();
                                    let tx = reply_tx.clone();
                                    tokio::spawn(async move {
                                        let result = async {
                                            let mut answers = std::collections::BTreeMap::new();
                                            let questions = question.details["questions"].as_array().context("Invalid Toryo question")?;
                                            for item in questions {
                                                let id = item["id"].as_str().context("Toryo question omitted its ID")?;
                                                let text = item["question"].as_str().context("Toryo question omitted its text")?;
                                                let details = if item["options"].is_array() {
                                                    format!("{text}\n\nOptions: {}", item["options"])
                                                } else { text.to_owned() };
                                                let answer = super::ask(&app, &session, &delegate, details).await?;
                                                answers.insert(id.to_owned(), vec![answer]);
                                            }
                                            let id = RequestId(format!("{delegate}:answer:{}", question.id.0));
                                            Ok((id, AgentInput::Answer { question: question.id, answers }))
                                        }.await;
                                        let _ = tx.send(result);
                                    });
                                } else if question.method == "item/commandExecution/requestApproval" || question.method == "item/fileChange/requestApproval" {
                                    let id = RequestId(format!("{delegate}:decline:{}", question.id.0));
                                    send_input(&config, &job, id, AgentInput::Approval { question: question.id, approve: false }).await?;
                                }
                            }
                            AgentEvent::State { state, .. } => finished = state.is_terminal(),
                            _ => {}
                        }
                        finished
                    }
                    _ => anyhow::bail!("Toryo returned an unexpected progress response"),
                };
                if terminal {
                    // The job has stopped. A lost result reply leaves the
                    // assignment available for replay without requesting cancellation.
                    cancel_guard.armed = false;
                    reconciling.store(true, std::sync::atomic::Ordering::Release);
                    let result = loop {
                        match terminal_result(&config, &job).await {
                            Ok(result) => break result,
                            Err(error) if error.downcast_ref::<toryo_core::Error>()
                                .is_some_and(|error| !matches!(error, toryo_core::Error::Unavailable)) => {
                                return Err(error.context("Toryo terminal result is unavailable"));
                            }
                            Err(error) => tracing::debug!(%delegate, %error, "Retrying Toryo terminal result"),
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    };
                    reconciling.store(false, std::sync::atomic::Ordering::Release);
                    *terminal_result_received = true;
                    if let Some(last) = result.commands.last() {
                        metadata.model = last.effective.model.clone();
                        // Toryo does not yet report an independently confirmed effort.
                        metadata.effort = None;
                        on_model(metadata);
                    }
                    match result.job.end {
                        JobEnd::Exit(0) => {
                            ensure!(!answer.trim().is_empty(), "Toryo worker returned no final report");
                            return Ok(answer);
                        }
                        JobEnd::Cancelled => return Err(crate::cancellation::Cancelled.into()),
                        other => anyhow::bail!("Toryo worker ended: {other:?}"),
                    }
                }
            }
        }
    }
}

/// Check support without submitting a job. Errors are safe to use as routing reasons.
#[cfg(target_os = "linux")]
pub(super) async fn preflight(cwd: &Path, settings: &fuzukue_proto::ChatSettings, launch: &super::WorkerLaunch) -> std::result::Result<(), &'static str> {
    use toryo_core::local::{AgentCall, Request, Response};
    use toryo_core::{Mode, WorkspaceState};
    let config = Config::from_env().map_err(|_| "Toryo の接続設定が不足している")?;
    let url = launch.mcp_url.as_ref().and_then(|value| url::Url::parse(value).ok())
        .ok_or("作業役の MCP 接続を使えない")?;
    let loopback = url.host_str().and_then(|host| host.parse::<std::net::IpAddr>().ok())
        .is_some_and(|ip| ip.is_loopback());
    let unique: std::collections::BTreeSet<_> = launch.tools.iter().collect();
    if url.scheme() != "http" || !loopback || !url.username().is_empty() || url.password().is_some()
        || url.fragment().is_some() || launch.key.is_empty() || launch.key.bytes().any(|c| c.is_ascii_control())
        || launch.tools.is_empty() || unique.len() != launch.tools.len()
        || launch.tools.iter().any(|name| name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
    {
        return Err("作業役の MCP 接続またはツール設定は Toryo の対象外");
    }
    let workspace = config.endpoint.owner_call(&config.owner, Request::GetWorkspace {
        workspace: config.workspace.clone(),
    }).await.map_err(|_| "Toryo ワークスペースに接続できない")?;
    let Response::WorkspaceInfo(workspace) = workspace else { return Err("Toryo ワークスペースを確認できない") };
    if workspace.state != WorkspaceState::Open || workspace.settings.allow_network
        || std::fs::canonicalize(&workspace.root).ok() != std::fs::canonicalize(cwd).ok()
        || std::fs::canonicalize(cwd).is_err()
    {
        return Err("Toryo ワークスペースの場所または設定が一致しない");
    }
    let policy = config.endpoint.owner_call(&config.owner, Request::WorkspaceExecution {
        workspace: config.workspace.clone(), mode: Mode::ReadOnly,
    }).await.map_err(|_| "Toryo の実行条件を確認できない")?;
    let Response::WorkspaceExecution(policy) = policy else { return Err("Toryo の実行条件を確認できない") };
    if policy.policy.unavailable.is_some() || policy.approval_required && !policy.approved {
        return Err("Toryo の分離条件が利用不可または未承認");
    }
    match config.endpoint.owner_call(&config.owner, Request::ObserveWorkspace {
        workspace: config.workspace.clone(),
    }).await {
        Ok(Response::Version(_)) => {}
        _ => return Err("Toryo のワークスペースを観測できない"),
    }
    let Some(model) = settings.model.clone() else { return Err("Codex モデルが未指定") };
    match config.endpoint.agent_call(&config.owner, AgentCall::CheckSettings {
        model, effort: settings.effort.clone(), fast: false,
    }).await {
        Ok(Response::AgentModel(_)) => Ok(()),
        Err(error) if matches!(error.downcast_ref::<toryo_core::Error>(), Some(toryo_core::Error::AgentSettings(_))) =>
            Err("指定されたモデルまたは effort を Toryo で利用できない"),
        _ => Err("Toryo のモデル設定を確認できない"),
    }
}
