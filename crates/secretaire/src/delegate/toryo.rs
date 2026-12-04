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
    let path = path(dir, &record.delegate);
    let parent = path.parent().context("Missing Toryo record directory")?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(&mut file, record)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(&path)?;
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
                developer_instructions: None,
                effort: None,
                mcp_tools: None,
                mcp_auto_approve: Vec::new(),
                plan: false,
                fast: false,
                permissions: AgentPermissions { mode: Mode::ReadOnly, allow_network: false },
            },
            job: None,
        };
        save(dir.path(), &record).unwrap();
        assert_eq!(load(dir.path(), &record.delegate).unwrap(), Some(record.clone()));
        record.job = Some(JobId("agent-1".into()));
        save(dir.path(), &record).unwrap();
        assert_eq!(load(dir.path(), &record.delegate).unwrap(), Some(record));
    }
}

#[cfg(target_os = "linux")]
const OWNER_KEY_ENV: &str = "FUZUKUE_TORYO_OWNER_KEY";

#[cfg(target_os = "linux")]
static OWNER_KEY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Run before the server starts threads or child processes.
#[cfg(target_os = "linux")]
pub(crate) fn take_owner_key() {
    OWNER_KEY.get_or_init(|| {
        let key = std::env::var(OWNER_KEY_ENV).ok();
        std::env::remove_var(OWNER_KEY_ENV);
        key
    });
}

#[cfg(target_os = "linux")]
#[derive(Clone)]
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
        let owner = OWNER_KEY.get().cloned().flatten();
        #[cfg(test)]
        let owner = owner.or_else(|| std::env::var(OWNER_KEY_ENV).ok());
        let owner = owner.context("FUZUKUE_TORYO_OWNER_KEY is required")?;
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
async fn cancel(config: &Config, job: &JobId, delegate: &str) -> Result<()> {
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
    match config.endpoint.agent_call(&config.owner, AgentCall::Result { job: job.clone() }).await? {
        Response::AgentResult(result) if result.job.end == toryo_core::JobEnd::Cancelled => Ok(()),
        Response::AgentResult(result) => anyhow::bail!("Toryo ended with {:?}, not a confirmed cancellation", result.job.end),
        _ => anyhow::bail!("Toryo did not confirm a terminal result"),
    }
}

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
        developer_instructions: Some(instructions.clone()),
        effort: effort.clone(),
        mcp_tools: Some(tools.clone()),
        mcp_auto_approve: crate::mcp::codex_tool_policy(Some(&tools)).as_object().into_iter().flat_map(|policy| policy.iter())
            .filter(|(name, value)| tools.contains(name) && value["approval_mode"] == "approve")
            .map(|(name, _)| name.clone()).collect(),
        plan: true,
        fast: false,
        permissions: AgentPermissions { mode: Mode::ReadOnly, allow_network: false },
    };

    if let Some(record) = load(state_dir, delegate)? {
        ensure!(record.socket == config.socket, "The original Toryo server is no longer available for this delegation");
        ensure!(record.input == expected(record.input.snapshot.clone()), "The saved Toryo submission differs from this assignment");
        return Ok(record);
    }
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
    };
    save(state_dir, &record)?;
    Ok(record)
}

#[cfg(target_os = "linux")]
async fn submit(
    config: Config,
    state_dir: PathBuf,
    mut record: Submission,
    connection: toryo_core::AgentMcpConnection,
    stop: std::sync::Arc<crate::cancellation::Cancellation>,
) -> Result<JobId> {
    use toryo_core::local::{AgentCall, Response};
    if let Some(job) = record.job.clone() {
        if stop.check().is_err() {
            cancel(&config, &job, &record.delegate).await?;
            return Err(crate::cancellation::Cancelled.into());
        }
        return Ok(job);
    }
    let call = AgentCall::SubmitScoped {
        request: record.request_id.clone(),
        input: record.input.clone(),
        connection,
    };
    let response = match config.endpoint.agent_call(&config.owner, call.clone()).await {
        Ok(response) => response,
        Err(error) if error.downcast_ref::<toryo_core::Error>().is_some() => return Err(error),
        Err(_) => config.endpoint.agent_call(&config.owner, call).await
            .context("Toryo submission outcome is uncertain; retain the saved request for retry")?,
    };
    let Response::Accepted(receipt) = response else {
        anyhow::bail!("Toryo returned an unexpected submission receipt");
    };
    let job = receipt.accepted.id;
    record.job = Some(job.clone());
    if let Err(error) = save(&state_dir, &record) {
        if cancel(&config, &job, &record.delegate).await.is_err() {
            return Err(error.context("Could not save the Toryo job association; cancellation was not confirmed"));
        }
        return Err(error.context("Could not save the Toryo job association; cancellation was requested"));
    }
    if stop.check().is_err() {
        cancel(&config, &job, &record.delegate).await?;
        return Err(crate::cancellation::Cancelled.into());
    }
    Ok(job)
}

#[cfg(target_os = "linux")]
struct CancelOnDrop {
    config: Config,
    job: JobId,
    delegate: String,
    armed: bool,
}

#[cfg(target_os = "linux")]
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            let config = self.config.clone();
            let job = self.job.clone();
            let delegate = self.delegate.clone();
            tokio::spawn(async move {
                if let Err(error) = cancel(&config, &job, &delegate).await {
                    tracing::warn!(%delegate, %error, "Toryo cancellation was not confirmed");
                }
            });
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
    prompt: &str,
    steering: &mut super::JobInput,
    launch: &super::WorkerLaunch,
    metadata: &mut crate::agent_usage::RunMetadata,
    on_model: impl Fn(&crate::agent_usage::RunMetadata) + Send,
) -> Result<String> {
    use fuzukue_proto::{Actor, PermissionMode, ServerEvent};
    use toryo_core::local::{AgentCall, Response};
    use toryo_core::{AgentEvent, AgentInput, JobEnd};

    ensure!(settings.permission_mode == PermissionMode::Plan, "Toryo currently supports plan-only assignments");
    let model = settings.model.clone().context("Toryo requires an explicit Codex model")?;
    let url = launch.mcp_url.clone().context("Toryo requires the job-scoped MCP server")?;
    ensure!(!launch.tools.is_empty() && !launch.key.is_empty(), "Toryo requires scoped worker tools");
    let config = Config::from_env()?;
    let record = prepare(&config, &app.state_dir, cwd, delegate, model, settings.effort.clone(),
        prompt.into(), launch.instructions.clone(), launch.tools.clone()).await?;
    let stop = steering.cancellation();
    stop.check()?;
    let connection = toryo_core::AgentMcpConnection { url, bearer: launch.key.clone() };
    let task = tokio::spawn(submit(config.clone(), app.state_dir.clone(), record, connection, stop.clone()));
    let job = task.await.context("Toryo submission supervisor stopped")??;
    let mut cancel_guard = CancelOnDrop { config: config.clone(), job: job.clone(), delegate: delegate.into(), armed: true };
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
                cancel(&config, &job, delegate).await?;
                cancel_guard.armed = false;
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
                    let Response::AgentResult(result) = config.endpoint.agent_call(&config.owner, AgentCall::Result { job: job.clone() }).await? else {
                        anyhow::bail!("Toryo did not return a terminal result");
                    };
                    cancel_guard.armed = false;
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
