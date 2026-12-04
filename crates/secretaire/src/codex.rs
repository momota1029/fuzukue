//! `codex app-server`（JSON-RPC over stdio）を 1 つ持ち、Codex のスレッドを動かす。
//!
//! 作業スレッドの通知はタイムラインのイベント（`Actor::Codex`）に写す。Claude から MCP の
//! `codex_run` で呼ばれたスレッドは `parent_tool_use` に Claude のツール呼び出し ID を持ち、
//! クライアントはその下に表示する（cards/design/agent-co-op）。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Context, Result};
use fuzukue_proto::{Actor, AgentBackend, ChatSettings, CodexModel, PermissionMode, ServerEvent, UsageIssue};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{oneshot, OnceCell};

use crate::agent_usage::RunMetadata;
use crate::front_desk::{self, RelayReply, TurnKind};
use crate::hub::Hub;
use crate::session_stats::{SessionStats, SessionStatsStore, TurnUsage};
use crate::usage::Usage;

pub(crate) mod elicitation;

/// ツールの出力をタイムラインに載せるときの上限（文字数）。
const OUTPUT_LIMIT: usize = 4000;
const WORKER_PERMISSIONS: &str = "labo-worker";
pub(crate) const WORKER_APPROVAL_PREFIX: &str = "codex-worker-";

struct ThreadInfo {
    session: String,
    parent_tool_use: Option<String>,
    read_only: bool,
    worker_mode: Option<PermissionMode>,
    worker_external_approval: bool,
    bounded_edit: bool,
    worker_external_message: Arc<std::sync::atomic::AtomicBool>,
    /// Paths of a worker's applied patches, including move destinations, which
    /// the patch's `edit` tool event leaves out.
    worker_edits: Arc<Mutex<std::collections::BTreeSet<String>>>,
    cwd: Option<String>,
    /// The paths of patches in progress, by item. Approval requests omit them.
    file_changes: HashMap<String, Value>,
    current_turn: Option<String>,
    exec: Option<(TurnKind, String, Arc<crate::cancellation::Cancellation>)>,
    trusted_approval_turn: bool,
    desk_preference_hash: Option<[u8; 32]>,
    pending_preference_hash: Option<[u8; 32]>,
    /// 最後の final_answer
    last_answer: String,
    acted_or_asked: bool,
    waiter: Option<oneshot::Sender<Result<String>>>,
    compaction: Option<Compaction>,
    stats: Option<ThreadStats>,
    observed: RunMetadata,
    streamed: std::collections::HashSet<String>,
    relay_reply: Option<RelayReply>,
    durable_reply: bool,
    partner: Option<PartnerOptions>,
    background_commands: crate::background_commands::Codex,
}

impl ThreadInfo {
    fn plan_only(&self) -> bool {
        self.worker_mode == Some(PermissionMode::Plan)
            || self.partner.as_ref().is_some_and(|options| options.mode() == PermissionMode::Plan)
    }
}

struct Compaction {
    complete: oneshot::Sender<Result<crate::commands::ContextCounts>>,
    cancel: Arc<crate::cancellation::Cancellation>,
    before: Option<u64>,
    after: Option<u64>,
    boundary: bool,
}

#[derive(Clone)]
pub(crate) struct PartnerOptions {
    pub settings: ChatSettings,
    pub context: String,
    pub mcp_url: String,
    pub mcp_key: String,
    pub agent_settings: fuzukue_proto::AgentSettings,
    pub mail_enabled: bool,
}

impl PartnerOptions {
    fn mode(&self) -> PermissionMode {
        self.settings.permission_mode
    }

    fn policy(&self) -> Value {
        approval_policy(self.mode())
    }

    fn sandbox(&self) -> &'static str {
        match self.mode() {
            PermissionMode::Default | PermissionMode::Plan => "read-only",
            PermissionMode::AllowAll => "danger-full-access",
            _ => "workspace-write",
        }
    }

    fn turn_params(&self, project: &Path, restricted: bool, current_model: Option<&str>) -> Value {
        let sandbox = if restricted || self.sandbox() == "read-only" {
            json!({"type": "readOnly", "networkAccess": false})
        } else if self.mode() == PermissionMode::AllowAll {
            json!({"type": "dangerFullAccess"})
        } else {
            json!({"type": "workspaceWrite", "writableRoots": [project], "networkAccess": false})
        };
        let mut params = json!({
            "model": self.settings.model,
            "effort": self.settings.effort,
            "approvalPolicy": if restricted && self.mode() != PermissionMode::Plan { json!("untrusted") } else { self.policy() },
            "approvalsReviewer": "user",
            "sandboxPolicy": sandbox,
            "summary": "auto",
        });
        if let Some(model) = self.settings.model.as_deref().or(current_model) {
            params["collaborationMode"] = collaboration(self.mode(), model, self.settings.effort.as_deref());
        }
        params
    }
}

fn approval_policy(mode: PermissionMode) -> Value {
    match mode {
        PermissionMode::Default | PermissionMode::AllowAll => json!("untrusted"),
        PermissionMode::Plan => elicitation_only_policy(),
        _ => json!("on-request"),
    }
}

fn elicitation_only_policy() -> Value {
    // "never" also makes Codex decline MCP elicitations before sending a request.
    json!({"granular": {
        "mcp_elicitations": true, "rules": false, "sandbox_approval": false,
        "request_permissions": false, "skill_approval": false,
    }})
}

fn collaboration(mode: PermissionMode, model: &str, effort: Option<&str>) -> Value {
    json!({
        "mode": if mode == PermissionMode::Plan { "plan" } else { "default" },
        "settings": {"model": model, "reasoning_effort": effort, "developer_instructions": null},
    })
}

fn model_entry(entry: &Value) -> Option<CodexModel> {
    let slug = entry["model"].as_str().or_else(|| entry["slug"].as_str())?;
    if slug.is_empty() || slug.contains("auto-review") || entry["hidden"] == true
        || entry["visibility"].as_str().is_some_and(|v| v != "list")
    {
        return None;
    }
    let effort_levels = entry["supportedReasoningEfforts"].as_array()
        .or_else(|| entry["supported_reasoning_efforts"].as_array())
        .into_iter().flatten()
        .filter_map(|v| v["reasoningEffort"].as_str().or_else(|| v["effort"].as_str()))
        .map(str::to_owned).collect();
    Some(CodexModel {
        slug: slug.into(),
        label: entry["displayName"].as_str().or_else(|| entry["display_name"].as_str())
            .unwrap_or(slug).into(),
        effort_levels,
        default_effort: entry["defaultReasoningEffort"].as_str()
            .or_else(|| entry["default_reasoning_level"].as_str()).map(str::to_owned),
    })
}

pub(crate) async fn cli_available() -> bool {
    tokio::time::timeout(std::time::Duration::from_secs(5), Command::new("codex")
        .arg("--version").kill_on_drop(true).output())
        .await.is_ok_and(|result| result.is_ok_and(|output| output.status.success()))
}

#[cfg(test)]
pub(crate) fn cached_models() -> Vec<CodexModel> {
    Vec::new()
}

#[cfg(not(test))]
pub(crate) fn cached_models() -> Vec<CodexModel> {
    let path = std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex"))
    });
    let Some(cache) = path.and_then(|p| std::fs::read(p.join("models_cache.json")).ok())
        .and_then(|s| serde_json::from_slice::<Value>(&s).ok())
    else { return Vec::new() };
    cache["models"].as_array().into_iter().flatten().filter_map(model_entry).collect()
}

struct PendingApproval {
    rpc_id: Value,
    thread_id: String,
    human_only: bool,
    response: ApprovalResponse,
    sweepable: bool,
    _alive: Arc<()>,
}

enum ApprovalResponse {
    CommandOrPermission(Option<Value>),
    Elicitation(Option<Value>),
    Unsupported { method: String, elicitation: bool },
}

impl ApprovalResponse {
    fn message(self, id: Value, decision: &str) -> Value {
        let action = match decision {
            "accept" => "accept",
            "decline" => "decline",
            _ => "cancel",
        };
        match self {
            Self::CommandOrPermission(permissions) => {
                json!({"jsonrpc": "2.0", "id": id, "result": approval_result(permissions, decision)})
            }
            Self::Elicitation(content) => {
                elicitation::response(id, action, if action == "accept" { content } else { None })
            }
            Self::Unsupported { elicitation: true, .. } if action != "accept" => {
                elicitation::response(id, action, None)
            }
            Self::Unsupported { method, .. } => {
                let (code, message) = match action {
                    "accept" => (-32601, format!("Fuzukue cannot fulfill {method}")),
                    "decline" => (-32000, format!("The user declined {method}")),
                    _ => (-32000, format!("The user cancelled {method}")),
                };
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        }
    }
}

struct SummaryThread {
    codex: Arc<Codex>,
    thread: Option<String>,
}

impl Drop for SummaryThread {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        let codex = self.codex.clone();
        // An approval may be answered by the human while the one-shot is running.
        tokio::spawn(async move {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), codex.interrupt(&thread)).await;
            codex.close_worker(&thread).await;
        });
    }
}

#[derive(Default)]
struct ThreadStats {
    model: String,
    effort: Option<String>,
    context_tokens: Option<u64>,
    context_window: Option<u64>,
    input_tokens: u64,
    output_tokens: u64,
    thinking_tokens: u64,
    cache_read_tokens: u64,
    usage: CodexTurnUsage,
}

impl ThreadStats {
    fn from_start(response: &Value) -> Self {
        Self {
            model: response["model"].as_str().unwrap_or_default().into(),
            effort: response["reasoningEffort"].as_str().filter(|effort| !effort.is_empty()).map(String::from),
            ..Default::default()
        }
    }

    fn update_usage(&mut self, stats: &mut SessionStats, usage: &Value) {
        let total = &usage["total"];
        stats.input_tokens = stats.input_tokens.saturating_add(increase(&mut self.input_tokens, &total["inputTokens"]));
        stats.output_tokens = stats.output_tokens.saturating_add(increase(&mut self.output_tokens, &total["outputTokens"]));
        if total["reasoningOutputTokens"].is_u64() {
            let thinking = increase(&mut self.thinking_tokens, &total["reasoningOutputTokens"]);
            stats.thinking_tokens = Some(stats.thinking_tokens.unwrap_or_default().saturating_add(thinking));
        }
        if total["cachedInputTokens"].is_u64() {
            let cached = increase(&mut self.cache_read_tokens, &total["cachedInputTokens"]);
            stats.cache_read_tokens = Some(stats.cache_read_tokens.unwrap_or_default().saturating_add(cached));
        }
        self.context_tokens = usage["last"]["inputTokens"].as_u64().or(self.context_tokens);
        self.context_window = usage["modelContextWindow"].as_u64().or(self.context_window);
        self.apply_metadata(stats);
    }

    fn apply_metadata(&self, stats: &mut SessionStats) {
        stats.model.clone_from(&self.model);
        stats.effort.clone_from(&self.effort);
        stats.context_tokens = self.context_tokens;
        stats.context_window = self.context_window;
    }
}

// The totals span the thread. The increments and context below are scoped to one turn.
#[derive(Default)]
struct CodexTurnUsage {
    totals: [Option<u64>; 4],
    increments: [Option<u64>; 4],
    context_tokens: Option<u64>,
    compacted: bool,
    partial: bool,
}

impl CodexTurnUsage {
    fn observe(&mut self, usage: &Value, active: bool) {
        let last = &usage["last"];
        for (i, key) in ["inputTokens", "cachedInputTokens", "cacheWriteInputTokens", "outputTokens"]
            .into_iter().enumerate()
        {
            let Some(total) = usage["total"][key].as_u64() else { continue };
            let previous = self.totals[i].replace(total);
            if active {
                let increment = previous.and_then(|previous| total.checked_sub(previous)).or_else(|| {
                    // A resumed or reset counter can include earlier work. Only the latest
                    // reported increment is attributable until we have a baseline.
                    self.partial = true;
                    last[key].as_u64()
                });
                if let Some(increment) = increment {
                    let turn = self.increments[i].get_or_insert(0);
                    *turn = turn.saturating_add(increment);
                }
            }
        }
        if active {
            self.context_tokens = last["inputTokens"].as_u64().or(self.context_tokens);
        }
    }

    fn finish(&mut self) -> TurnUsage {
        let [input, cache_read_tokens, cache_write_tokens, output_tokens] =
            std::mem::take(&mut self.increments);
        TurnUsage {
            context_tokens: self.context_tokens.take(),
            input_tokens: input.zip(cache_read_tokens).map(|(input, cache)| input.saturating_sub(cache)),
            cache_read_tokens,
            cache_write_tokens,
            output_tokens,
            compacted: std::mem::take(&mut self.compacted),
            partial: std::mem::take(&mut self.partial),
            ..Default::default()
        }
    }
}

// 各スレッドの累計の増分を、会話全体に一度だけ加える。
fn increase(previous: &mut u64, value: &Value) -> u64 {
    let total = value.as_u64().unwrap_or(*previous).max(*previous);
    total - std::mem::replace(previous, total)
}

#[derive(Default)]
struct SkillRoots {
    // Older directories can still be referenced by already running threads.
    snapshots: HashMap<[u8; 32], tempfile::TempDir>,
    active: Option<[u8; 32]>,
    unsupported: bool,
}

fn patch_paths(changes: &Value) -> impl Iterator<Item = &str> {
    changes.as_array().into_iter().flatten()
        .flat_map(|change| [&change["path"], &change["kind"]["move_path"], &change["kind"]["movePath"], &change["move_path"]])
        .filter_map(Value::as_str)
}

fn approval_result(permissions: Option<Value>, decision: &str) -> Value {
    match permissions {
        Some(permissions) => json!({"scope": "turn", "permissions": if decision == "accept" && permissions.is_object() {
            permissions
        } else {
            json!({})
        }}),
        None => json!({"decision": decision}),
    }
}

pub struct Codex {
    last_activity: Mutex<std::time::Instant>,
    stdin: tokio::sync::Mutex<ChildStdin>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    threads: Mutex<HashMap<String, ThreadInfo>>,
    request_context: Mutex<Option<(String, Option<String>)>>,
    /// クライアントに見せる承認 ID → JSON-RPC の要求 ID
    approvals: Mutex<HashMap<String, PendingApproval>>,
    recovering_approvals: Mutex<HashMap<String, (String, Arc<crate::cancellation::Cancellation>)>>,
    models: OnceCell<Vec<CodexModel>>,
    hub: Arc<Hub>,
    usage: Arc<Usage>,
    session_stats: Arc<SessionStatsStore>,
    project_dir: PathBuf,
    skill_roots: tokio::sync::Mutex<SkillRoots>,
    job: Arc<crate::job_process::Job>,
}

impl Codex {
    pub async fn spawn(
        project_dir: &Path,
        hub: Arc<Hub>,
        usage: Arc<Usage>,
        session_stats: Arc<SessionStatsStore>,
    ) -> Result<Arc<Self>> {
        let mut command = Command::new("codex");
        command.arg("app-server");
        Self::spawn_command(command, project_dir, hub, usage, session_stats).await
    }

    pub(crate) async fn spawn_command(
        command: Command,
        project_dir: &Path,
        hub: Arc<Hub>,
        usage: Arc<Usage>,
        session_stats: Arc<SessionStatsStore>,
    ) -> Result<Arc<Self>> {
        Self::spawn_tracked(command, project_dir, hub, usage, session_stats, None).await
    }

    pub(crate) async fn spawn_tracked(
        mut command: Command,
        project_dir: &Path,
        hub: Arc<Hub>,
        usage: Arc<Usage>,
        session_stats: Arc<SessionStatsStore>,
        attempt: Option<&crate::job_process::Attempt>,
    ) -> Result<Arc<Self>> {
        command.current_dir(project_dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let (mut child, job) = crate::job_process::Job::spawn_tracked(&mut command, "codex", attempt)
            .context("failed to spawn codex app-server").inspect_err(|error| {
                if !error.is::<crate::cancellation::Cancelled>() {
                    usage.issue(AgentBackend::Codex, UsageIssue::StartupFailed);
                }
            })?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let codex = Arc::new(Self {
            last_activity: Mutex::new(std::time::Instant::now()),
            stdin: tokio::sync::Mutex::new(stdin),
            next_id: AtomicU64::new(1),
            pending: Mutex::new(HashMap::new()),
            threads: Mutex::new(HashMap::new()),
            request_context: Mutex::new(None),
            approvals: Mutex::new(HashMap::new()),
            recovering_approvals: Mutex::default(),
            models: OnceCell::new(),
            hub,
            usage,
            session_stats,
            project_dir: project_dir.to_path_buf(),
            skill_roots: tokio::sync::Mutex::default(),
            job,
        });

        tokio::spawn(async move {
            let _ = child.wait().await;
        });

        let reader = Arc::downgrade(&codex);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Some(reader) = reader.upgrade() else { return };
                match serde_json::from_str::<Value>(&line) {
                    Ok(v) => reader.dispatch(v).await,
                    Err(e) => tracing::warn!("non-json line from codex: {e}"),
                }
            }
            let Some(reader) = reader.upgrade() else { return };
            let _ = reader.job.stop();
            reader.hub.publish(ServerEvent::Error { message: "codex app-server exited".into() });
            for (_, tx) in reader.pending.lock().unwrap().drain() {
                let _ = tx.send(Err("codex app-server exited".into()));
            }
            reader.cancel_all_questions();
            reader.threads.lock().unwrap().clear();
            reader.cancel_approvals(None, None);
        });

        let startup = async {
            tokio::time::timeout(std::time::Duration::from_secs(5),
                codex.request("initialize", json!({
                    "clientInfo": { "name": "fuzukue", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": { "experimentalApi": true },
                }))).await??;
            codex.notify("initialized", json!({})).await
        };
        startup.await.inspect_err(|_| {
            codex.usage.issue(AgentBackend::Codex, UsageIssue::StartupFailed);
        })?;
        codex.usage.started(AgentBackend::Codex);
        // The discovery process and turn processes use the same account samples.
        match tokio::time::timeout(std::time::Duration::from_secs(3),
            codex.request("account/rateLimits/read", json!({}))).await {
            Ok(Ok(r)) => codex.usage.update_codex(&r["rateLimits"]),
            _ => codex.usage.issue(AgentBackend::Codex, UsageIssue::ReadFailed),
        }
        Ok(codex)
    }

    pub(crate) fn idle_for(&self, duration: std::time::Duration) -> bool {
        self.last_activity.lock().unwrap().elapsed() >= duration
            && self.threads.lock().unwrap().values()
                .all(|thread| thread.background_commands.running().next().is_none())
            && self.approvals.lock().unwrap().is_empty()
    }

    pub(crate) fn collect_background_commands(
        &self,
        threads: &mut BTreeMap<String, Vec<fuzukue_proto::BackgroundCommand>>,
    ) {
        for thread in self.threads.lock().unwrap().values() {
            let mut commands = thread.background_commands.running().peekable();
            if commands.peek().is_some() {
                threads.entry(thread.session.clone()).or_default().extend(commands.cloned());
            }
        }
    }

    async fn write(&self, msg: Value) -> Result<()> {
        *self.last_activity.lock().unwrap() = std::time::Instant::now();
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(format!("{msg}\n").as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.write(json!({ "jsonrpc": "2.0", "method": method, "params": params })).await
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        if let Err(err) = self.write(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).await {
            self.pending.lock().unwrap().remove(&id);
            return Err(err);
        }
        rx.await.map_err(|_| anyhow!("codex dropped request {method}"))?.map_err(|e| {
            if matches!(method, "initialize" | "account/rateLimits/read" | "thread/start" | "thread/resume" | "turn/start")
                && crate::usage::login_required(&e)
            {
                self.usage.issue(AgentBackend::Codex, UsageIssue::LoginRequired);
            }
            anyhow!("{method}: {e}")
        })
    }

    pub async fn models(&self) -> Vec<CodexModel> {
        self.models.get_or_init(|| async {
            match tokio::time::timeout(std::time::Duration::from_secs(5), self.list_models()).await {
                Ok(Ok(models)) if !models.is_empty() => models,
                _ => cached_models(),
            }
        }).await.clone()
    }

    async fn list_models(&self) -> Result<Vec<CodexModel>> {
        let mut cursor: Option<String> = None;
        let mut models: Vec<CodexModel> = Vec::new();
        loop {
            let response = self.request("model/list", json!({ "cursor": cursor })).await?;
            let data = response["data"].as_array().context("model/list: no data")?;
            for model in data.iter().filter_map(model_entry) {
                if !models.iter().any(|entry| entry.slug == model.slug) {
                    models.push(model);
                }
            }
            let next = response["nextCursor"].as_str().map(String::from);
            if next.is_none() || cursor == next {
                return Ok(models);
            }
            cursor = next;
        }
    }

    pub async fn open_partner(
        &self, session: &str, saved: Option<&str>, mut options: PartnerOptions,
    ) -> Result<(String, bool)> {
        let mut roots = self.skill_roots.lock().await;
        *self.request_context.lock().unwrap() = Some((session.into(), None));
        self.set_skill_roots(&mut roots, Default::default()).await?;
        if let Some(id) = saved {
            let mut threads = self.threads.lock().unwrap();
            if let Some(thread) = threads.get_mut(id) {
                anyhow::ensure!(thread.waiter.is_none() && thread.compaction.is_none(), "Codex は実行中");
                let previous = thread.partner.as_ref().context("Codex パートナーが見つからない")?;
                options.mcp_key.clone_from(&previous.mcp_key);
                thread.partner = Some(options);
                return Ok((id.into(), false));
            }
        }
        let project = self.project_dir.clone();
        let agent_settings = options.agent_settings.clone();
        let policy = tokio::task::spawn_blocking(move || {
            let rules = crate::rules::resolve(&project)?;
            let mut policy = rules.policy(&project)?;
            policy.push_str(&crate::agents::directory(&crate::agents::load(&project, &rules)?, &agent_settings, fuzukue_proto::AgentCaller::FrontDesk));
            policy.push_str(&crate::rules::conversation_voice());
            policy.push_str(crate::mcp::front_desk_instructions());
            policy.push_str(crate::issue_threads::prompt());
            policy.push_str(crate::preferences::desk_guidance());
            policy.push_str(crate::memory::guidance());
            policy.push_str(crate::worker_scope::SHELL_READ_GUIDANCE);
            if !crate::canary() {
                policy.push_str(crate::mcp::workspace_read::GUIDANCE);
            }
            policy.push_str(crate::app_help::GUIDANCE);
            policy.push_str(crate::review_reports::prompt());
            policy.push_str(crate::references::ledger::hint());
            Ok::<_, anyhow::Error>(policy)
        }).await??;
        let mut params = json!({
            "cwd": self.project_dir,
            "model": options.settings.model,
            "sandbox": options.sandbox(),
            "approvalPolicy": options.policy(),
            "approvalsReviewer": "user",
            "developerInstructions": format!("{policy}{}\n\n{}{}", crate::git::prompt(), options.context, crate::graph::prompt()),
            "config": {
                "mcp_servers": {
                    (crate::mcp::SERVER_NAME): {
                        "url": options.mcp_url,
                        "http_headers": {"Authorization": format!("Bearer {}", options.mcp_key)},
                        "tool_timeout_sec": crate::capture::approval_tool_timeout(
                            crate::capture::mcp_tool_timeout(), options.mode().host_access()),
                        "tools": crate::mcp::codex_desk_tool_policy(options.mode().host_access()),
                    }
                }
            }
        });
        if options.mode().host_access() {
            params["config"]["mcp_servers"][crate::mcp::SERVER_NAME]["default_tools_approval_mode"] = json!("approve");
        }
        if self.project_dir.ends_with(".fuzukue/diary") {
            params["config"]["memories"] = json!({ "generate_memories": false, "use_memories": false });
            params["config"]["mcp_servers"][crate::mcp::SERVER_NAME]["tools"][crate::diary::PRIVACY_TOOL]
                = json!({"approval_mode": "approve"});
        }
        let (response, fresh) = self.start_or_resume(params, saved).await?;
        let id = self.register_thread(&response, session, None, false, Some(options), fresh)?;
        Ok((id, fresh))
    }

    async fn start_or_resume(&self, params: Value, saved: Option<&str>) -> Result<(Value, bool)> {
        if let Some(id) = saved {
            let mut resume = params.clone();
            resume["threadId"] = json!(id);
            resume["excludeTurns"] = json!(true);
            match self.request("thread/resume", resume).await {
                Ok(response) => return Ok((response, false)),
                Err(error) if missing_rollout(&error.to_string()) => {
                    tracing::warn!("Codex スレッド {id} を再開できない: {error:#}");
                }
                Err(error) => return Err(error),
            }
        }
        Ok((self.request("thread/start", params).await?, true))
    }

    pub(crate) fn owns_mcp(&self, session: &str, key: &str) -> bool {
        self.threads.lock().unwrap().values().any(|thread| {
            thread.session == session && thread.partner.as_ref().is_some_and(|p| p.mcp_key == key)
        })
    }

    pub(crate) fn exec_turn(&self, session: &str, key: &str, allow_automatic: bool) -> Option<(String, Arc<crate::cancellation::Cancellation>)> {
        let threads = self.threads.lock().unwrap();
        let thread = threads.values().find(|thread| thread.session == session && thread.waiter.is_some()
            && thread.partner.as_ref().is_some_and(|p| p.mcp_key == key && p.mode() != PermissionMode::Plan))?;
        let (kind, id, cancel) = thread.exec.as_ref()?;
        if !kind.permits_exec(allow_automatic) {
            return None;
        }
        cancel.check().ok()?;
        Some((id.clone(), cancel.clone()))
    }

    pub(crate) fn memory_turn(&self, session: &str, key: &str) -> Option<bool> {
        let threads = self.threads.lock().unwrap();
        let thread = threads.values().find(|thread| thread.session == session
            && thread.partner.as_ref().is_some_and(|partner| partner.mcp_key == key))?;
        thread.waiter.as_ref()?;
        Some(Self::thread_allows_memory(thread))
    }

    pub(crate) fn memory_user_turn(&self, id: &str) -> bool {
        self.threads.lock().unwrap().get(id).is_some_and(Self::thread_allows_memory)
    }

    fn thread_allows_memory(thread: &ThreadInfo) -> bool {
        thread.trusted_approval_turn
            && thread.exec.as_ref().is_some_and(|(kind, _, cancel)| kind.user_conversation() && cancel.check().is_ok())
    }

    pub(crate) fn memory_writable(&self, session: &str, key: &str) -> bool {
        self.threads.lock().unwrap().values().any(|thread| {
            thread.session == session && thread.waiter.is_some()
                && thread.partner.as_ref().is_some_and(|options| {
                    options.mcp_key == key && options.sandbox() != "read-only"
                        && !self.hub.external_approval_input(session)
                        && !(options.mail_enabled && !options.mode().host_access()
                            && self.hub.desk_automatic(session, options.mode()).unwrap_or(true))
                })
        })
    }

    pub(crate) fn plan_only(&self, session: &str, key: &str) -> bool {
        self.threads.lock().unwrap().values().any(|thread| {
            thread.session == session && thread.waiter.is_some() && thread.plan_only()
                && thread.partner.as_ref().is_some_and(|options| options.mcp_key == key)
        })
    }

    pub(crate) fn check_mcp(
        &self, session: &str, key: &str, writes: bool, always_confirm: bool,
    ) -> Result<Option<Actor>> {
        let threads = self.threads.lock().unwrap();
        let (id, thread) = threads.iter().find(|(_, thread)| {
            thread.session == session && thread.partner.as_ref().is_some_and(|p| p.mcp_key == key)
        }).context("Codex の MCP セッションが見つからない")?;
        anyhow::ensure!(thread.waiter.is_some(), "MCP の道具は実行中の Codex ターンで利用する");
        let options = thread.partner.as_ref().unwrap();
        let mode = crate::full_approval::request_mode(options.mode(),
            self.hub.role_settings(session).map(|(settings, _)| settings.permission_mode));
        anyhow::ensure!(!writes || mode != PermissionMode::Plan,
            "計画モードではプロジェクトを変更するツールを利用できない");
        let confirm = always_confirm || writes && mode == PermissionMode::Default;
        Ok(confirm.then(|| Actor::Codex { thread_id: id.clone(), parent_tool_use: None }))
    }

    pub(crate) fn trusted_approval_turn(&self, session: &str, key: &str) -> bool {
        self.threads.lock().unwrap().values().any(|thread| {
            thread.session == session && thread.trusted_approval_turn
                && thread.partner.as_ref().is_some_and(|partner| partner.mcp_key == key)
        })
    }

    /// 新しい作業スレッドを指定されたファイルシステム範囲で開始する。
    pub async fn start_thread(&self, session: &str, parent_tool_use: Option<String>, launch: &crate::delegate::WorkerLaunch, preferences: &str, mode: PermissionMode) -> Result<String> {
        anyhow::ensure!(launch.scope.is_some(), "worker filesystem scope is missing");
        // A legacy worker can start before its parent tool event arrives.
        let parent_tool_use = Some(parent_tool_use.unwrap_or_else(|| format!("codex-run:{}", crate::mail::session_key())));
        let settings = ChatSettings { permission_mode: mode, ..Default::default() };
        self.start_thread_with_policy(&self.project_dir, session, parent_tool_use, false, Some(settings), None, Some(launch), preferences).await
    }

    pub async fn run_worker(
        &self, cwd: &Path, session: &str, job: &str, settings: ChatSettings, prompt: &str,
        steering: &mut crate::delegate::JobInput, launch: &crate::delegate::WorkerLaunch,
        metadata: &mut RunMetadata, on_model: impl Fn(&RunMetadata) + Send, resume: Option<&str>,
        bounded_edit: bool,
    ) -> Result<String> {
        anyhow::ensure!(launch.scope.is_some(), "worker filesystem scope is missing");
        let cancel = steering.cancellation();
        cancel.check()?;
        let thread = self.start_thread_with_policy(
            cwd, session, Some(job.into()), false, Some(settings), resume, Some(launch), "",
        ).await?;
        if let Some(thread) = self.threads.lock().unwrap().get_mut(&thread) {
            thread.worker_external_approval = steering.external_approval();
            thread.bounded_edit = bounded_edit;
            thread.worker_external_message = steering.external_message();
            thread.worker_edits = steering.edits.clone();
        }
        let observed = self.threads.lock().unwrap().get(&thread).map(|thread| RunMetadata {
            model: thread.observed.model.clone(),
            effort: thread.observed.effort.clone(),
            ..Default::default()
        });
        if let Some(observed) = observed {
            on_model(&observed);
        }
        if resume.is_some() {
            crate::handoff::workers::update(&self.hub, session, &thread, fuzukue_proto::HandoffWorkerStatus::Adopted);
        }
        let schema = bounded_edit.then(crate::delegate::recovery::schema);
        let result = async {
            let mut prompt = prompt.to_owned();
            loop {
                let mut deferred = None;
                let answer = self.run_turn_with_schema(
                    &thread, &prompt, &[], schema.clone(), Some(&cancel), Some((steering, &mut deferred)), TurnKind::Conversation, None, None, || Ok(()), || {},
                ).await?;
                let Some(next) = deferred.or_else(|| steering.next_or_finish()) else {
                    anyhow::ensure!(!answer.trim().is_empty(), "The Codex worker returned no final report");
                    return Ok(answer);
                };
                prompt = next;
            }
        }.await;
        self.collect_metadata(&thread, metadata);
        self.close_worker(&thread).await;
        result
    }

    fn collect_metadata(&self, thread: &str, metadata: &mut RunMetadata) {
        if let Some(thread) = self.threads.lock().unwrap().get_mut(thread) {
            *metadata = std::mem::take(&mut thread.observed);
        }
    }

    pub async fn close_worker(&self, thread: &str) {
        if let Some(info) = self.threads.lock().unwrap().remove(thread) {
            self.hub.cancel_questions(&info.session, &Actor::Codex {
                thread_id: thread.into(), parent_tool_use: info.parent_tool_use,
            }, None);
        }
        self.cancel_approvals(Some(thread), None);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5),
            self.request("thread/unsubscribe", json!({ "threadId": thread }))).await;
    }

    pub async fn run_review(
        &self,
        project: &Path,
        session: &str,
        prompt: &str,
        settings: ChatSettings,
        cancel: &crate::cancellation::Cancellation,
        metadata: &mut RunMetadata,
        schema: Value,
    ) -> Result<String> {
        self.run_workspace_review(project, session, prompt, settings, cancel, metadata, schema, None).await
    }

    pub async fn run_workspace_review(
        &self,
        project: &Path,
        session: &str,
        prompt: &str,
        settings: ChatSettings,
        cancel: &crate::cancellation::Cancellation,
        metadata: &mut RunMetadata,
        schema: Value,
        launch: Option<&crate::delegate::WorkerLaunch>,
    ) -> Result<String> {
        cancel.check()?;
        let thread = self.start_thread_with_policy(project, session, None, true, Some(settings), None, launch, "").await?;
        let result = self.run_turn_with_schema(
            &thread, prompt, &[], Some(schema), Some(cancel), None, TurnKind::Conversation, None, None, || Ok(()), || {},
        ).await;
        self.collect_metadata(&thread, metadata);
        self.close_worker(&thread).await;
        result
    }

    pub async fn worker_summary(
        self: &Arc<Self>, session: &str, evidence: &str, launch: &crate::delegate::WorkerLaunch, settings: ChatSettings,
        timeout: std::time::Duration, metadata: &mut RunMetadata,
    ) -> Result<String> {
        use std::time::Duration;
        let dir = tempfile::tempdir()?;
        let thread = tokio::time::timeout(Duration::from_secs(10), self.start_thread_with_policy(
            dir.path(), session, None, true, Some(settings), None, Some(launch), "",
        )).await??;
        let mut cleanup = SummaryThread { codex: self.clone(), thread: Some(thread.clone()) };
        let result = tokio::time::timeout(timeout,
            self.run_turn_with_schema(&thread, evidence, &[], None, None, None, TurnKind::Conversation, None, None, || Ok(()), || {}),
        ).await;
        if result.is_err() {
            let _ = tokio::time::timeout(Duration::from_secs(5), self.interrupt(&thread)).await;
        }
        self.collect_metadata(&thread, metadata);
        self.close_worker(&thread).await;
        cleanup.thread = None;
        result?
    }

    async fn set_skill_roots(&self, roots: &mut SkillRoots, skills: crate::rules::Skills) -> Result<()> {
        if roots.unsupported || (skills.is_empty() && roots.active.is_none()) {
            return Ok(());
        }
        let (digest, skills) = tokio::task::spawn_blocking(move || {
            Ok::<_, anyhow::Error>((skills.digest()?, skills))
        }).await??;
        if digest == roots.active {
            return Ok(());
        }
        if let Some(key) = digest {
            if let std::collections::hash_map::Entry::Vacant(entry) = roots.snapshots.entry(key) {
                let dir = tokio::task::spawn_blocking(move || {
                    let dir = tempfile::Builder::new().prefix("fuzukue-codex-skills-").tempdir()?;
                    skills.copy_to(dir.path())?;
                    Ok::<_, anyhow::Error>(dir)
                }).await??;
                entry.insert(dir);
            }
        }
        let paths: Vec<_> = digest.into_iter().map(|key| roots.snapshots[&key].path()).collect();
        if let Err(error) = self.request("skills/extraRoots/set", json!({ "extraRoots": paths })).await {
            if error.to_string().contains("-32601") {
                tracing::warn!("Codex does not support skills/extraRoots/set: {error}");
                roots.unsupported = true;
                return Ok(());
            }
            return Err(error);
        }
        roots.active = digest;
        Ok(())
    }

    async fn start_thread_with_policy(
        &self,
        project: &Path,
        session: &str,
        parent_tool_use: Option<String>,
        read_only: bool,
        worker: Option<ChatSettings>,
        saved: Option<&str>,
        launch: Option<&crate::delegate::WorkerLaunch>,
        preferences: &str,
    ) -> Result<String> {
        let mut skill_roots = self.skill_roots.lock().await;
        *self.request_context.lock().unwrap() = Some((session.into(), parent_tool_use.clone()));
        let rule_project = if worker.is_some() { project.to_path_buf() } else { self.project_dir.clone() };
        let workspace_review = launch.is_some_and(crate::mcp::workspace_read::is_review_launch);
        let mut instructions = if let Some(launch) = launch.filter(|launch| !workspace_review && !launch.instructions.is_empty()) {
            self.set_skill_roots(&mut skill_roots, Default::default()).await?;
            launch.instructions.clone()
        } else {
            let (policy, skills) = tokio::task::spawn_blocking(move || {
                let rules = crate::rules::resolve(&rule_project)?;
                Ok::<_, anyhow::Error>((rules.policy(&rule_project)?, rules.skills(&rule_project)?))
            }).await??;
            self.set_skill_roots(&mut skill_roots, skills).await?;
            if parent_tool_use.is_some() {
                policy
            } else {
                format!("{policy}{}", crate::rules::conversation_voice())
            }
        };
        instructions.push_str(preferences);
        if workspace_review {
            instructions.push_str(crate::mcp::workspace_read::GUIDANCE);
        }
        if parent_tool_use.is_some() {
            instructions.push_str(&crate::rules::worker_voice());
            if let Some(launch) = launch {
                instructions.push_str(crate::mcp::worker_github_guidance(&launch.tools));
            }
        }
        let (sandbox, initial_approval_policy) = if read_only {
            instructions.push_str(harness_text!("\n\nReview is read-only. Do not change the project or comment drafts, write to external services (including via MCP), or delegate edits.", "\n\n査読は読み取り専用。プロジェクトやコメントの下書きを変更しない。MCP を含む外部サービスへの書き込みや、変更作業の委任も行わない。"));
            ("read-only", elicitation_only_policy())
        } else {
            ("workspace-write", json!("on-request"))
        };
        let mut params = json!({
            "cwd": project,
            "sandbox": sandbox,
            "approvalPolicy": initial_approval_policy,
            "developerInstructions": instructions,
        });
        if !preferences.is_empty() {
            params["ephemeral"] = json!(true);
        }
        if crate::canary() {
            params["approvalPolicy"] = json!("never");
            params["config"] = json!({
                "sandbox_workspace_write": { "network_access": false },
                "mcp_servers": {},
                "features": { "hooks": false, "plugins": false, "multi_agent": false, "multi_agent_v2": false, "skill_mcp_dependency_install": false },
            });
        }
        if let Some(worker) = &worker {
            let mode = worker.permission_mode;
            if !read_only && matches!(mode, PermissionMode::Default | PermissionMode::Plan) {
                params["sandbox"] = json!("read-only");
                params["approvalPolicy"] = approval_policy(mode);
            }
            params["ephemeral"] = json!(true);
            params["model"] = json!(worker.model);
            params["approvalsReviewer"] = json!("user");
            params["config"] = json!({
                "model_reasoning_effort": worker.effort,
            });
        }
        let scope = launch.and_then(|launch| launch.scope.as_ref());
        let execution = launch.and_then(|launch| launch.execution);
        if execution.is_some() {
            // Only the explicit host-access level reaches this path.
            params["sandbox"] = json!("danger-full-access");
            params["approvalPolicy"] = json!("untrusted");
            params["config"]["features"] = json!({
                "hooks": false, "plugins": false, "multi_agent": false, "multi_agent_v2": false,
                "skill_mcp_dependency_install": false,
            });
        } else if let Some(scope) = scope {
            scope.prepare_memory_mounts()?;
            let mut fs = serde_json::Map::new();
            fs.insert(":minimal".into(), json!("read"));
            for root in &scope.read_roots {
                if !scope.writable().iter().any(|writable| root.starts_with(writable)) {
                    fs.insert(root.to_string_lossy().into_owned(), json!("read"));
                }
            }
            let mode = worker.as_ref().map(|settings| settings.permission_mode);
            let workspace = if matches!(mode, Some(PermissionMode::Default | PermissionMode::Plan)) {
                "read"
            } else {
                "write"
            };
            fs.insert(scope.cwd.to_string_lossy().into_owned(), json!(workspace));
            fs.insert(scope.scratch.to_string_lossy().into_owned(), json!("write"));
            if workspace == "write" {
                for path in crate::preferences::protected_workspace_dirs(&scope.cwd) {
                    fs.insert(path.to_string_lossy().into_owned(), json!("read"));
                }
            }
            fs.retain(|path, _| !scope.memory_roots.iter().any(|root| Path::new(path).starts_with(root)));
            for root in &scope.memory_roots {
                let path = root.to_str().context("Codex memory protection requires a UTF-8 path")?;
                let parent = root.parent().context("Codex memory root has no parent")?;
                if (workspace == "write" && parent.starts_with(&scope.cwd) && parent != scope.cwd)
                    || (parent.starts_with(&scope.scratch) && parent != scope.scratch)
                {
                    // Preserve the mask if a command tries to replace the parent directory.
                    let parent = parent.to_str().context("Codex memory protection requires a UTF-8 path")?;
                    fs.insert(parent.into(), json!({".": "read"}));
                }
                // A scoped "." entry treats the key as a literal path, even if it contains glob characters.
                fs.insert(path.into(), json!({".": "deny"}));
            }
            params.as_object_mut().unwrap().remove("sandbox");
            params["permissions"] = json!(WORKER_PERMISSIONS);
            params["runtimeWorkspaceRoots"] = json!([scope.cwd]);
            params["approvalPolicy"] = if read_only { elicitation_only_policy() } else { approval_policy(mode.unwrap_or_default()) };
            params["config"]["default_permissions"] = json!(WORKER_PERMISSIONS);
            params["config"]["permissions"] = json!({
                (WORKER_PERMISSIONS): {
                    "filesystem": fs,
                    "network": { "enabled": false },
                }
            });
            params["config"]["features"] = json!({
                "hooks": false, "plugins": false, "multi_agent": false, "multi_agent_v2": false,
                "skill_mcp_dependency_install": false,
            });
            params["config"]["shell_environment_policy"] = json!({
                "set": scope.temp_env().into_iter().collect::<std::collections::BTreeMap<_, _>>()
            });
        }
        if read_only || scope.is_some() {
            params["config"]["mcp_servers"] = json!({});
        }
        if read_only && launch.is_some() {
            params["config"]["features"] = json!({
                "hooks": false, "plugins": false, "multi_agent": false, "multi_agent_v2": false,
                "skill_mcp_dependency_install": false,
            });
        }
        if let Some((launch, url)) = launch.and_then(|launch| launch.mcp_url.as_ref().map(|url| (launch, url))) {
            params["config"]["mcp_servers"] = json!({
                (crate::mcp::SERVER_NAME): {
                    "url": url,
                    "http_headers": {"Authorization": format!("Bearer {}", launch.key)},
                    "enabled_tools": launch.tools,
                    "tool_timeout_sec": crate::capture::approval_tool_timeout(
                        crate::capture::worker_tool_timeout(&launch.tools),
                        worker.as_ref().is_some_and(|settings| settings.permission_mode.host_access())),
                    "tools": crate::mcp::codex_tool_policy(Some(&launch.tools)),
                }
            });
        }
        let requested_approval = params["approvalPolicy"].clone();
        let (r, fresh) = if let Some(id) = saved.filter(|_| scope.is_some()) {
            anyhow::ensure!(!self.threads.lock().unwrap().contains_key(id), "Codex thread is already attached in fuzukue");
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            params.as_object_mut().unwrap().remove("ephemeral");
            if params["model"].is_null() {
                params.as_object_mut().unwrap().remove("model");
                params["config"].as_object_mut().unwrap().remove("model_reasoning_effort");
            }
            let r = tokio::time::timeout(std::time::Duration::from_secs(15), self.request("thread/resume", params))
                .await.context("Codex thread/resume timed out")??;
            anyhow::ensure!(r["thread"]["id"] == id, "Codex resumed a different thread");
            let active = r["thread"]["status"]["type"] == "active";
            let cwd_matches = r["cwd"].as_str().is_some_and(|cwd| Path::new(cwd) == project);
            if active || !cwd_matches {
                self.close_worker(id).await;
                anyhow::ensure!(!active, "Codex thread still has an active turn");
                bail!("Codex resumed in a different working directory");
            }
            (r, false)
        } else {
            self.start_or_resume(params, saved).await?
        };
        drop(skill_roots);
        if scope.is_some() && execution.is_none() && (r["activePermissionProfile"]["id"] != WORKER_PERMISSIONS
            || r["approvalPolicy"] != requested_approval)
        {
            if let Some(thread) = r["thread"]["id"].as_str() {
                self.close_worker(thread).await;
            }
            bail!("Codex did not activate the worker filesystem permissions profile");
        }
        if execution.is_some() {
            if r["sandbox"]["type"] != "dangerFullAccess" || r["approvalPolicy"] != requested_approval {
                if let Some(thread) = r["thread"]["id"].as_str() {
                    self.close_worker(thread).await;
                }
                bail!("Codex did not activate the requested worker execution policy");
            }
        }
        let id = self.register_thread(&r, session, parent_tool_use, read_only, None, fresh)?;
        if let Some(thread) = self.threads.lock().unwrap().get_mut(&id) {
            thread.worker_mode = worker.filter(|_| !read_only).map(|settings| settings.permission_mode);
        }
        Ok(id)
    }

    fn register_thread(
        &self, r: &Value, session: &str, parent_tool_use: Option<String>, read_only: bool,
        partner: Option<PartnerOptions>, fresh: bool,
    ) -> Result<String> {
        let id = r["thread"]["id"].as_str().context("Codex: no thread id")?.to_string();
        if partner.is_some() {
            self.session_stats.identify(session, fuzukue_proto::AgentBackend::Codex, &id);
        }
        let stats = (!read_only && !parent_tool_use.as_deref().is_some_and(|id| id.starts_with(fuzukue_proto::DELEGATE_JOB))).then(|| {
            let mut thread = ThreadStats::from_start(r);
            if fresh {
                thread.usage.totals = [Some(0); 4];
            }
            self.session_stats.update(&self.hub, session, "codex", |stats| {
                thread.apply_metadata(stats);
            });
            thread
        });
        self.threads.lock().unwrap().insert(
            id.clone(),
            ThreadInfo {
                session: session.into(),
                parent_tool_use,
                read_only,
                worker_mode: None,
                worker_external_approval: false,
                bounded_edit: false,
                worker_external_message: Default::default(),
                worker_edits: Default::default(),
                cwd: r["cwd"].as_str().map(str::to_owned),
                file_changes: Default::default(),
                current_turn: None,
                exec: None,
                trusted_approval_turn: false,
                desk_preference_hash: None,
                pending_preference_hash: None,
                last_answer: String::new(),
                acted_or_asked: false,
                waiter: None,
                compaction: None,
                stats,
                observed: RunMetadata {
                    model: r["model"].as_str().map(str::to_owned),
                    effort: r["reasoningEffort"].as_str().map(str::to_owned),
                    tokens: None,
                    cost_usd: None,
                },
                streamed: Default::default(),
                relay_reply: None,
                durable_reply: false,
                partner,
                background_commands: Default::default(),
            },
        );
        Ok(id)
    }

    /// ターンを始め、終わるまで待って最後の答えを返す。途中経過はタイムラインに流れる。
    pub async fn run_turn(&self, thread_id: &str, text: &str) -> Result<String> {
        self.run_turn_with_images(thread_id, text, &[], TurnKind::Conversation, None, None, || Ok(()), || {}).await
    }

    pub(crate) async fn run_turn_with_images(
        &self, thread_id: &str, text: &str, images: &[PathBuf], kind: TurnKind,
        preferences: Option<&str>, memory: Option<&str>, before_submit: impl FnOnce() -> Result<()>,
        after_submit: impl FnOnce(),
    ) -> Result<String> {
        self.run_turn_with_schema(
            thread_id, text, images, None, None, None, kind, preferences, memory, before_submit, after_submit,
        ).await
    }

    fn clear_desk_preference_hash(&self, thread_id: &str) {
        if let Some(thread) = self.threads.lock().unwrap().get_mut(thread_id) {
            thread.desk_preference_hash = None;
            thread.pending_preference_hash = None;
        }
    }

    pub(crate) fn partner_acted_or_asked(&self, thread_id: &str) -> bool {
        self.threads.lock().unwrap().get(thread_id).is_some_and(|t| t.acted_or_asked)
    }

    /// `schema` を渡すと、最後の返事をその JSON Schema に従わせる（turn/start の outputSchema）。
    async fn run_turn_with_schema(
        &self,
        thread_id: &str,
        text: &str,
        images: &[PathBuf],
        schema: Option<Value>,
        cancel: Option<&crate::cancellation::Cancellation>,
        steering: Option<(&mut crate::delegate::JobInput, &mut Option<String>)>,
        kind: TurnKind,
        preferences: Option<&str>,
        memory: Option<&str>,
        before_submit: impl FnOnce() -> Result<()>,
        after_submit: impl FnOnce(),
    ) -> Result<String> {
        if let Some(cancel) = cancel {
            cancel.check()?;
        }
        if !steering.as_ref().is_some_and(|(input, _)| input.paced) {
            if let Some((until, reason)) = self.usage.blocked("codex") {
                bail!("Codex は使用量の上限に近いので休んでいる（{reason}、再開できるのは Unix 時刻 {until}）。Codex に回さずに進めて。");
            }
        }
        let exec = crate::mcp::exec::Turn::default();
        let (tx, mut rx) = oneshot::channel();
        let (overrides, guidance) = {
            let mut threads = self.threads.lock().unwrap();
            let t = threads.get_mut(thread_id).context("unknown codex thread")?;
            if t.waiter.is_some() || t.compaction.is_some() {
                bail!("codex thread {thread_id} is already running a turn");
            }
            let chosen_model = t.partner.as_ref().and_then(|options| options.settings.model.as_deref())
                .or(t.observed.model.as_deref());
            anyhow::ensure!(!t.plan_only() || chosen_model.is_some(), "Codex app-server did not identify a model for Plan mode");
            before_submit()?;
            let previous = t.desk_preference_hash.take();
            let guidance = preferences.map(|preferences| {
                use sha2::{Digest, Sha256};

                let hash = (!preferences.is_empty()).then(|| Sha256::digest(preferences.as_bytes()).into());
                t.pending_preference_hash = hash;
                crate::preferences::codex_turn_guidance(preferences, hash.is_some() && hash == previous)
            });
            t.waiter = Some(tx);
            t.exec = kind.permits_exec(t.partner.is_some())
                .then(|| (kind, exec.id.clone(), exec.cancel.clone()));
            t.trusted_approval_turn = !kind.has_external_input();
            t.last_answer.clear();
            t.acted_or_asked = false;
            t.streamed.clear();
            t.relay_reply = kind.buffers_reply().then(RelayReply::default);
            t.durable_reply = matches!(kind, TurnKind::WatchWake(_));
            let overrides = t.partner.as_ref().map(|options| {
                if let Some(stats) = &mut t.stats {
                    if let Some(model) = &options.settings.model {
                        stats.model.clone_from(model);
                    }
                    stats.effort.clone_from(&options.settings.effort);
                    self.session_stats.update(&self.hub, &t.session, "codex", |s| stats.apply_metadata(s));
                }
                let restricted = kind.has_external_input() || self.hub.external_approval_input(&t.session)
                    || options.mail_enabled && !options.mode().host_access()
                         && self.hub.desk_automatic(&t.session, options.mode()).unwrap_or(false);
                options.turn_params(&self.project_dir, restricted, t.observed.model.as_deref())
            }).or_else(|| {
                let mode = t.worker_mode.filter(|mode| *mode == PermissionMode::Plan)?;
                let model = t.observed.model.as_deref()?;
                Some(json!({"collaborationMode": collaboration(mode, model, t.observed.effort.as_deref())}))
            });
            (overrides, guidance)
        };
        let started = self
            .request(
                "turn/start",
                {
                    let mut input = vec![json!({ "type": "text", "text": self.usage.context_line() })];
                    let guided = guidance.map(|guidance| format!("{text}{guidance}"));
                    input.extend(turn_input(guided.as_deref().unwrap_or(text), images));
                    if let Some(memory) = memory {
                        input.push(json!({ "type": "text", "text": memory }));
                    }
                    let mut params = json!({ "threadId": thread_id, "input": input });
                    if let Some(overrides) = overrides {
                        params.as_object_mut().unwrap().extend(overrides.as_object().unwrap().clone());
                    }
                    if let Some(schema) = schema {
                        params["outputSchema"] = schema;
                    }
                    params
                },
            )
            .await;
        let started = match started {
            Ok(started) => started,
            Err(error) => {
                if let Some(t) = self.threads.lock().unwrap().get_mut(thread_id) {
                    t.waiter = None;
                    t.exec = None;
                    t.pending_preference_hash = None;
                    t.trusted_approval_turn = false;
                    t.relay_reply = None;
                }
                return Err(error);
            }
        };
        after_submit();
        if let (Some(cancel), Some((input, deferred)), Some(turn_id)) =
            (cancel, steering, started["turn"]["id"].as_str())
        {
            loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    answer = &mut rx => return answer.context("codex turn was dropped")?,
                    Some(message) = input.recv() => {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => break,
                            result = self.steer_turn(thread_id, turn_id, &message, &[], None) => {
                                if result.is_err() {
                                    // A turn may have just ended on the app-server. Continue in the same thread.
                                    *deferred = Some(message);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(cancel) = cancel {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    if matches!(rx.try_recv(), Err(oneshot::error::TryRecvError::Empty)) {
                        // A stop can arrive before the turn/started notification.
                        let turn = started["turn"]["id"].as_str().map(String::from).or_else(|| {
                            self.threads.lock().unwrap().get(thread_id).and_then(|t| t.current_turn.clone())
                        }).context("turn/start: no id")?;
                        self.request("turn/interrupt", json!({ "threadId": thread_id, "turnId": turn })).await?;
                        let _ = rx.await;
                    }
                    return Err(crate::cancellation::Cancelled.into());
                }
                answer = &mut rx => return answer.context("codex turn was dropped")?,
            }
        }
        rx.await.context("codex turn was dropped")?
    }

    async fn steer_turn(&self, thread_id: &str, turn_id: &str, text: &str, images: &[PathBuf], memory: Option<&str>) -> Result<()> {
        let mut input = turn_input(text, images);
        if let Some(memory) = memory {
            input.push(json!({ "type": "text", "text": memory }));
        }
        self.request("turn/steer", json!({
            "threadId": thread_id,
            "expectedTurnId": turn_id,
            "input": input,
        })).await?;
        Ok(())
    }

    pub(crate) async fn steer_with_images(&self, thread_id: &str, text: &str, images: &[PathBuf]) -> Result<()> {
        let turn = self.threads.lock().unwrap().get(thread_id).and_then(|t| t.current_turn.clone())
            .context("Codex のターンは終了した")?;
        self.steer_turn(thread_id, &turn, text, images, None).await
    }

    pub(crate) async fn steer_desk(
        &self, thread_id: &str, text: &str, images: &[PathBuf], preferences: &str, memory: Option<&str>,
    ) -> Result<()> {
        // Steering can race with completion of the original turn. Its input uses a full
        // block and invalidates the original turn's candidate before submitting.
        self.clear_desk_preference_hash(thread_id);
        let input = format!("{text}{}", crate::preferences::codex_turn_guidance(preferences, false));
        let turn = self.threads.lock().unwrap().get(thread_id).and_then(|t| t.current_turn.clone())
            .context("Codex のターンは終了した")?;
        self.steer_turn(thread_id, &turn, &input, images, memory).await
    }

    pub(crate) async fn compact(
        self: &Arc<Self>, thread_id: &str, cancel: &Arc<crate::cancellation::Cancellation>,
    ) -> Result<crate::commands::ContextCounts> {
        cancel.check()?;
        let (complete, mut result) = oneshot::channel();
        {
            let mut threads = self.threads.lock().unwrap();
            let thread = threads.get_mut(thread_id).context("unknown codex thread")?;
            anyhow::ensure!(thread.waiter.is_none() && thread.compaction.is_none() && thread.current_turn.is_none(),
                "Codex は実行中");
            thread.desk_preference_hash = None;
            thread.pending_preference_hash = None;
            thread.compaction = Some(Compaction {
                complete, cancel: cancel.clone(), before: thread.stats.as_ref().and_then(|stats| stats.context_tokens),
                after: None, boundary: false,
            });
        }

        if let Err(error) = self.request("thread/compact/start", json!({ "threadId": thread_id })).await {
            if let Some(thread) = self.threads.lock().unwrap().get_mut(thread_id) {
                thread.compaction = None;
            }
            if method_unavailable(&error) {
                return Err(crate::commands::NativeCompactionUnavailable.into());
            }
            return Err(error);
        }

        tokio::select! {
            biased;
            answer = &mut result => answer.context("Codex compaction was dropped")?,
            _ = cancel.cancelled() => {
                self.interrupt(thread_id).await?;
                let _ = result.await;
                Err(crate::cancellation::Cancelled.into())
            }
        }
    }

    pub(crate) fn interruptible_threads(&self) -> std::collections::HashSet<String> {
        self.threads.lock().unwrap().iter()
            .filter(|(_, thread)| thread.current_turn.is_some()
                || thread.exec.as_ref().is_some_and(|(kind, _, _)| kind.user_conversation()))
            .map(|(id, _)| id.clone()).collect()
    }

    pub async fn interrupt(&self, thread_id: &str) -> Result<()> {
        self.cancel_recovering_approvals(Some(thread_id), None);
        let turn = self.threads.lock().unwrap().get_mut(thread_id).and_then(|t| {
            t.trusted_approval_turn = false;
            t.pending_preference_hash = None;
            if let Some((_, _, cancel)) = &t.exec {
                cancel.cancel();
            }
            t.current_turn.clone()
        });
        if let Some(turn) = turn {
            self.request("turn/interrupt", json!({ "threadId": thread_id, "turnId": turn })).await?;
        }
        Ok(())
    }

    pub(crate) async fn interrupt_for_swap(&self) -> Result<()> {
        let threads: Vec<_> = self.threads.lock().unwrap().iter()
            .filter(|(_, thread)| thread.current_turn.is_some())
            .map(|(id, _)| id.clone()).collect();
        futures_util::future::try_join_all(threads.iter().map(|id| self.interrupt(id))).await?;
        Ok(())
    }

    /// 承認要求に答える。`decision` は "accept" / "decline" など app-server の値そのまま。
    pub async fn resolve(&self, request_id: &str, decision: &str, automatic: bool) -> Result<bool> {
        let pending = {
            let mut approvals = self.approvals.lock().unwrap();
            if let Some(approval) = approvals.get(request_id) {
                if !matches!(approval.response, ApprovalResponse::CommandOrPermission(_)) {
                    anyhow::ensure!(matches!(decision, "accept" | "decline" | "cancel"), "Expected a request decision");
                } else if request_id.starts_with(WORKER_APPROVAL_PREFIX) {
                    anyhow::ensure!(matches!(decision, "accept" | "decline"), "Worker approvals are for a single request");
                }
            }
            if approvals.get(request_id).is_some_and(|approval| {
                automatic && approval.human_only
                    || approval.sweepable && !self.hub.claim_legacy_approval(request_id)
            }) {
                return Ok(false);
            }
            approvals.remove(request_id)
        };
        let Some(pending) = pending else { return Ok(false) };
        if let Err(error) = self.write(pending.response.message(pending.rpc_id, decision)).await {
            self.approval_cancelled(request_id.into());
            return Err(error);
        }
        Ok(true)
    }

    fn approval_cancelled(&self, request_id: String) {
        self.hub.publish(ServerEvent::ApprovalResolved {
            request_id, decision: "cancelled".into(), automatic: false,
        });
    }

    fn cancel_recovering_approvals(&self, thread: Option<&str>, rpc_id: Option<&Value>) {
        let rpc_id = rpc_id.map(Value::to_string);
        self.recovering_approvals.lock().unwrap().retain(|id, (owner, cancel)| {
            let matches = thread.is_none_or(|thread| owner == thread)
                && rpc_id.as_ref().is_none_or(|rpc_id| id == rpc_id);
            if matches {
                cancel.cancel();
            }
            !matches
        });
    }

    fn cancel_approvals(&self, thread: Option<&str>, rpc_id: Option<&Value>) {
        self.cancel_recovering_approvals(thread, rpc_id);
        self.approvals.lock().unwrap().retain(|request, approval| {
            let matches = thread.is_none_or(|thread| approval.thread_id == thread)
                && rpc_id.is_none_or(|id| &approval.rpc_id == id);
            if matches && (!approval.sweepable || self.hub.claim_legacy_approval(request)) {
                self.approval_cancelled(request.clone());
            }
            !matches
        });
    }

    fn register_approval(
        self: &Arc<Self>, thread_id: &str, rpc_id: Value, summary: fuzukue_proto::LocalizedMessage,
        response: ApprovalResponse, full: Option<crate::hub::approval_store::Registration>,
    ) -> Result<crate::hub::approval_store::FullAuthorization> {
        use crate::hub::approval_store::FullAuthorization::*;
        let threads = self.threads.lock().unwrap();
        let thread = threads.get(thread_id);
        let interactive = !matches!(response, ApprovalResponse::CommandOrPermission(_));
        if thread.is_none() && !interactive {
            return Ok(AlreadyConsumed);
        }
        let mut approvals = self.approvals.lock().unwrap();
        if approvals.values().any(|pending| pending.rpc_id == rpc_id) {
            tracing::warn!(%rpc_id, "Codex reused a pending approval RPC ID");
            return Ok(AlreadyConsumed);
        }
        let (session, parent_tool_use) = match thread {
            Some(thread) => (thread.session.clone(), thread.parent_tool_use.clone()),
            None => self.request_context.lock().unwrap().clone().unwrap_or_default(),
        };
        let worker = parent_tool_use.is_some();
        let actor = Actor::Codex { thread_id: thread_id.into(), parent_tool_use };
        // Unbound requests are resolved by looking in both worker and desk backends.
        let prefix = if worker || thread.is_none() { WORKER_APPROVAL_PREFIX } else { "codex-" };
        let request_id = format!("{prefix}{}", crate::mail::session_key());
        let alive = Arc::new(());
        let event = ServerEvent::ApprovalRequested {
            session, request_id: request_id.clone(), actor,
            summary: crate::l10n::render(fuzukue_i18n::Locale::JAPANESE, &summary), localized: Some(summary), requester_description: None, shell_directory: None, shell_prefix: None,
        };
        let sweepable = full.is_some();
        if let Some(registration) = full {
            let backend = Arc::downgrade(self);
            let resume_id = request_id.clone();
            let reply_id = rpc_id.clone();
            let ApprovalResponse::CommandOrPermission(reply_permissions) = &response else { unreachable!() };
            let reply_permissions = reply_permissions.clone();
            let runtime = tokio::runtime::Handle::current();
            let authorization = self.hub.publish_sweepable_approval(event, Arc::downgrade(&alive), registration, move |granted| {
                runtime.spawn(async move {
                    if let Some(backend) = backend.upgrade() {
                        backend.finish_full_approval(&resume_id, reply_id, reply_permissions, granted).await;
                    }
                });
            })?;
            if authorization != Human {
                return Ok(authorization);
            }
        } else {
            self.hub.publish_local_approval(event, &alive);
        }
        approvals.insert(request_id, PendingApproval {
            rpc_id, thread_id: thread_id.into(),
            human_only: interactive || worker || thread.is_some_and(|thread| thread.partner.is_some()),
            response, sweepable, _alive: alive,
        });
        Ok(Human)
    }

    async fn finish_full_approval(&self, request: &str, rpc_id: Value, permissions: Option<Value>, granted: bool) {
        self.approvals.lock().unwrap().remove(request);
        let result = approval_result(permissions, if granted { "accept" } else { "decline" });
        if let Err(error) = self.write(json!({ "jsonrpc": "2.0", "id": rpc_id, "result": result })).await {
            tracing::warn!(%error, request, "Could not deliver a full approval to Codex");
        }
    }

    fn thread_context(&self, thread_id: &str) -> Option<(String, Actor, bool)> {
        let threads = self.threads.lock().unwrap();
        let t = threads.get(thread_id)?;
        Some((
            t.session.clone(),
            Actor::Codex { thread_id: thread_id.into(), parent_tool_use: t.parent_tool_use.clone() },
            t.read_only,
        ))
    }

    async fn dispatch(self: &Arc<Self>, v: Value) {
        *self.last_activity.lock().unwrap() = std::time::Instant::now();
        let method = v["method"].as_str();
        match (method, v.get("id")) {
            // 自分の要求への応答
            (None, Some(id)) => {
                let Some(id) = id.as_u64() else { return };
                if let Some(tx) = self.pending.lock().unwrap().remove(&id) {
                    let r = match v.get("error") {
                        Some(e) => Err(e.to_string()),
                        None => Ok(v["result"].clone()),
                    };
                    let _ = tx.send(r);
                }
            }
            // app-server からの要求（承認など）
            (Some(m), Some(id)) => self.on_server_request(m, id.clone(), &v["params"]).await,
            (Some(m), None) => self.on_notification(m, &v["params"]),
            _ => {}
        }
    }

    /// The request as the guard reads it, with the paths a patch changes.
    fn guard_input(&self, thread_id: &str, method: &str, params: &Value) -> Value {
        let mut input = params.clone();
        if method != "item/fileChange/requestApproval" {
            return input;
        }
        let threads = self.threads.lock().unwrap();
        let Some((thread, object)) = threads.get(thread_id).zip(input.as_object_mut()) else { return input };
        if let Some(changes) = params["itemId"].as_str().and_then(|item| thread.file_changes.get(item)) {
            object.insert("changes".into(), changes.clone());
        }
        if let Some(cwd) = &thread.cwd {
            object.entry("cwd").or_insert_with(|| json!(cwd));
        }
        input
    }

    async fn on_server_request(self: &Arc<Self>, method: &str, id: Value, p: &Value) {
        let thread_id = p["threadId"].as_str().unwrap_or("");
        match method {
            "item/tool/requestUserInput" => {
                self.request_user_input(id, thread_id, p);
                return;
            }
            "mcpServer/elicitation/request" => {
                self.request_elicitation(id, thread_id, p);
                return;
            }
            _ => {}
        }
        if !matches!(method,
            "item/commandExecution/requestApproval"
                | "item/fileChange/requestApproval"
                | "item/permissions/requestApproval"
        ) {
            self.request_unsupported(method, id, thread_id, None, false);
            return;
        }
        let (plan, allow_all) = self.threads.lock().unwrap().get(thread_id).map_or((false, false), |thread| {
            let fallback = thread.partner.as_ref().map(PartnerOptions::mode).or(thread.worker_mode);
            let mode = fallback.map(|launch| crate::full_approval::request_mode(launch,
                self.hub.role_settings(&thread.session).map(|(settings, _)| settings.permission_mode)));
            let trusted = if thread.partner.is_some() {
                thread.trusted_approval_turn
            } else {
                !thread.worker_external_approval && !thread.worker_external_message.load(Ordering::Acquire)
            };
            let allow_all = !thread.read_only && trusted && !self.hub.external_approval_input(&thread.session)
                && mode.is_some_and(PermissionMode::host_access);
            (mode == Some(PermissionMode::Plan) || !allow_all && thread.plan_only(), allow_all)
        });
        let thread = self.thread_context(thread_id);
        let attachment_inspection = if let ("item/commandExecution/requestApproval", Some((session, _, false))) = (method, &thread) {
            crate::attachment_approval::codex(&self.hub, session, p).await
        } else {
            false
        };
        if plan && !attachment_inspection {
            let permissions = (method == "item/permissions/requestApproval").then(|| p["permissions"].clone());
            let result = approval_result(permissions, "decline");
            let _ = self.write(json!({"jsonrpc": "2.0", "id": id, "result": result})).await;
            return;
        }
        if matches!(thread, Some((_, _, true))) {
            tracing::debug!(thread_id, method, params = %p, "Codex reviewer request");
        }
        let mut guard_input = self.guard_input(thread_id, method, p);
        if allow_all && method == "item/commandExecution/requestApproval" {
            let threads = self.threads.lock().unwrap();
            if let Some((cwd, input)) = threads.get(thread_id).and_then(|thread| thread.cwd.as_ref())
                .zip(guard_input.as_object_mut())
            {
                input.entry("cwd").or_insert_with(|| json!(cwd));
            }
        }
        if !allow_all && method == "item/fileChange/requestApproval"
            && matches!(&thread, Some((_, Actor::Codex { parent_tool_use: Some(_), .. }, _)))
        {
            let cwd = guard_input["cwd"].as_str().map(Path::new).unwrap_or(&self.project_dir);
            let protected = patch_paths(&guard_input["changes"]).any(|path| {
                let path = cwd.join(path);
                crate::preferences::protected_write(&path)
                    || crate::worker_scope::resolve(&path).is_ok_and(|path| crate::preferences::protected_write(&path))
            });
            if protected {
                let _ = self.write(json!({"jsonrpc": "2.0", "id": id, "result": {"decision": "decline"}})).await;
                return;
            }
        }
        let mut reason = p["reason"].as_str().map(|reason| format!(" · {reason}")).unwrap_or_default();
        let guarded = self.hub.guarded_for_mode(method, &guard_input, allow_all);
        if method == "item/commandExecution/requestApproval" && guarded.is_some_and(|reason| reason.may_push()) {
            if let Some(state) = self.hub.state_dir() {
                reason.push_str(&crate::privacy_findings::push_note(&self.project_dir, &state).await);
            }
        }
        let permissions = (method == "item/permissions/requestApproval" && matches!(&thread, Some((_, _, false))))
            .then(|| p["permissions"].clone());
        let summary = match method {
            "item/commandExecution/requestApproval" => Some(fuzukue_proto::LocalizedMessage::new(
                "approval-run-command",
                [("command", p["command"].as_str().unwrap_or("?").into()), ("reason", reason)],
            )),
            "item/fileChange/requestApproval" => Some(fuzukue_proto::LocalizedMessage::new(
                "approval-change-files", [("reason", reason)],
            )),
            "item/permissions/requestApproval" if permissions.is_some() => Some(fuzukue_proto::LocalizedMessage::new(
                "approval-grant-turn-permissions", [("permissions", p["permissions"].to_string()), ("reason", reason)],
            )),
            _ => None,
        };
        if let (Some((session, Actor::Codex { parent_tool_use, .. }, false)), Some(tool)) = (&thread, match method {
            "item/commandExecution/requestApproval" => Some("exec"),
            "item/fileChange/requestApproval" => Some("apply_patch"),
            _ => None,
        }) {
            if self.hub.record_tool_call(session, parent_tool_use.as_deref(), tool, p["itemId"].as_str()).is_some() {
                let _ = self.write(json!({"jsonrpc": "2.0", "id": id, "result": {"decision": "decline"}})).await;
                return;
            }
        }
        if attachment_inspection {
            let result = approval_result(None, "accept");
            let _ = self.write(json!({"jsonrpc": "2.0", "id": id, "result": result})).await;
            return;
        }
        let mut full = None;
        if let (Some(_), Some((session, Actor::Codex { parent_tool_use: Some(job), .. }, false))) = (&summary, &thread) {
            let external = self.threads.lock().unwrap().get(thread_id)
                .is_some_and(|thread| thread.worker_external_approval
                    || thread.worker_external_message.load(Ordering::Acquire));
            let request = format!("{thread_id}:{id}");
            let mut registration = crate::full_approval::worker_registration(session, job, "codex", method, &request, p);
            registration.tool_item = p["itemId"].as_str().map(str::to_owned);
            if external || guarded.is_some() {
                crate::full_approval::require_person(&mut registration);
            }
            full = Some(registration);
        }
        if let (Some(_), Some((session, Actor::Codex { parent_tool_use: None, .. }, false))) = (&summary, &thread) {
            let trusted = self.threads.lock().unwrap().get(thread_id)
                .is_some_and(|thread| thread.partner.is_some() && thread.trusted_approval_turn);
            if trusted && !self.hub.external_approval_input(session) && guarded.is_none() {
                let mut registration = crate::full_approval::desk_registration(session, "codex", method, &format!("{thread_id}:{id}"), p);
                registration.tool_item = p["itemId"].as_str().map(str::to_owned);
                full = Some(registration);
            }
        }
        match (summary, thread) {
            (Some(_), Some((_, _, true))) => {
                let _ = self.write(json!({ "jsonrpc": "2.0", "id": id, "result": { "decision": "decline" } })).await;
            }
            (Some(summary), Some((_, _, false))) => {
                self.answer_approval_request(thread_id, id, summary, permissions, full).await;
            }
            _ => {
                self.request_unsupported(method, id, thread_id, None, false);
            }
        }
    }

    async fn answer_approval_request(
        self: &Arc<Self>, thread_id: &str, id: Value, summary: fuzukue_proto::LocalizedMessage,
        permissions: Option<Value>, full: Option<crate::hub::approval_store::Registration>,
    ) {
        use crate::hub::approval_store::{ApprovalRecovering, FullAuthorization::*};
        let key = id.to_string();
        if self.recovering_approvals.lock().unwrap().contains_key(&key) {
            return;
        }
        let response = ApprovalResponse::CommandOrPermission(permissions.clone());
        let reply = match self.register_approval(thread_id, id.clone(), summary.clone(), response, full.clone()) {
            Ok(Human | AlreadyConsumed) => return,
            Ok(Granted) => json!({"jsonrpc": "2.0", "id": id, "result": approval_result(permissions, "accept")}),
            Err(error) if error.is::<ApprovalRecovering>() => {
                let cancel = Arc::new(crate::cancellation::Cancellation::default());
                self.recovering_approvals.lock().unwrap().insert(key.clone(), (thread_id.into(), cancel.clone()));
                let thread_id = thread_id.to_owned();
                let backend = Arc::downgrade(self);
                let hub = self.hub.clone();
                tokio::spawn(async move {
                    let attempt = hub.after_approval_recovery(|| async {
                        hub.check_approval_recovery()?;
                        let Some(backend) = backend.upgrade() else { return Ok(None) };
                        let mut recovering = backend.recovering_approvals.lock().unwrap();
                        if cancel.check().is_err() {
                            return Ok(None);
                        }
                        let response = ApprovalResponse::CommandOrPermission(permissions.clone());
                        let mut full = full.clone();
                        if let Some(registration) = &mut full {
                            let trusted = backend.threads.lock().unwrap().get(&thread_id).is_some_and(|thread| {
                                if thread.parent_tool_use.is_some() {
                                    !thread.worker_external_approval && !thread.worker_external_message.load(Ordering::Acquire)
                                } else {
                                    thread.partner.is_some() && thread.trusted_approval_turn
                                }
                            });
                            if !trusted {
                                crate::full_approval::require_person(registration);
                            }
                        }
                        let authorization = backend.register_approval(&thread_id, id.clone(), summary.clone(), response, full)?;
                        recovering.remove(&key);
                        Ok(Some(authorization))
                    });
                    let result = tokio::select! {
                        biased;
                        _ = cancel.cancelled() => return,
                        result = attempt => result,
                    };
                    let reply = match result {
                        Ok(Some(Granted)) => json!({
                            "jsonrpc": "2.0", "id": id, "result": approval_result(permissions, "accept")
                        }),
                        Ok(_) => return,
                        Err(error) => {
                            tracing::warn!(%error, %thread_id, "Could not complete Codex approval after recovery");
                            let Some(backend) = backend.upgrade() else { return };
                            let mut recovering = backend.recovering_approvals.lock().unwrap();
                            if cancel.check().is_err() {
                                return;
                            }
                            recovering.remove(&key);
                            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": error.to_string()}})
                        }
                    };
                    if let Some(backend) = backend.upgrade() {
                        let _ = backend.write(reply).await;
                    }
                });
                return;
            }
            Err(error) => {
                tracing::warn!(%error, thread_id, "Codex approval could not be registered");
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": error.to_string()}})
            }
        };
        let _ = self.write(reply).await;
    }

    fn request_elicitation(self: &Arc<Self>, id: Value, thread_id: &str, params: &Value) {
        const METHOD: &str = "mcpServer/elicitation/request";
        let server = params["serverName"].as_str().unwrap_or("MCP");
        let message = params["message"].as_str().or_else(|| params["description"].as_str()).unwrap_or("");
        let response = match params["mode"].as_str() {
            Some("form" | "openai/form" | "openaiForm") => match elicitation::Form::parse(params) {
                Ok(form) if form.questions.is_empty() => Some((message.to_owned(), Some(json!({})))),
                Ok(form) => {
                    let mut threads = self.threads.lock().unwrap();
                    if let Some(thread) = threads.get_mut(thread_id) {
                        thread.acted_or_asked = true;
                        let actor = Actor::Codex { thread_id: thread_id.into(), parent_tool_use: thread.parent_tool_use.clone() };
                        let receiver = self.hub.ask_form(thread.session.clone(), actor, id.clone(), form);
                        self.send_question_reply(id, receiver, elicitation::form_response);
                        return;
                    }
                    None
                }
                Err(error) => {
                    tracing::warn!(%error, thread_id, "Invalid Codex MCP elicitation form");
                    None
                }
            },
            Some("url") => params["url"].as_str().map(|url| (format!("{message}\n{url}"), None)),
            _ => None,
        };
        if let Some((message, content)) = response {
            let summary = fuzukue_proto::LocalizedMessage::new(
                "approval-codex-mcp-elicitation", [("server", server.into()), ("message", message)],
            );
            self.register_interactive_request(thread_id, id, summary, ApprovalResponse::Elicitation(content));
        } else {
            let detail = format!("{server} · {message}");
            self.request_unsupported(METHOD, id, thread_id, Some(detail), true);
        }
    }

    fn request_unsupported(
        self: &Arc<Self>, method: &str, id: Value, thread_id: &str, detail: Option<String>, elicitation: bool,
    ) {
        tracing::warn!(method, thread_id, "Unhandled Codex server request");
        let summary = fuzukue_proto::LocalizedMessage::new(
            "approval-codex-unsupported-request",
            [("method", method.into()), ("detail", detail.map(|detail| format!("\n{detail}")).unwrap_or_default())],
        );
        self.register_interactive_request(thread_id, id, summary, ApprovalResponse::Unsupported {
            method: method.into(), elicitation,
        });
    }

    fn register_interactive_request(
        self: &Arc<Self>, thread_id: &str, id: Value, summary: fuzukue_proto::LocalizedMessage, response: ApprovalResponse,
    ) {
        if let Err(error) = self.register_approval(thread_id, id, summary, response, None) {
            tracing::warn!(%error, thread_id, "Codex request card could not be registered");
        }
    }

    fn request_user_input(self: &Arc<Self>, id: Value, thread_id: &str, params: &Value) {
        const METHOD: &str = "item/tool/requestUserInput";
        if params["isBlocking"] == false {
            self.request_unsupported(METHOD, id, thread_id, Some("Asynchronous question".into()), false);
            return;
        }
        let Ok(questions) = crate::questions::parse(params, false) else {
            self.request_unsupported(METHOD, id, thread_id, Some("Invalid question".into()), false);
            return;
        };
        let receiver = {
            let mut threads = self.threads.lock().unwrap();
            threads.get_mut(thread_id).filter(|thread| !thread.read_only).map(|thread| {
                thread.acted_or_asked = true;
                let actor = Actor::Codex { thread_id: thread_id.into(), parent_tool_use: thread.parent_tool_use.clone() };
                self.hub.ask_question(thread.session.clone(), actor, id.clone(), questions)
            })
        };
        let Some(receiver) = receiver else {
            self.request_unsupported(METHOD, id, thread_id, Some("Question has no writable thread".into()), false);
            return;
        };
        self.send_question_reply(id, receiver, crate::questions::codex_response);
    }

    fn send_question_reply(
        self: &Arc<Self>, id: Value, receiver: oneshot::Receiver<crate::questions::QuestionReply>,
        response: fn(Value, crate::questions::QuestionReply) -> Value,
    ) {
        let codex = Arc::downgrade(self);
        tokio::spawn(async move {
            let Ok(reply) = receiver.await else { return };
            let Some(codex) = codex.upgrade() else { return };
            if codex.write(response(id, reply)).await.is_err() {
                tracing::warn!("Could not write Codex question response");
            }
        });
    }

    fn cancel_all_questions(&self) {
        for (id, info) in self.threads.lock().unwrap().iter() {
            self.hub.cancel_questions(&info.session, &Actor::Codex {
                thread_id: id.clone(), parent_tool_use: info.parent_tool_use.clone(),
            }, None);
        }
    }

    fn compaction_event(self: &Arc<Self>, id: &str, method: &str, params: &Value) -> bool {
        let mut threads = self.threads.lock().unwrap();
        let Some(thread) = threads.get_mut(id) else { return false };
        let Some(compaction) = &mut thread.compaction else { return false };
        match method {
            "turn/started" => {
                thread.current_turn = params["turn"]["id"].as_str().map(String::from);
                if compaction.cancel.check().is_err() {
                    let codex = self.clone();
                    let id = id.to_owned();
                    tokio::spawn(async move { let _ = codex.interrupt(&id).await; });
                }
            }
            "item/completed" if params["item"]["type"] == "contextCompaction" => {
                compaction.boundary = true;
            }
            "thread/compacted" => compaction.boundary = true,
            "thread/tokenUsage/updated" => {
                compaction.after = params["tokenUsage"]["last"]["inputTokens"].as_u64()
                    .or(compaction.after);
            }
            "turn/completed" => {
                let compaction = thread.compaction.take().unwrap();
                thread.current_turn = None;
                let result = match params["turn"]["status"].as_str() {
                    Some("interrupted") => Err(crate::cancellation::Cancelled.into()),
                    Some("completed") if compaction.boundary => Ok((compaction.before, compaction.after)),
                    _ => Err(anyhow!("{}", params["turn"]["error"]["message"].as_str().unwrap_or("Codex の圧縮が完了しなかった"))),
                };
                let _ = compaction.complete.send(result);
            }
            _ => {}
        }
        true
    }

    fn on_notification(self: &Arc<Self>, method: &str, p: &Value) {
        if method == "account/rateLimits/updated" {
            self.usage.update_codex(&p["rateLimits"]);
            return;
        }
        if method == "turn/completed" {
            let turn = &p["turn"];
            if turn["status"] == "completed" {
                self.usage.authenticated(AgentBackend::Codex);
            } else if turn["error"]["message"].as_str().is_some_and(crate::usage::login_required) {
                self.usage.issue(AgentBackend::Codex, UsageIssue::LoginRequired);
            }
        }
        let thread_id = p["threadId"].as_str().unwrap_or("");
        if method == "serverRequest/resolved" {
            if let Some(id) = p.get("requestId") {
                if let Some((session, actor, _)) = self.thread_context(thread_id) {
                    self.hub.cancel_questions(&session, &actor, Some(id));
                }
                self.cancel_approvals(None, Some(id));
            }
            return;
        }
        let Some((session, actor, read_only)) = self.thread_context(thread_id) else { return };
        if matches!(method, "thread/closed" | "thread/compacted" | "thread/reverted")
            || (method == "item/completed" && p["item"]["type"] == "contextCompaction")
        {
            self.clear_desk_preference_hash(thread_id);
        }
        match method {
            "turn/completed" | "thread/closed" => {
                self.hub.cancel_questions(&session, &actor, None);
                self.cancel_approvals(Some(thread_id), None);
            }
            _ => {}
        }
        if read_only {
            tracing::debug!(thread_id, method, params = %p, "Codex reviewer notification");
        }
        let item = &p["item"];
        let item_id = item["id"].as_str().unwrap_or("").to_string();
        if item["type"] == "fileChange" && !item_id.is_empty() {
            if let Some(thread) = self.threads.lock().unwrap().get_mut(thread_id) {
                if method == "item/completed" && item["status"] == "completed" {
                    thread.worker_edits.lock().unwrap().extend(patch_paths(&item["changes"]).map(str::to_owned));
                }
                match method {
                    "item/completed" => thread.file_changes.remove(&item_id),
                    _ => thread.file_changes.insert(item_id.clone(), item["changes"].clone()),
                };
            }
        }
        if method == "item/started" && !item_id.is_empty() {
            let (native, tool) = match item["type"].as_str() {
                Some("commandExecution") => (Some("exec"), Some("item/commandExecution/requestApproval")),
                Some("fileChange") => (Some("apply_patch"), Some("item/fileChange/requestApproval")),
                _ => (None, None),
            };
            let guarded = tool.is_some_and(|tool| {
                self.hub.guarded(tool, &self.guard_input(thread_id, tool, item)).is_some()
            });
            let full = self.threads.lock().unwrap().get(thread_id)
                .is_some_and(|thread| thread.worker_mode.is_some_and(PermissionMode::host_access));
            // An operation that needs a person is recorded by that decision alone.
            if full && !guarded {
                if let (Some(tool), Actor::Codex { parent_tool_use: Some(job), .. }) = (native, &actor) {
                    crate::full_approval::observe_worker_tool(&self.hub, &session, job, "codex", tool, &item_id);
                }
            }
            if !read_only && matches!(&actor, Actor::Codex { parent_tool_use: None, .. }) {
                let trusted = self.threads.lock().unwrap().get(thread_id)
                    .is_some_and(|thread| thread.partner.is_some() && thread.trusted_approval_turn);
                if let Some(tool) = tool.filter(|_| trusted && !guarded && !self.hub.external_approval_input(&session)) {
                    let mut request = crate::full_approval::desk_registration(&session, "codex", tool, &item_id, item);
                    request.tool_item = Some(item_id.clone());
                    self.hub.observe_native_approval(request);
                }
            }
        }
        let delegated = matches!(&actor, Actor::Codex { parent_tool_use: Some(job), .. }
            if job.starts_with(fuzukue_proto::DELEGATE_JOB));
        let plan = matches!(method, "item/plan/delta" | "item/completed")
            && self.threads.lock().unwrap().get(thread_id).is_some_and(ThreadInfo::plan_only);
        if !read_only && !delegated
            && matches!(method, "item/started" | "item/completed" | "turn/completed" | "thread/reverted")
        {
            if let Some(thread) = self.threads.lock().unwrap().get_mut(thread_id) {
                thread.background_commands.observe(method, p);
            }
        }
        if TurnUsage::enabled() && matches!(&actor, Actor::Codex { parent_tool_use: None, .. })
            && matches!(method, "thread/tokenUsage/updated" | "turn/started" | "turn/completed" |
                "thread/compacted" | "thread/reverted" | "item/completed")
        {
            if let Some(thread) = self.threads.lock().unwrap().get_mut(thread_id) {
                let current = thread.current_turn.as_deref();
                if let Some(stats) = &mut thread.stats {
                    match method {
                        "thread/tokenUsage/updated" if current.is_none() ||
                            current == p["turnId"].as_str() => {
                            stats.usage.observe(&p["tokenUsage"], current.is_some());
                        }
                        "turn/started" if current != p["turn"]["id"].as_str() => {
                            stats.usage.finish();
                        }
                        "turn/completed" if current.is_some() && current == p["turn"]["id"].as_str() => {
                            stats.usage.finish().log(AgentBackend::Codex);
                        }
                        "thread/compacted" | "item/completed" if current.is_some() && !stats.usage.compacted &&
                            (method == "thread/compacted" || p["item"]["type"] == "contextCompaction") => {
                            stats.usage.compacted = true;
                            stats.usage.context_tokens = None;
                        }
                        "thread/reverted" => stats.usage = CodexTurnUsage::default(),
                        _ => {}
                    }
                }
            }
        }
        if self.compaction_event(thread_id, method, p) && method != "thread/tokenUsage/updated" {
            return;
        }
        if !read_only && !item_id.is_empty() && matches!(method, "item/started" | "item/completed") {
            let name = match item["type"].as_str() {
                // Count local MCP calls at HTTP dispatch, including calls nested inside code tools.
                Some("mcpToolCall") if item["server"] != crate::mcp::SERVER_NAME =>
                    Some(format!("{}.{}", item["server"].as_str().unwrap_or("?"), item["tool"].as_str().unwrap_or("?"))),
                Some("commandExecution") => Some("exec".into()),
                Some("fileChange") => Some("apply_patch".into()),
                Some("dynamicToolCall" | "webSearch" | "imageView" | "imageGeneration" | "collabAgentToolCall") =>
                    item["type"].as_str().map(str::to_owned),
                _ => None,
            };
            if let (Some(name), Actor::Codex { parent_tool_use, .. }) = (name, &actor) {
                self.hub.record_tool_call(&session, parent_tool_use.as_deref(), &name, Some(&item_id));
            }
        }
        // Plan calls are hidden from the timeline, so observe the raw item.
        if matches!(method, "item/started" | "item/completed")
            && item["type"] == "mcpToolCall" && item["server"] == crate::mcp::SERVER_NAME
            && item["tool"].as_str().is_some_and(crate::front_desk::is_work_tool)
        {
            if let Some(t) = self.threads.lock().unwrap().get_mut(thread_id) {
                t.acted_or_asked = true;
            }
        }
        match method {
            "thread/tokenUsage/updated" => {
                if let Some(t) = self.threads.lock().unwrap().get_mut(thread_id) {
                    let total = &p["tokenUsage"]["total"];
                    if let Some(tokens) = total["totalTokens"].as_u64().or_else(|| {
                        Some(total["inputTokens"].as_u64()?.saturating_add(total["outputTokens"].as_u64()?))
                    }) {
                        t.observed.tokens = Some(tokens);
                    }
                    if let Some(stats) = &mut t.stats {
                        self.session_stats.update(&self.hub, &session, "codex", |current| {
                            stats.update_usage(current, &p["tokenUsage"]);
                        });
                    }
                }
            }
            "turn/started" => {
                if let Some(t) = self.threads.lock().unwrap().get_mut(thread_id) {
                    t.current_turn = p["turn"]["id"].as_str().map(String::from);
                }
            }
            "turn/plan/updated" if delegated => {
                let mut text = String::from("**作業計画**\n");
                if let Some(explanation) = p["explanation"].as_str().filter(|s| !s.is_empty()) {
                    text.push_str(&format!("\n{explanation}\n"));
                }
                for step in p["plan"].as_array().into_iter().flatten() {
                    let Some(description) = step["step"].as_str() else { continue };
                    let status = match step["status"].as_str() {
                        Some("completed") => "完了",
                        Some("inProgress") => "作業中",
                        _ => "未着手",
                    };
                    text.push_str(&format!("\n- {status} · {description}"));
                }
                self.hub.publish(ServerEvent::TextDelta {
                    session, item: format!("plan:{}", crate::mail::session_key()), actor, text,
                });
            }
            "item/agentMessage/delta" | "item/reasoning/summaryTextDelta" | "item/plan/delta"
                if !read_only && (method != "item/plan/delta" || delegated || plan) => {
                let item = p["itemId"].as_str().unwrap_or("");
                let summary = method == "item/reasoning/summaryTextDelta";
                let item = if summary {
                    format!("{item}:summary:{}", p["summaryIndex"].as_u64().unwrap_or(0))
                } else if method == "item/plan/delta" {
                    format!("plan:{item}")
                } else {
                    item.into()
                };
                let delta = p["delta"].as_str().unwrap_or("");
                let first = {
                    let mut threads = self.threads.lock().unwrap();
                    let Some(t) = threads.get_mut(thread_id) else { return };
                    if t.bounded_edit && method == "item/agentMessage/delta" {
                        return;
                    }
                    let first = t.streamed.insert(item.clone());
                    if let Some(reply) = &mut t.relay_reply {
                        if !summary {
                            reply.push(item, delta.into());
                        }
                        return;
                    }
                    first
                };
                let text = if summary && first { format!("考え方の要約\n\n{delta}") } else { delta.into() };
                self.hub.publish(ServerEvent::TextDelta { session, item, actor, text });
            }
            "item/started" | "item/completed"
                if item["type"] == "mcpToolCall" && item["server"] == crate::mcp::SERVER_NAME
                    && matches!(item["tool"].as_str(), Some("plan" | "replan" | "consult")) => {}
            "item/started" if !read_only => match item["type"].as_str() {
                Some("commandExecution") => self.hub.publish(ServerEvent::ToolCall {
                    session,
                    item: item_id,
                    actor,
                    name: "exec".into(),
                    input: json!({ "command": item["command"] }),
                }),
                Some("mcpToolCall") => self.hub.publish(ServerEvent::ToolCall {
                    session,
                    item: item_id,
                    actor,
                    name: format!("{}.{}", item["server"].as_str().unwrap_or("?"), item["tool"].as_str().unwrap_or("?")),
                    input: item["arguments"].clone(),
                }),
                _ => {}
            },
            "item/completed" if item["type"] == "agentMessage" => {
                let text = item["text"].as_str().unwrap_or("");
                let streamed = {
                    let mut threads = self.threads.lock().unwrap();
                    let Some(t) = threads.get_mut(thread_id) else { return };
                    if t.partner.is_some() {
                        t.acted_or_asked |= crate::front_desk::asks_question(text);
                    }
                    if item["phase"].is_null() || item["phase"] == "final_answer" {
                        t.last_answer = text.into();
                        if t.bounded_edit {
                            return;
                        }
                    }
                    let streamed = t.streamed.contains(&item_id);
                    if let Some(reply) = &mut t.relay_reply {
                        if !streamed {
                            reply.push(item_id, text.into());
                        }
                        return;
                    }
                    streamed
                };
                if !read_only && !streamed && !text.is_empty() {
                    self.hub.publish(ServerEvent::TextDelta {
                        session, item: item_id, actor, text: text.into(),
                    });
                }
            }
            "item/completed" if !read_only => match item["type"].as_str() {
                Some("plan") if delegated || plan => {
                    let item_id = format!("plan:{item_id}");
                    let Some(text) = item["text"].as_str().filter(|text| !text.is_empty()) else { return };
                    let streamed = {
                        let mut threads = self.threads.lock().unwrap();
                        let Some(t) = threads.get_mut(thread_id) else { return };
                        if plan && t.last_answer.is_empty() {
                            t.last_answer = text.into();
                        }
                        let streamed = t.streamed.contains(&item_id);
                        if let Some(reply) = &mut t.relay_reply {
                            if !streamed {
                                reply.push(item_id, text.into());
                            }
                            return;
                        }
                        streamed
                    };
                    if !streamed {
                        self.hub.publish(ServerEvent::TextDelta { session, item: item_id, actor, text: text.into() });
                    }
                }
                Some("reasoning") => {
                    if self.threads.lock().unwrap().get(thread_id).is_some_and(|t| t.relay_reply.is_some()) {
                        return;
                    }
                    for (index, text) in item["summary"].as_array().into_iter().flatten().enumerate() {
                        let Some(text) = text.as_str() else { continue };
                        let item = format!("{item_id}:summary:{index}");
                        let streamed = self.threads.lock().unwrap().get(thread_id)
                            .is_some_and(|t| t.streamed.contains(&item));
                        if !streamed {
                            self.hub.publish(ServerEvent::TextDelta {
                                session: session.clone(), item, actor: actor.clone(), text: format!("考え方の要約\n\n{text}"),
                            });
                        }
                    }
                }

                Some("commandExecution") => self.hub.publish(ServerEvent::ToolResult {
                    session,
                    item: item_id,
                    ok: item["exitCode"].as_i64() == Some(0),
                    output: truncate(item["aggregatedOutput"].as_str().unwrap_or("")),
                    images: Vec::new(),
                }),
                Some("mcpToolCall") => {
                    let result = &item["result"];
                    let error = &item["error"];
                    let parts = result["content"].as_array();
                    let (output, images) = parts.and_then(|parts| {
                        self.hub.collect_tool_images(parts, truncate)
                    }).unwrap_or_else(|| {
                        let output = if !error.is_null() {
                            error.as_str().or_else(|| error["message"].as_str())
                                .unwrap_or("MCP tool call failed").to_owned()
                        } else if item["server"] == crate::mcp::SERVER_NAME
                            && matches!(item["tool"].as_str(), Some(crate::capture::CAPTURE | "build_papers"))
                        {
                            parts.map(|parts| crate::capture::text_blocks(parts)).unwrap_or_default()
                        } else {
                            result.to_string()
                        };
                        (truncate(&output), Vec::new())
                    });
                    let bounded_edit = delegated && self.threads.lock().unwrap().get(thread_id)
                        .is_some_and(|thread| thread.bounded_edit);
                    let check_failed = bounded_edit && item["server"] == crate::mcp::SERVER_NAME
                        && crate::delegate::recovery::failed_mcp_check(item["tool"].as_str().unwrap_or_default(), result);
                    self.hub.publish(ServerEvent::ToolResult {
                        session, item: item_id,
                        ok: error.is_null() && result["isError"] != true && item["status"] != "failed" && !check_failed,
                        output,
                        images,
                    });
                }
                Some("fileChange") => {
                    let changes = item["changes"].as_array().cloned().unwrap_or_default();
                    let paths: Vec<_> = changes.iter().filter_map(|c| c["path"].as_str()).collect();
                    let diff: String = changes.iter().filter_map(|c| c["diff"].as_str()).collect::<Vec<_>>().join("\n");
                    self.hub.publish(ServerEvent::ToolCall {
                        session: session.clone(),
                        item: item_id.clone(),
                        actor,
                        name: "edit".into(),
                        input: json!({ "paths": paths }),
                    });
                    self.hub.publish(ServerEvent::ToolResult {
                        session,
                        item: item_id,
                        ok: item["status"].as_str() != Some("failed"),
                        output: truncate(&diff),
                        images: Vec::new(),
                    });
                }
                _ => {}
            },
            "turn/completed" => {
                let waiter = {
                    let mut threads = self.threads.lock().unwrap();
                    threads.get_mut(thread_id).and_then(|t| {
                        t.current_turn = None;
                        let preference_hash = t.pending_preference_hash.take();
                        t.desk_preference_hash = preference_hash.filter(|_| p["turn"]["status"] == "completed");
                        t.trusted_approval_turn = false;
                        if let Some((_, _, cancel)) = t.exec.take() { cancel.cancel(); }
                        if t.stats.is_some() && t.waiter.is_some() {
                            self.session_stats.update(&self.hub, &session, "codex", |stats| {
                                stats.turns = stats.turns.saturating_add(1);
                            });
                        }
                        let result = match p["turn"]["status"].as_str() {
                            Some("interrupted") if t.durable_reply || t.partner.is_some() || t.bounded_edit => Err(crate::cancellation::Cancelled.into()),
                            Some(status) if status != "completed" && status != "interrupted" => {
                                let message = p["turn"]["error"]["message"].as_str().unwrap_or(status);
                                Err(anyhow!("Codex のターンが完了しなかった（{message}）"))
                            }
                            _ => Ok(t.last_answer.clone()),
                        };
                        let reply = t.relay_reply.take();
                        t.waiter.take().map(|w| (w, result, reply, t.durable_reply))
                    })
                };
                if !read_only && !self.threads.lock().unwrap().get(thread_id).is_some_and(|t| t.partner.is_some()) {
                    self.hub.publish(ServerEvent::TurnEnded { session: session.clone(), actor: actor.clone() });
                }
                if let Some((w, mut answer, reply, durable_reply)) = waiter {
                    if durable_reply {
                        if let (Ok(answer), Some(reply)) = (&mut answer, reply) {
                            if answer.is_empty() {
                                *answer = reply.text();
                            }
                        }
                    } else if let Some(reply) = reply {
                        reply.publish(&self.hub, &session, actor);
                        if let Ok(text) = &mut answer {
                            if front_desk::suppress_relay_reply(text) {
                                text.clear();
                            }
                        }
                    }
                    let _ = w.send(answer);
                }
            }
            _ => {}
        }
    }
}

impl Drop for Codex {
    fn drop(&mut self) {
        let _ = self.job.stop();
        self.cancel_all_questions();
        self.cancel_approvals(None, None);
    }
}

fn method_unavailable(error: &anyhow::Error) -> bool {
    let message = error.to_string();
    message.strip_prefix("thread/compact/start: ")
        .and_then(|details| serde_json::from_str::<Value>(details).ok())
        .is_some_and(|details| details["code"] == -32601
            || details["message"].as_str().is_some_and(|message| {
                let message = message.to_ascii_lowercase();
                message.contains("unknown method") || message.contains("method not found")
            }))
}

fn missing_rollout(error: &str) -> bool {
    ["no rollout", "not found", "no such thread", "unknown thread"].iter()
        .any(|message| error.to_ascii_lowercase().contains(message))
}

fn truncate(s: &str) -> String {
    if s.chars().count() <= OUTPUT_LIMIT {
        s.to_string()
    } else {
        s.chars().take(OUTPUT_LIMIT).collect::<String>() + "\n…（省略）"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn start_worker_fixture(codex: &Codex, parent: &str) -> Result<String> {
        let root = &codex.project_dir;
        let scope = crate::worker_scope::Scope::open(root, root, root)?;
        let launch = crate::delegate::WorkerLaunch {
            execution: None, scope: Some(scope), instructions: String::new(),
            mcp_url: None, key: String::new(), tools: Vec::new(),
        };
        codex.start_thread("owner", Some(parent.into()), &launch, "", PermissionMode::AcceptEdits).await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn allow_all_approval_matrix_codex() -> Result<()> {
        let project = tempfile::tempdir()?;
        let state = project.path().join("state");
        let hub = Arc::new(Hub::with_timeline(&state));
        hub.init_approval_queue("fixture".into(), &state);
        hub.load_threads(project.path(), &state);
        let session = hub.edit_threads(|store| store.create(None))?;
        let mode = PermissionMode::AllowAll;
        hub.edit_threads(|store| store.set_partner_permission(&session, mode))?;
        let fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub.clone())), Default::default()).await?;
        let scope = crate::worker_scope::Scope::open(project.path(), project.path(), project.path())?;
        let launch = crate::delegate::WorkerLaunch {
            execution: crate::worker_execution::for_mode(mode), scope: Some(scope),
            instructions: String::new(), mcp_url: None, key: String::new(), tools: Vec::new(),
        };
        let (desk, _) = codex.open_partner(&session, None, PartnerOptions {
            settings: ChatSettings { permission_mode: mode, ..Default::default() },
            context: String::new(), mcp_url: "http://127.0.0.1:1/mcp".into(), mcp_key: "key".into(),
            agent_settings: Default::default(), mail_enabled: false,
        }).await?;
        let worker = codex.start_thread(&session, Some("delegate:matrix".into()), &launch, "", mode).await?;

        for thread in [&desk, &worker] {
            let mut events = hub.subscribe(u64::MAX).1;
            let approve = async {
                let cards = crate::integration_tests::allow_all_matrix_cards(&mut events).await?;
                for id in cards {
                    assert!(!codex.resolve(&id, "accept", true).await?);
                    assert!(codex.resolve(&id, "decline", false).await?);
                }
                Ok::<_, anyhow::Error>(())
            };
            let (_, answer) = tokio::time::timeout(std::time::Duration::from_secs(15), async {
                tokio::try_join!(approve, codex.run_turn(thread, "allow-all approval matrix fixture"))
            }).await??;
            assert_eq!(answer, "Matrix complete.");
        }
        codex.close_worker(&worker).await;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn permission_modes_reach_the_codex_backend() -> Result<()> {
        let project = tempfile::tempdir()?;
        let log = project.path().join("rpc.jsonl");
        let hub = Arc::new(Hub::new());
        let mut fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        fixture.env("FUZUKUE_CODEX_FIXTURE_LOG", &log);
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub)), Default::default()).await?;
        let scope = crate::worker_scope::Scope::open(project.path(), project.path(), project.path())?;
        for mode in PermissionMode::LEVELS {
            let launch = crate::delegate::WorkerLaunch {
                execution: crate::worker_execution::for_mode(mode), scope: Some(scope.clone()),
                instructions: String::new(), mcp_url: Some("http://127.0.0.1:1/mcp".into()),
                key: "fixture-worker-key".into(), tools: crate::mcp::worker_tool_names(&[]),
            };
            let partner = PartnerOptions {
                settings: ChatSettings { permission_mode: mode, ..Default::default() },
                context: String::new(), mcp_url: "http://127.0.0.1:1/mcp".into(),
                mcp_key: String::new(), agent_settings: Default::default(), mail_enabled: false,
            };
            let (desk, _) = codex.open_partner("owner", None, partner).await?;
            let worker = codex.start_thread("owner", Some("delegate:matrix".into()), &launch, "", mode).await?;
            for thread in [&desk, &worker] {
                let answer = codex.run_turn(thread, "permission-mode matrix fixture").await?;
                assert_eq!(answer, if mode == PermissionMode::Plan { "Draft plan" } else { "Ready" });
            }
            codex.close_worker(&worker).await;
        }

        let requests: Vec<Value> = std::fs::read_to_string(log)?.lines()
            .map(serde_json::from_str).collect::<serde_json::Result<_>>()?;
        let starts = requests.iter().filter(|request| request["method"] == "thread/start");
        let turns = requests.iter().filter(|request| request["method"] == "turn/start");
        assert_eq!(starts.clone().count(), 10);
        assert_eq!(turns.clone().count(), 10);
        for (mode, ((desk, worker), (desk_turn, worker_turn))) in PermissionMode::LEVELS.into_iter()
            .zip(starts.clone().step_by(2).zip(starts.skip(1).step_by(2))
                .zip(turns.clone().step_by(2).zip(turns.skip(1).step_by(2))))
        {
            let policy = approval_policy(mode);
            assert_eq!(desk["params"]["approvalPolicy"], policy);
            let worker_policy = if mode == PermissionMode::AllowAll { json!("untrusted") } else { policy.clone() };
            assert_eq!(worker["params"]["approvalPolicy"], worker_policy);
            let mcp = &worker["params"]["config"]["mcp_servers"]["fuzukue"];
            assert!(mcp["enabled_tools"].as_array().unwrap().contains(&json!("github_issues_read")));
            assert!(!mcp["enabled_tools"].as_array().unwrap().contains(&json!("github_issue_create")));
            assert_eq!(mcp["tools"]["github_issues_read"]["approval_mode"], "approve");
            assert!(mcp["tools"]["github_issue_create"].is_null());
            assert_eq!(desk_turn["params"]["approvalsReviewer"], "user");
            assert_eq!(desk_turn["params"]["approvalPolicy"], policy);
            let desk_sandbox = match mode {
                PermissionMode::Default | PermissionMode::Plan => "readOnly",
                PermissionMode::AllowAll => "dangerFullAccess",
                _ => "workspaceWrite",
            };
            assert_eq!(desk_turn["params"]["sandboxPolicy"]["type"], desk_sandbox);
            if mode == PermissionMode::AllowAll {
                assert_eq!(desk["params"]["sandbox"], "danger-full-access");
                assert!(desk_turn["params"]["sandboxPolicy"].get("networkAccess").is_none());
            } else {
                assert_eq!(desk_turn["params"]["sandboxPolicy"]["networkAccess"], false);
            }
            assert_eq!(desk_turn["params"]["collaborationMode"]["mode"],
                if mode == PermissionMode::Plan { "plan" } else { "default" });
            if mode == PermissionMode::AllowAll {
                assert_eq!(worker["params"]["sandbox"], "danger-full-access");
            } else {
                assert_eq!(worker["params"]["permissions"], WORKER_PERMISSIONS);
                assert_eq!(worker["params"]["config"]["permissions"][WORKER_PERMISSIONS]["network"]["enabled"], false);
            }
            if mode == PermissionMode::Plan {
                assert_eq!(worker_turn["params"]["collaborationMode"]["mode"], "plan");
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn consultation_uses_explicit_mcp_approval_in_read_only_thread() -> Result<()> {
        let project = tempfile::tempdir()?;
        let log = project.path().join("rpc.jsonl");
        let hub = Arc::new(Hub::new());
        let mut fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        fixture.env("FUZUKUE_CODEX_FIXTURE_LOG", &log);
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub.clone())), Default::default()).await?;
        let launch = crate::delegate::WorkerLaunch {
            execution: None,
            instructions: String::new(), scope: None, key: "fixture-key".into(),
            mcp_url: Some("http://127.0.0.1:7878/mcp?session=owner&job=consult".into()),
            tools: crate::mcp::planning_tool_names(true),
        };
        let thread = codex.start_thread_with_policy(project.path(), "owner", None, true,
            Some(ChatSettings::default()), None, Some(&launch), "").await?;
        let requests: Vec<Value> = std::fs::read_to_string(log)?.lines()
            .map(serde_json::from_str).collect::<serde_json::Result<_>>()?;
        let start = &requests.iter().find(|item| item["method"] == "thread/start").context("missing thread/start")?["params"];
        assert_eq!(start["sandbox"], "read-only");
        assert_eq!(start["approvalPolicy"], elicitation_only_policy());
        assert_eq!(start["ephemeral"], true);
        let server = &start["config"]["mcp_servers"]["fuzukue"];
        assert_eq!(server["enabled_tools"], json!(["search_library"]));
        assert_eq!(server["tools"], json!({"search_library": {"approval_mode": "approve"}}));
        assert!(server.get("default_tools_approval_mode").is_none());
        codex.close_worker(&thread).await;

        hub.load_threads(project.path(), project.path());
        let thread = start_worker_fixture(&codex, "delegate:fixture").await?;
        let mut events = hub.subscribe(u64::MAX).1;
        let message = "MCP tool call requires approval, but approval policy is never";
        for (error, result, expected) in [
            (json!({"message": message}), Value::Null, message),
            (Value::Null, json!({"isError": true}), r#"{"isError":true}"#),
        ] {
            codex.on_notification("item/completed", &json!({"threadId": thread, "item": {
                "id": "mcp-fixture", "type": "mcpToolCall", "server": "fuzukue",
                "tool": "search_library", "error": error, "result": result,
            }}));
            assert!(matches!(events.try_recv()?.event,
                ServerEvent::ToolResult { ok: false, output, .. } if output == expected));
        }
        use base64::prelude::{Engine, BASE64_STANDARD};
        let data = BASE64_STANDARD.encode(crate::tool_images::png_fixture());
        codex.on_notification("item/completed", &json!({"threadId": thread, "item": {
            "id": "mcp-image", "type": "mcpToolCall", "server": "fixture", "tool": "take_image",
            "result": {"content": [
                {"type": "text", "text": "Image captured"},
                {"type": "image", "mimeType": "image/png", "data": data}
            ]}
        }}));
        assert!(matches!(events.try_recv()?.event, ServerEvent::ToolResult { ok: true, output, images, .. }
            if output == "Image captured\n[Tool returned 1 image]" && images.len() == 1
                && fuzukue_proto::is_tool_image_ref(&images[0])
        ));
        codex.close_worker(&thread).await;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn front_desk_tool_guard_refuses_mcp_and_keeps_the_codex_turn_alive() -> Result<()> {
        use axum::{body::to_bytes, extract::{Query, State}, http::{header, HeaderMap}, Json};
        let project = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let hub = Arc::new(Hub::with_tool_limits(crate::tool_guard::Limits { same_tool_per_minute: 2, total_calls: 30 }));
        let app = Arc::new(crate::Workspace::new(project.path().into(), "127.0.0.1:0".into(),
            state.path().into(), hub.clone()));
        let session = hub.edit_threads(|store| store.create(None))?;
        let fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub.clone())), Default::default()).await?;
        app.codex.lock().await.replace(codex.clone());
        let (thread, _) = codex.open_partner(&session, None, PartnerOptions {
            settings: ChatSettings::default(), context: String::new(), mcp_url: "http://127.0.0.1/mcp".into(),
            mcp_key: "key".into(), agent_settings: Default::default(), mail_enabled: false,
        }).await?;
        let (_, mut events) = hub.subscribe(u64::MAX);
        hub.publish_partner_turn_started(&session, None, false, None);
        let run = tokio::spawn({
            let codex = codex.clone();
            let thread = thread.clone();
            async move { codex.run_turn(&thread, "tool-guard-front-desk fixture").await }
        });
        let is_notice = |event: &ServerEvent| matches!(event, ServerEvent::LocalNotice {
            session: owner, localized: Some(message), ..
        } if owner == &session && message.key == "server-tool-guard-desk");
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if is_notice(&events.recv().await?.event) {
                    return Ok::<_, anyhow::Error>(());
                }
            }
        }).await??;
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer key".parse()?);
        let response = crate::mcp::handler(
            State(app),
            Query(crate::mcp::McpQuery { session: session.clone(), backend: Some(fuzukue_proto::AgentBackend::Codex), workspace: None, job: None }),
            headers,
            Json(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"fs_read"}})),
        ).await;
        let result: Value = serde_json::from_slice(&to_bytes(response.into_body(), 64 * 1024).await?)?;
        assert_eq!(result["result"]["isError"], true);
        assert!(result.to_string().contains("more than 2 calls to exec in 60 seconds"));
        assert!(hub.thread_running(&session) && !run.is_finished());
        std::fs::write(project.path().join("release-tool-guard-front-desk"), "")?;
        assert_eq!(tokio::time::timeout(std::time::Duration::from_secs(10), run).await???, "Front desk still answered.");
        assert!(!std::iter::from_fn(|| events.try_recv().ok()).any(|event| is_notice(&event.event)));

        let actor = Actor::Codex { thread_id: thread, parent_tool_use: None };
        hub.publish_partner_turn_ended(&session, actor, true);
        hub.publish_partner_turn_started(&session, None, false, None);
        assert!(hub.record_tool_call(&session, None, "fuzukue.fs_read", None).is_none());
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn front_desk_codex_auto_approval_respects_opt_out_and_external_turns() -> Result<()> {
        use fuzukue_proto::{FullApprovalChange, FullApprovalDuration};
        let project = tempfile::tempdir()?;
        let hub = Arc::new(Hub::with_timeline(project.path()));
        hub.init_approval_queue("fixture".into(), project.path());
        hub.load_threads(project.path(), project.path());
        let session = hub.edit_threads(|store| store.create(None))?;
        let fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub.clone())), Default::default()).await?;
        let (thread, _) = codex.open_partner(&session, None, PartnerOptions {
            settings: ChatSettings::default(), context: String::new(), mcp_url: "http://127.0.0.1/mcp".into(),
            mcp_key: "key".into(), agent_settings: Default::default(), mail_enabled: false,
        }).await?;
        let make_trusted = || {
            codex.threads.lock().unwrap().get_mut(&thread).unwrap().trusted_approval_turn = true;
        };
        make_trusted();
        let mut events = hub.subscribe(u64::MAX).1;
        fn requested(events: &mut tokio::sync::broadcast::Receiver<fuzukue_proto::Envelope>) -> Option<String> {
            std::iter::from_fn(|| events.try_recv().ok()).find_map(|env| match env.event {
                ServerEvent::ApprovalRequested { request_id, .. } => Some(request_id),
                _ => None,
            })
        }
        let command = json!({"threadId": thread, "command": "printf test > example.txt"});
        let shell = "item/commandExecution/requestApproval";
        codex.on_server_request(shell, json!(1000), &command).await;
        let Some(request_id) = requested(&mut events) else {
            bail!("AcceptEdits must retain its shell confirmation");
        };
        let principal = crate::remote::SettingsPrincipal::fixture();
        hub.set_full_approval(FullApprovalChange::Full { duration: FullApprovalDuration::OneHour }, &principal)?;
        assert!(matches!(events.try_recv()?.event, ServerEvent::ApprovalResolved {
            request_id: id, decision, automatic: true,
        } if id == request_id && decision == "accept"));
        let patch = |item: &str, path: &str| {
            codex.on_notification("item/started", &json!({"threadId": thread, "item": {
                "id": item, "type": "fileChange", "changes": [{"path": path}],
            }}));
            json!({"threadId": thread, "itemId": item})
        };
        let file_change = "item/fileChange/requestApproval";
        let ordinary = patch("patch-ordinary", "/work/project/example.txt");
        codex.on_server_request(file_change, json!(1001), &ordinary).await;
        assert!(requested(&mut events).is_none());
        // Protected paths, and patches whose paths are unknown, ask a person.
        let unknown = json!({"threadId": thread, "itemId": "patch-unknown"});
        for (id, request) in [(1010, patch("patch-key", "/home/someone/.ssh/config")),
            (1011, patch("patch-hook", "/work/project/.git/hooks/pre-commit")), (1012, unknown)]
        {
            codex.on_server_request(file_change, json!(id), &request).await;
            let Some(request_id) = requested(&mut events) else {
                bail!("{request} must ask a person");
            };
            assert!(codex.resolve(&request_id, "decline", false).await?);
        }
        while events.try_recv().is_ok() {}
        for (id, mode) in [(1002, PermissionMode::Default), (1005, PermissionMode::Plan)] {
            hub.edit_threads(|store| store.set_partner_permission(&session, mode))?;
            codex.on_server_request(shell, json!(id), &command).await;
            let Some(request_id) = requested(&mut events) else {
                bail!("{mode:?} must retain shell confirmation during workspace full approval");
            };
            assert!(codex.resolve(&request_id, "decline", false).await?);
        }
        hub.set_full_approval(FullApprovalChange::Off, &principal)?;
        hub.edit_threads(|store| store.set_partner_permission(&session, PermissionMode::BypassPermissions))?;
        codex.on_server_request(shell, json!(1003), &command).await;
        assert!(requested(&mut events).is_none());
        codex.threads.lock().unwrap().get_mut(&thread).unwrap().trusted_approval_turn = false;
        codex.on_server_request(shell, json!(1004), &command).await;
        let Some(request_id) = requested(&mut events) else {
            bail!("An external turn must retain shell confirmation");
        };
        hub.sweep_thread_approvals(&session)?;
        assert!(events.try_recv().is_err());
        assert!(codex.resolve(&request_id, "decline", false).await?);
        let audit = hub.full_approval_settings(None)?.audit;
        // The swept command, then the ordinary patch's start and its approval request.
        assert_eq!(audit.iter().filter(|entry| entry.granted_by == "full_mode").count(), 3);
        assert_eq!(audit.iter().filter(|entry| entry.granted_by == "thread_mode").count(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_accepts_only_owned_image_inspections_without_an_approval_card() -> Result<()> {
        let project = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let hub = Arc::new(Hub::with_timeline(state.path()));
        hub.init_approval_queue("fixture".into(), state.path());
        hub.load_threads(project.path(), state.path());
        let session = hub.edit_threads(|store| store.create(None))?;
        let other = hub.edit_threads(|store| store.create(None))?;
        let path = "inbox/2026-12-01/clipboard synthetic.png";
        let attachment = state.path().join(path);
        std::fs::create_dir_all(attachment.parent().unwrap())?;
        image::DynamicImage::new_rgba8(1, 1).save(&attachment)?;
        hub.publish(ServerEvent::UserPrompt {
            session: session.clone(), item: "user:attachment".into(), text: "Inspect this image".into(),
            paths: vec![path.into()], to_worker: false,
        });
        let log = project.path().join("rpc.jsonl");
        let mut fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        fixture.env("FUZUKUE_CODEX_FIXTURE_LOG", &log);
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub.clone())), Default::default()).await?;
        let options = || PartnerOptions {
            settings: ChatSettings::default(), context: String::new(), mcp_url: "http://127.0.0.1/mcp".into(),
            mcp_key: "key".into(), agent_settings: Default::default(), mail_enabled: false,
        };
        let (desk, _) = codex.open_partner(&session, None, options()).await?;
        let (foreign, _) = codex.open_partner(&other, None, options()).await?;
        let launch = crate::delegate::WorkerLaunch {
            execution: None, scope: Some(crate::worker_scope::Scope::open(project.path(), project.path(), project.path())?),
            instructions: String::new(), mcp_url: None, key: String::new(), tools: Vec::new(),
        };
        let worker = codex.start_thread(&session, Some("delegate:image".into()), &launch, "", PermissionMode::Default).await?;
        let method = "item/commandExecution/requestApproval";
        let command = format!("file -- {}", shlex::try_quote(attachment.to_str().unwrap())?);
        let wrapped = shlex::try_join(["/bin/bash", "-lc", &command])?;
        let mut events = hub.subscribe(u64::MAX).1;
        let mut next_id = 900;
        let set_mode = |mode| -> Result<()> {
            hub.edit_threads(|store| store.set_partner_permission(&session, mode))?;
            let mut threads = codex.threads.lock().unwrap();
            threads.get_mut(&desk).unwrap().partner.as_mut().unwrap().settings.permission_mode = mode;
            threads.get_mut(&worker).unwrap().worker_mode = Some(mode);
            Ok(())
        };
        let mut expected = Vec::new();
        for mode in PermissionMode::LEVELS.into_iter().chain([PermissionMode::BypassPermissions]) {
            set_mode(mode)?;
            for (thread, command) in [(&desk, &command), (&worker, &wrapped)] {
                next_id += 1;
                codex.on_server_request(method, json!(next_id), &json!({
                    "threadId": thread, "command": command, "cwd": project.path(),
                })).await;
                expected.push(next_id);
            }
        }
        assert!(!std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| matches!(event.event, ServerEvent::ApprovalRequested { .. })));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let replies = std::fs::read_to_string(&log)?
                    .lines().filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .filter(|row| row["result"]["decision"] == "accept")
                    .filter_map(|row| row["id"].as_i64()).collect::<Vec<_>>();
                if expected.iter().all(|id| replies.contains(id)) {
                    return anyhow::Ok(());
                }
                tokio::task::yield_now().await;
            }
        }).await??;

        set_mode(PermissionMode::Default)?;
        for (thread, command) in [(&foreign, command.clone()), (&worker, format!("{command} | stat -- /tmp"))] {
            next_id += 1;
            codex.on_server_request(method, json!(next_id), &json!({
                "threadId": thread, "command": command, "cwd": project.path(),
            })).await;
            let request_id = std::iter::from_fn(|| events.try_recv().ok()).find_map(|event| match event.event {
                ServerEvent::ApprovalRequested { request_id, .. } => Some(request_id),
                _ => None,
            }).context("Expected an approval card")?;
            assert!(codex.resolve(&request_id, "decline", false).await?);
        }
        codex.close_worker(&worker).await;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delegated_codex_approval_waits_for_one_human_reply_and_cancels_on_backend_resolution() -> Result<()> {
        let project = tempfile::tempdir()?;
        let log = project.path().join("rpc.jsonl");
        let hub = Arc::new(Hub::new());
        let mut fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        fixture.env("FUZUKUE_CODEX_FIXTURE_LOG", &log);
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub.clone())), Default::default()).await?;
        let thread = start_worker_fixture(&codex, "delegate:fixture").await?;
        let mut requests = hub.subscribe(u64::MAX).1;
        let state = tempfile::tempdir()?;
        let attachment = state.path().join("inbox/2026-12-01/clipboard-synthetic.png");
        std::fs::create_dir_all(attachment.parent().unwrap())?;
        image::DynamicImage::new_rgba8(1, 1).save(&attachment)?;
        let command = format!("file -- '{}'", attachment.display());
        let action = json!({"threadId": thread, "command": command, "cwd": project.path()});
        let method = "item/commandExecution/requestApproval";
        let backend_id = json!(91);
        codex.on_server_request(method, backend_id.clone(), &action).await;
        let ServerEvent::ApprovalRequested { request_id: first, actor, summary, .. } = requests.recv().await?.event else {
            bail!("expected a live Codex approval");
        };
        assert!(summary.contains(&command), "{summary}");
        assert!(matches!(actor, Actor::Codex { parent_tool_use: Some(job), .. } if job == "delegate:fixture"));
        assert!(hub.live_approval_threads().contains("owner"));
        assert!(!codex.resolve(&first, "accept", true).await?);
        codex.on_notification("serverRequest/resolved", &json!({"threadId":thread, "requestId":backend_id}));
        assert!(matches!(requests.recv().await?.event, ServerEvent::ApprovalResolved { request_id, .. } if request_id == first));
        assert!(!hub.live_approval_threads().contains("owner"));

        codex.on_server_request(method, backend_id.clone(), &action).await;
        let ServerEvent::ApprovalRequested { request_id: second, .. } = requests.recv().await?.event else {
            bail!("expected a new Codex approval");
        };
        assert_ne!(first, second);
        assert!(!codex.resolve(&first, "accept", false).await?);
        assert!(codex.resolve(&second, "acceptForSession", false).await.is_err());
        let (first, duplicate) = tokio::join!(codex.resolve(&second, "decline", false), codex.resolve(&second, "accept", false));
        assert!(first? && !duplicate?);
        assert!(!hub.live_approval_threads().contains("owner"));

        codex.on_server_request("item/permissions/requestApproval", json!(92), &json!({
            "threadId": thread, "permissions": {"network": {"enabled": true}},
        })).await;
        let ServerEvent::ApprovalRequested { request_id: grant, .. } = requests.recv().await?.event else {
            bail!("expected a human permission approval");
        };
        assert!(!codex.resolve(&grant, "accept", true).await?);
        assert!(codex.resolve(&grant, "decline", false).await?);
        codex.close_worker(&thread).await;

        let legacy = start_worker_fixture(&codex, "legacy-tool-use").await?;
        let mut requests = hub.subscribe(u64::MAX).1;
        codex.on_server_request(method, json!(93), &json!({
            "threadId": legacy, "command": "git push", "cwd": project.path(),
        })).await;
        let ServerEvent::ApprovalRequested { request_id, .. } = requests.recv().await?.event else {
            bail!("expected a legacy worker approval");
        };
        assert!(request_id.starts_with(WORKER_APPROVAL_PREFIX));
        assert!(!codex.resolve(&request_id, "accept", true).await?);
        assert!(codex.resolve(&request_id, "decline", false).await?);
        codex.close_worker(&legacy).await;

        // Resolve a live RPC under full mode, then replay it after changing leases.
        // The state directory is protected, so it stays apart from the checkout.
        hub.init_approval_queue("fixture".into(), &project.path().join("state"));
        let change = fuzukue_proto::FullApprovalChange::Full { duration: fuzukue_proto::FullApprovalDuration::OneHour };
        let principal = crate::remote::SettingsPrincipal::fixture();
        let full = start_worker_fixture(&codex, "delegate:full").await?;
        let push = json!({"threadId": full, "command": "cargo build", "cwd": project.path()});
        codex.on_server_request(method, json!(94), &push).await;
        let ServerEvent::ApprovalRequested { request_id: swept, .. } = requests.recv().await?.event else {
            bail!("expected a pending Codex approval before enable");
        };
        hub.set_full_approval(change.clone(), &principal)?;
        assert!(matches!(requests.recv().await?.event, ServerEvent::ApprovalResolved {
            request_id, decision, automatic: true,
        } if request_id == swept && decision == "accept"));
        assert!(!codex.resolve(&swept, "decline", false).await?);
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while codex.approvals.lock().unwrap().contains_key(&swept) {
                tokio::task::yield_now().await;
            }
        }).await?;
        hub.set_full_approval(fuzukue_proto::FullApprovalChange::Off, &principal)?;
        hub.set_full_approval(change, &principal)?;
        codex.on_server_request(method, json!(94), &push).await;
        assert!(hub.live_approval_threads().is_empty());
        let audit = hub.full_approval_settings(None)?.audit;
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].approval_id, swept);
        assert_eq!(audit[0].granted_by, "full_mode");
        assert_eq!(audit[0].action.args, "[redacted]");
        // A push asks a person while full mode is active and when it is renewed.
        codex.on_server_request(method, json!(95), &json!({"threadId": full, "command": "git push"})).await;
        let ServerEvent::ApprovalRequested { request_id: guarded, .. } = requests.recv().await?.event else {
            bail!("a push must ask a person under full approval");
        };
        hub.set_full_approval(fuzukue_proto::FullApprovalChange::Off, &principal)?;
        hub.set_full_approval(fuzukue_proto::FullApprovalChange::Full {
            duration: fuzukue_proto::FullApprovalDuration::OneHour,
        }, &principal)?;
        assert!(codex.resolve(&guarded, "decline", false).await?);
        codex.close_worker(&full).await;

        let replies = std::fs::read_to_string(log)?.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|message| message.get("method").is_none())
            .collect::<Vec<_>>();
        assert_eq!(replies, [
            json!({"jsonrpc":"2.0", "id":backend_id, "result":{"decision":"decline"}}),
            json!({"jsonrpc":"2.0", "id":92, "result":{"scope":"turn", "permissions":{}}}),
            json!({"jsonrpc":"2.0", "id":93, "result":{"decision":"decline"}}),
            json!({"jsonrpc":"2.0", "id":94, "result":{"decision":"accept"}}),
            json!({"jsonrpc":"2.0", "id":95, "result":{"decision":"decline"}}),
        ]);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_elicitation_waits_for_a_person_in_every_permission_mode() -> Result<()> {
        let project = tempfile::tempdir()?;
        let log = project.path().join("rpc.jsonl");
        let hub = Arc::new(Hub::new());
        let mut fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        fixture.env("FUZUKUE_CODEX_FIXTURE_LOG", &log);
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub.clone())), Default::default()).await?;
        let scope = crate::worker_scope::Scope::open(project.path(), project.path(), project.path())?;
        let mut expected = BTreeMap::new();
        for mode in PermissionMode::LEVELS {
            let session = format!("desk-{mode:?}");
            let (desk, _) = codex.open_partner(&session, None, PartnerOptions {
                settings: ChatSettings { permission_mode: mode, ..Default::default() },
                context: String::new(), mcp_url: "http://127.0.0.1:1/mcp".into(), mcp_key: "key".into(),
                agent_settings: Default::default(), mail_enabled: false,
            }).await?;
            let launch = crate::delegate::WorkerLaunch {
                execution: crate::worker_execution::for_mode(mode), scope: Some(scope.clone()),
                instructions: String::new(), mcp_url: None, key: String::new(), tools: Vec::new(),
            };
            let worker = codex.start_thread(&session, Some("delegate:elicitation".into()), &launch, "", mode).await?;
            if mode == PermissionMode::Plan {
                let mut events = hub.subscribe(u64::MAX).1;
                let respond = async {
                    loop {
                        if let ServerEvent::QuestionAsked { request_id, .. } = events.recv().await?.event {
                            hub.answer_question(&request_id, BTreeMap::from([("confirmed".into(),
                                fuzukue_proto::QuestionAnswer { selected: vec!["true".into()], text: None })]), false)?;
                            return Ok::<_, anyhow::Error>(());
                        }
                    }
                };
                tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    tokio::try_join!(codex.run_turn(&desk, "codex-elicitation fixture"), respond)
                }).await??;
            }
            for (thread, is_worker) in [(desk, false), (worker, true)] {
                let mut events = hub.subscribe(u64::MAX).1;
                let id = format!("{mode:?}-{is_worker}");
                codex.dispatch(json!({
                    "id": id, "method": "mcpServer/elicitation/request", "params": {
                        "threadId": thread, "serverName": "synthetic", "mode": "url",
                        "message": "Local fixture", "url": "http://127.0.0.1:1/fixture", "elicitationId": "fixture",
                    },
                })).await;
                let ServerEvent::ApprovalRequested { session: owner, request_id, actor, summary, .. } = events.try_recv()?.event
                else { bail!("expected a URL approval card") };
                assert_eq!(owner, session);
                assert!(matches!(actor, Actor::Codex { parent_tool_use, .. } if parent_tool_use.is_some() == is_worker));
                assert!(summary.contains("http://127.0.0.1:1/fixture"));
                assert!(!codex.resolve(&request_id, "accept", true).await?);
                let action = if is_worker { "decline" } else { "accept" };
                assert!(codex.resolve(&request_id, action, false).await?);
                assert!(!codex.resolve(&request_id, action, false).await?);
                expected.insert(id, json!({"action": action, "content": null}));

                if mode == PermissionMode::Plan {
                    for method in ["item/commandExecution/requestApproval", "item/fileChange/requestApproval"] {
                        let id = format!("{method}-{is_worker}");
                        codex.dispatch(json!({"id": id, "method": method, "params": {"threadId": thread}})).await;
                        expected.insert(id, json!({"decision": "decline"}));
                    }
                    assert!(events.try_recv().is_err());
                }
            }
        }
        // Codex uses an empty form for its own MCP tool approval.
        let mut events = hub.subscribe(u64::MAX).1;
        codex.dispatch(json!({"id": "tool-approval", "method": "mcpServer/elicitation/request", "params": {
            "serverName": "synthetic", "mode": "form", "message": "Allow the fixture tool?",
            "_meta": {"codex_approval_kind": "mcp_tool_call"},
            "requestedSchema": {"type": "object", "properties": {}},
        }})).await;
        let ServerEvent::ApprovalRequested { request_id, summary, .. } = events.try_recv()?.event
        else { bail!("expected a tool approval card") };
        assert!(summary.contains("Allow the fixture tool?"));
        assert!(codex.resolve(&request_id, "accept", false).await?);
        expected.insert("tool-approval".into(), json!({"action": "accept", "content": {}}));

        // A request with no thread is surfaced in the launch context and removed if Codex cancels it.
        codex.dispatch(json!({"id": "unknown", "method": "fixture/futureMethod", "params": {}})).await;
        let ServerEvent::ApprovalRequested { request_id, summary, .. } = events.try_recv()?.event
        else { bail!("expected an approval card for an unknown method") };
        assert!(summary.contains("fixture/futureMethod"));
        assert!(!codex.resolve(&request_id, "accept", true).await?);
        codex.on_notification("serverRequest/resolved", &json!({"requestId": "unknown"}));
        assert!(!codex.resolve(&request_id, "accept", false).await?);
        assert!(matches!(events.try_recv()?.event, ServerEvent::ApprovalResolved { decision, .. } if decision == "cancelled"));
        codex.dispatch(json!({"id": "unsupported", "method": "fixture/futureMethod", "params": {}})).await;
        let ServerEvent::ApprovalRequested { request_id, .. } = events.try_recv()?.event
        else { bail!("expected an approval card for an unsupported request") };
        assert!(codex.resolve(&request_id, "accept", false).await?);
        let replies = fixture_replies(&codex, &log).await?;
        let unsupported = &replies["unsupported"];
        assert_eq!(unsupported["error"]["code"], -32601);
        assert!(!replies.contains_key("unknown"));
        for (id, result) in expected {
            assert_eq!(replies[&id]["result"], result, "{id}");
        }
        Ok(())
    }

    #[cfg(unix)]
    async fn fixture_replies(codex: &Codex, log: &Path) -> Result<BTreeMap<String, Value>> {
        // The fixture logs input in arrival order, so this RPC is a barrier.
        codex.request("fixture/barrier", json!({})).await?;
        Ok(std::fs::read_to_string(log)?.lines().filter_map(|line| {
            let reply = serde_json::from_str::<Value>(line).ok()?;
            let id = reply["id"].as_str()?.to_owned();
            reply.get("method").is_none().then_some((id, reply))
        }).collect())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_approvals_wait_for_cold_recovery_and_honor_cancellation() -> Result<()> {
        use std::time::Duration;
        let project = tempfile::tempdir()?;
        let state = tempfile::tempdir()?;
        let log = state.path().join("rpc.jsonl");
        let seed = Hub::new();
        seed.init_approval_queue("fixture".into(), state.path());
        seed.set_full_approval(
            fuzukue_proto::FullApprovalChange::Full { duration: fuzukue_proto::FullApprovalDuration::OneHour },
            &crate::remote::SettingsPrincipal::fixture(),
        )?;

        let hub = Arc::new(Hub::new());
        hub.init_background_approval_queue("fixture".into(), state.path());
        let mut fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        fixture.env("FUZUKUE_CODEX_FIXTURE_LOG", &log);
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub.clone())), Default::default()).await?;
        let worker = start_worker_fixture(&codex, "delegate:cold").await?;
        let (desk, _) = codex.open_partner("desk", None, PartnerOptions {
            settings: ChatSettings::default(), context: String::new(), mcp_url: "http://127.0.0.1/mcp".into(),
            mcp_key: "key".into(), agent_settings: Default::default(), mail_enabled: false,
        }).await?;
        codex.threads.lock().unwrap().get_mut(&desk).unwrap().trusted_approval_turn = true;
        let method = "item/commandExecution/requestApproval";
        let request = |thread: &str| json!({"threadId": thread, "command": "cargo build", "cwd": project.path()});
        for (id, thread) in [("worker-cold", &worker), ("desk-cold", &desk), ("cancelled-cold", &desk)] {
            codex.dispatch(json!({"id": id, "method": method, "params": request(thread)})).await;
        }
        codex.on_notification("serverRequest/resolved", &json!({"threadId": desk, "requestId": "cancelled-cold"}));
        assert!(fixture_replies(&codex, &log).await?.is_empty());
        assert!(hub.live_approval_threads().is_empty());

        hub.restore_full_approval()?;
        let replies = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let replies = fixture_replies(&codex, &log).await?;
                if replies.len() >= 2 {
                    return Ok::<_, anyhow::Error>(replies);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await??;
        assert_eq!(replies.len(), 2);
        for id in ["worker-cold", "desk-cold"] {
            assert_eq!(replies[id]["result"]["decision"], "accept");
        }
        assert_eq!(hub.full_approval_settings(None)?.audit.len(), 2);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_elicitation_forms_preserve_typed_values_and_omitted_fields() -> Result<()> {
        let project = tempfile::tempdir()?;
        let log = project.path().join("rpc.jsonl");
        let hub = Arc::new(Hub::new());
        let mut fixture = Command::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex"));
        fixture.env("FUZUKUE_CODEX_FIXTURE_LOG", &log);
        let codex = Codex::spawn_command(fixture, project.path(), hub.clone(),
            Arc::new(Usage::new(hub.clone())), Default::default()).await?;
        let thread = start_worker_fixture(&codex, "delegate:form").await?;
        let mut events = hub.subscribe(u64::MAX).1;
        let request = json!({
            "threadId": thread, "serverName": "synthetic", "mode": "form", "message": "Local form",
            "requestedSchema": {
                "type": "object", "required": ["count", "ready", "choices", "note"],
                "properties": {
                    "ready": {"type": "boolean"},
                    "count": {"type": "integer", "minimum": 1},
                    "ratio": {"type": "number"},
                    "choices": {"type": "array", "items": {"anyOf": [{"const": "a", "title": "Display label"}]}},
                    "omitted": {"type": "string"},
                    "note": {"type": "string"},
                    "empty": {"type": "string"},
                },
            },
        });
        let method = "mcpServer/elicitation/request";
        codex.dispatch(json!({"id": "form", "method": method, "params": request})).await;
        let ServerEvent::QuestionAsked { request_id, questions, .. } = events.try_recv()?.event
        else { bail!("expected a form question card") };
        assert!(questions.iter().any(|field| field.id == "omitted" && field.optional));
        let mut answers = serde_json::from_value::<BTreeMap<String, fuzukue_proto::QuestionAnswer>>(json!({
            "ready": {"selected": ["false"]}, "count": {"text": "0"}, "ratio": {"text": "1.25"},
            "choices": {"selected": ["a"]}, "note": {"text": " two spaces "}, "empty": {"text": ""},
        }))?;
        assert!(hub.answer_question(&request_id, answers.clone(), false).is_err());
        assert!(!fixture_replies(&codex, &log).await?.contains_key("form"));
        answers.get_mut("count").unwrap().text = Some("4".into());
        hub.answer_question(&request_id, answers, false)?;
        for (id, outcome) in [("decline", fuzukue_proto::QuestionOutcome::Dismissed),
                              ("cancel", fuzukue_proto::QuestionOutcome::Cancelled)] {
            codex.dispatch(json!({"id": id, "method": method, "params": request})).await;
            let envelope = events.try_recv()?;
            assert!(matches!(envelope.event, ServerEvent::QuestionResolved { .. }));
            let ServerEvent::QuestionAsked { request_id, .. } = events.try_recv()?.event
            else { bail!("expected another form question card") };
            if outcome == fuzukue_proto::QuestionOutcome::Dismissed {
                hub.answer_question(&request_id, BTreeMap::new(), true)?;
            } else {
                hub.expire_orphaned_approvals(std::time::Duration::ZERO);
            }
        }
        let replies = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                let replies = fixture_replies(&codex, &log).await?;
                if ["form", "decline", "cancel"].iter().all(|id| replies.contains_key(*id)) {
                    break Ok::<_, anyhow::Error>(replies);
                }
                tokio::task::yield_now().await;
            }
        }).await??;
        assert_eq!(replies["form"]["result"], json!({"action": "accept", "content": {
            "ready": false, "count": 4, "ratio": 1.25, "choices": ["a"], "note": " two spaces ", "empty": "",
        }}));
        for id in ["decline", "cancel"] {
            assert_eq!(replies[id]["result"], json!({"action": id, "content": null}));
        }
        Ok(())
    }

    #[test]
    fn maps_thread_usage_to_session_stats() {
        let hub = Hub::new();
        let store = SessionStatsStore::default();
        let (_, mut events) = hub.subscribe(0);
        let start: Value = serde_json::from_str(
            r#"{"thread":{"id":"t1"},"model":"gpt-6","reasoningEffort":"high"}"#,
        ).unwrap();
        let usage: Value = serde_json::from_str(r#"{"method":"thread/tokenUsage/updated","params":{"threadId":"t1","turnId":"turn-1","tokenUsage":{"total":{"inputTokens":1300,"cachedInputTokens":200,"outputTokens":150,"reasoningOutputTokens":40,"totalTokens":1450},"last":{"inputTokens":800,"cachedInputTokens":200,"outputTokens":100,"reasoningOutputTokens":30,"totalTokens":900},"modelContextWindow":250000}}}"#).unwrap();
        let partial: Value = serde_json::from_str(
            r#"{"method":"thread/tokenUsage/updated","params":{"threadId":"t1","tokenUsage":{"total":{"outputTokens":155}}}}"#,
        ).unwrap();
        let child: Value = serde_json::from_str(
            r#"{"method":"thread/tokenUsage/updated","params":{"threadId":"t2","tokenUsage":{"total":{"inputTokens":50,"outputTokens":10},"last":{"inputTokens":50}}}}"#,
        ).unwrap();

        let mut parent = ThreadStats::from_start(&start);
        store.update(&hub, "chat", "codex", |stats| parent.apply_metadata(stats));
        assert!(matches!(events.try_recv().unwrap().event,
            ServerEvent::SessionStats { model, effort: Some(effort), context_window: None, input_tokens: 0, .. }
            if model == "gpt-6" && effort == "high"
        ));
        for (notification, output) in [(&usage, 150), (&usage, 150), (&partial, 155)] {
            store.update(&hub, "chat", "codex", |stats| parent.update_usage(stats, &notification["params"]["tokenUsage"]));
            let envelope = events.try_recv().unwrap();
            assert_eq!(envelope.seq, 0);
            assert_eq!(serde_json::to_value(envelope.event).unwrap(), json!({
                "type": "session_stats",
                "session": "chat",
                "agent": "codex",
                "model": "gpt-6",
                "effort": "high",
                "cost_usd": null,
                "input_tokens": 1300,
                "cache_read_tokens": 200,
                "output_tokens": output,
                "thinking_tokens": 40,
                "context_tokens": 800,
                "context_window": 250000,
                "turns": 0,
            }));
        }
        let mut child_thread = ThreadStats::from_start(&json!({"model": "gpt-6-mini"}));
        store.update(&hub, "chat", "codex", |stats| child_thread.update_usage(stats, &child["params"]["tokenUsage"]));
        assert!(matches!(events.try_recv().unwrap().event,
            ServerEvent::SessionStats { session, model, effort: None, input_tokens: 1350, output_tokens: 165,
                thinking_tokens: Some(40), context_tokens: Some(50), context_window: None, .. }
            if session == "chat" && model == "gpt-6-mini"
        ));
    }
}

#[cfg(test)]
#[test]
fn codex_turn_usage_uses_thread_deltas_and_rebaselines() {
    let mut usage = CodexTurnUsage::default();
    usage.observe(&json!({"total": {
        "inputTokens": 1000, "cachedInputTokens": 800, "outputTokens": 100
    }}), false);
    for (total, last) in [
        ([1100, 880, 110], [100, 80]),
        ([1250, 1000, 125], [150, 120]),
        ([1250, 1000, 125], [150, 120]),
    ] {
        usage.observe(&json!({
            "total": {"inputTokens": total[0], "cachedInputTokens": total[1], "outputTokens": total[2]},
            "last": {"inputTokens": last[0], "cachedInputTokens": last[1]},
        }), true);
    }
    assert_eq!(usage.finish(), TurnUsage {
        context_tokens: Some(150), input_tokens: Some(50), cache_read_tokens: Some(200),
        output_tokens: Some(25), ..Default::default()
    });
    assert_eq!(usage.finish(), TurnUsage::default());
    usage.observe(&json!({
        "total": {"inputTokens": 90, "cachedInputTokens": 50, "outputTokens": 12},
        "last": {"inputTokens": 60, "cachedInputTokens": 30, "outputTokens": 7},
    }), true);
    assert_eq!(usage.finish(), TurnUsage {
        context_tokens: Some(60), input_tokens: Some(30), cache_read_tokens: Some(30),
        output_tokens: Some(7), partial: true, ..Default::default()
    });
}

fn turn_input(text: &str, images: &[PathBuf]) -> Vec<Value> {
    let mut input = vec![json!({ "type": "text", "text": text })];
    input.extend(images.iter().map(|path| json!({ "type": "localImage", "path": path })));
    input
}
