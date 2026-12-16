use crate::{service::Server, store::{compaction::Outcome, Conversation, Turn}};
use anyhow::{bail, ensure, Context, Result};
use fuzukue_server_protocol::{ConversationBackend, ConversationModelOption, PermissionMode};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot, Mutex},
    task::JoinHandle,
    time::{interval, sleep_until, timeout, Instant as TokioInstant, MissedTickBehavior},
};
use toryo_core::{CodexApproval, CodexTransport};

mod steering;
mod turn_tasks;
use steering::Steering;

#[cfg(all(test, unix))]
mod steering_tests;

pub const RUNTIME: &str = "codex";
#[path = "codex_measurement.rs"]
mod measurement;

pub(super) async fn models(home: &Path) -> Result<super::ModelList> {
    let mut rpc = CodexTransport::start_resident(&executable(), home).map_err(anyhow::Error::msg)?;
    rpc.initialize_as("fuzukue-server").await.map_err(anyhow::Error::msg)?;
    let account = rpc.call("account/read", json!({"refreshToken":false}), None)
        .await.map_err(anyhow::Error::msg)?;
    if !account["account"].is_object() {
        return Ok(Vec::new());
    }
    let mut models: super::ModelList = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = rpc.call("model/list", json!({"cursor":cursor, "includeHidden":false}), None)
            .await.map_err(anyhow::Error::msg)?;
        for row in page["data"].as_array().context("Codex omitted the model catalog")? {
            let Some(model) = row["model"].as_str().or_else(|| row["id"].as_str())
                .filter(|model| crate::store::valid_model_id(model)) else { continue };
            if models.iter().any(|entry| entry.option.model == model) {
                continue;
            }
            models.push(super::Candidate::from_cli(ConversationModelOption {
                backend: ConversationBackend::Codex,
                model: model.to_owned(),
                label: row["displayName"].as_str().unwrap_or(model).to_owned(),
                supports_fast: row["serviceTiers"].as_array()
                    .is_some_and(|tiers| tiers.iter().any(|tier| tier["id"] == "priority"))
                    || row["additionalSpeedTiers"].as_array()
                        .is_some_and(|tiers| tiers.iter().any(|tier| tier == "priority")),
                efforts: row["supportedReasoningEfforts"].as_array().into_iter().flatten()
                    .filter_map(|effort| effort["reasoningEffort"].as_str().map(str::to_owned))
                    .collect(),
            }, row));
        }
        let next = page["nextCursor"].as_str().map(str::to_owned);
        if next.is_none() || next == cursor {
            return Ok(models);
        }
        cursor = next;
    }
}

fn executable() -> OsString {
    std::env::var_os("FUZUKUE_SERVER_CODEX").unwrap_or_else(|| OsString::from("codex"))
}
const RPC_TIMEOUT: Duration = Duration::from_secs(20);
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const TURN_TIMEOUT: Duration = Duration::from_secs(300);
const INTERACTIVE_BUDGET: Duration = Duration::from_secs(2 * 60 * 60);
const ACTIVE_WORK_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const RESUME_CUE: &str = "Continue the interrupted work in this conversation. Check what already completed before taking any action; do not repeat tools or changes. Report the result or a blocking uncertainty.";

#[derive(Debug)]
struct DeskIdleTimeout { unfinished_tool: bool }
impl std::fmt::Display for DeskIdleTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "Codex desk turn timed out after no progress") }
}
impl std::error::Error for DeskIdleTimeout {}

#[derive(Debug)]
struct DeskHardTimeout;
impl std::fmt::Display for DeskHardTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "Codex desk turn reached its hard time limit") }
}
impl std::error::Error for DeskHardTimeout {}

#[derive(Default)]
pub struct CodexDesk {
    instance: Mutex<Option<Instance>>,
}

struct Instance {
    executable: Option<Executable>,
    connection: Connection,
    driver: JoinHandle<Result<()>>,
}

// A running app-server can still refer to helpers beside its original binary
// after a package manager retargets the CLI symlink and removes that directory.
#[derive(PartialEq)]
struct Executable {
    path: PathBuf,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    file: (u64, u64),
}

impl Executable {
    fn identify(name: &std::ffi::OsStr, cwd: &Path) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let name = Path::new(name);
        #[cfg(windows)]
        let with_extension = name.with_extension("exe");
        #[cfg(windows)]
        let name = if name.extension().is_none() { with_extension.as_path() } else { name };
        let inspect = |path: PathBuf| {
            let path = path.canonicalize().ok()?;
            let metadata = path.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            #[cfg(unix)]
            if metadata.mode() & 0o111 == 0 {
                return None;
            }
            Some(Self {
                path, modified: metadata.modified().ok()?,
                #[cfg(unix)]
                file: (metadata.dev(), metadata.ino()),
            })
        };
        if name.components().count() > 1 {
            return inspect(cwd.join(name));
        }
        std::env::split_paths(&std::env::var_os("PATH")?)
            .find_map(|dir| inspect(cwd.join(dir).join(name)))
    }
}

#[derive(Clone)]
pub struct Connection {
    commands: mpsc::Sender<Command>,
    idle: IdleThreads,
    disabled_mcp: Arc<Map<String, Value>>,
}

type IdleThreads = Arc<StdMutex<HashMap<String, (Instant, PermissionMode)>>>;
type Reply = oneshot::Sender<Result<Value, Rejected>>;

#[derive(Debug)]
struct Rejected(&'static str, Option<i64>);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Codex rejected {}", self.0)
    }
}

impl std::error::Error for Rejected {}

enum Command {
    Call {
        method: &'static str,
        params: Value,
        reply: Reply,
        stream: Option<mpsc::UnboundedSender<Value>>,
    },
    Respond(Value),
    Disconnect(String),
    Shutdown,
}

pub struct Opened {
    text_only: bool,
    pub conversation: Conversation,
    pub resumed: bool,
    pub effort_changed: bool,
}

pub struct ThreadSettings<'a> {
    pub cwd: &'a Path,
    pub developer: &'a str,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub fast: bool,
    pub ephemeral: bool,
    pub summary_only: bool,
    pub mode: PermissionMode,
    pub mcp_servers: Option<&'a BTreeMap<String, toml::Table>>,
}

impl CodexDesk {
    pub async fn connection(
        &self, home: &Path, usage: &Arc<crate::rate_limits::Usage>,
    ) -> Result<Connection> {
        self.connect(home, usage, false).await
    }

    pub(super) async fn connect(
        &self, home: &Path, usage: &Arc<crate::rate_limits::Usage>, force: bool,
    ) -> Result<Connection> {
        let mut slot = self.instance.lock().await;
        let program = executable();
        let identity = Executable::identify(&program, home);
        if let Some(instance) = slot.as_ref().filter(|instance| {
            !force && identity.is_some() && instance.executable == identity
                && !instance.driver.is_finished() && !instance.connection.commands.is_closed()
        }) {
            return Ok(instance.connection.clone());
        }

        // Retire this generation's idle threads. Other conversations keep their
        // own sender until their turn ends, then drive() closes the old process.
        if let Some(instance) = slot.take() {
            let idle = instance.connection.commands.strong_count() == 1;
            drop(instance.connection);
            if idle {
                let _ = instance.driver.await;
            }
        }
        let mut rpc = CodexTransport::start_resident(&program, home)
            .map_err(|_| anyhow::anyhow!("Could not launch the front desk Codex app-server"))?;
        rpc.initialize_as("fuzukue-server")
            .await
            .map_err(|_| anyhow::anyhow!("Could not initialize the front desk Codex app-server"))?;

        // Inspect registrations before opening any native conversation. An empty
        // override merges with the profile, so disable each registration explicitly.
        let profile = rpc
            .call(
                "config/read",
                json!({"cwd":home,"includeLayers":false}),
                None,
            )
            .await
            .map_err(|_| anyhow::anyhow!("Could not read the effective Codex configuration"))?;
        let registrations = profile["config"]["mcp_servers"]
            .as_object()
            .context("Codex omitted its configured MCP server map")?;
        let disabled_mcp = registrations
            .keys()
            .map(|name| (name.clone(), json!({"enabled":false})))
            .collect();
        let (commands, incoming) = mpsc::channel(64);
        let idle = IdleThreads::default();
        let driver = tokio::spawn(drive(rpc, incoming, Arc::clone(&idle), Arc::clone(usage)));
        let connection = Connection {
            commands,
            idle,
            disabled_mcp: Arc::new(disabled_mcp),
        };
        *slot = Some(Instance {
            executable: identity,
            connection: connection.clone(),
            driver,
        });
        Ok(connection)
    }

    pub(super) async fn invalidate(&self, connection: &Connection) {
        let mut slot = self.instance.lock().await;
        if let Some(instance) = slot.as_mut().filter(|i| i.connection.commands.same_channel(&connection.commands)) {
            instance.executable = None;
        }
    }

    pub async fn release_closed(&self, store: &crate::store::Store) -> Result<()> {
        let instance = self.instance.lock().await;
        if let Some(instance) = instance.as_ref() {
            instance.connection.release_closed(store)?;
        }
        Ok(())
    }

    pub async fn shutdown(&self) {
        if let Some(instance) = self.instance.lock().await.take() {
            let mut driver = instance.driver;
            if timeout(Duration::from_secs(5), async {
                let _ = instance.connection.commands.send(Command::Shutdown).await;
                let _ = (&mut driver).await;
            })
            .await
            .is_err()
            {
                driver.abort();
                let _ = driver.await;
            }
        }
    }
}

impl Connection {
    pub async fn open(
        &self,
        settings: ThreadSettings<'_>,
        saved: Option<&Conversation>,
    ) -> Result<Opened> {
        self.open_session(settings, saved, true).await
    }

    async fn open_session(
        &self, settings: ThreadSettings<'_>, saved: Option<&Conversation>, allow_new: bool,
    ) -> Result<Opened> {
        let model = settings.model;
        let model_provider = saved.and_then(|c| c.model_provider.as_deref());
        let effort = settings.effort;
        let effort_changed = saved.is_some_and(|c| c.effort.as_deref() != effort);
        if let Some(saved) = saved {
            ensure!(saved.runtime == RUNTIME && saved.model.as_deref() == Some(model)
                && saved.fast == settings.fast, "Codex desk session changed");
            ensure!(!effort_changed || (allow_new && effort.is_some()), "Codex effort cannot be reset in place");
            // A resident thread already passed policy and MCP verification.
            // Check its permission mode before rebuilding the launch config.
            let idle = self.idle.lock().expect("idle threads").remove(&saved.id);
            if let Some((_, mode)) = idle {
                if mode == settings.mode {
                    let mut conversation = saved.clone();
                    conversation.effort = effort.map(str::to_owned);
                    return Ok(Opened { text_only: false, conversation, resumed: true, effort_changed });
                }
                self.disconnect(saved.id.clone()).await;
            }
        }
        let mut mcp = self.disabled_mcp.as_ref().clone();
        for (name, config) in settings.mcp_servers.into_iter().flatten() {
            let mut config = serde_json::to_value(config)?;
            if config["enabled"].is_null() {
                config["enabled"] = json!(true);
            }
            mcp.insert(name.clone(), config);
        }
        let approval_policy = approval_policy(settings.mode);
        let (sandbox, sandbox_type) = sandbox(settings.mode);
        let service_tier = if settings.fast { "priority" } else { "default" };
        let mut params = json!({
            "model":model, "serviceTier":service_tier, "cwd":settings.cwd, "runtimeWorkspaceRoots":[settings.cwd],
            "approvalPolicy":approval_policy, "approvalsReviewer":"user", "sandbox":sandbox,
            "developerInstructions":settings.developer,
            "config":{
                "mcp_servers":mcp,
                "thread_unload_delay_secs":0,
                "sandbox_workspace_write":{"network_access":false}
            }
        });
        if settings.summary_only {
            // A per-thread features table replaces the resident launch flags
            // on some CLIs. Keep every isolation flag when removing shell tools.
            params["config"]["features"] = json!({
                "shell_tool":false, "unified_exec":false, "apply_patch_freeform":false,
                "apps":false, "plugins":false, "code_mode":false, "code_mode_only":false,
                "codex_hooks":false, "computer_use":false, "shell_snapshot":false,
                "multi_agent":false, "multi_agent_v2":false, "skill_mcp_dependency_install":false
            });
            params["approvalPolicy"] = json!("never");
        }
        if let Some(provider) = model_provider {
            params["modelProvider"] = json!(provider);
        }
        if let Some(effort) = effort {
            params["config"]["model_reasoning_effort"] = json!(effort);
        }
        let expected_approval = params["approvalPolicy"].clone();
        let (opened, resumed) = if let Some(saved) = saved {
            let mut resume = params.clone();
            resume["threadId"] = json!(saved.id);
            resume["excludeTurns"] = json!(true);
            // Reattach with the saved settings, then change effort in
            // turn/start. A missing rollout must start with the NEW effort.
            if effort_changed {
                if let Some(previous) = &saved.effort {
                    resume["config"]["model_reasoning_effort"] = json!(previous);
                } else {
                    resume["config"].as_object_mut().unwrap().remove("model_reasoning_effort");
                }
            }
            match self.call("thread/resume", resume, None).await {
                Ok(opened) => (opened, true),
                Err(error) if allow_new && error.is::<Rejected>() => (self.start(params, false).await?, false),
                Err(error) => return Err(error),
            }
        } else {
            ensure!(allow_new, "A saved desk session is required");
            (self.start(params, settings.ephemeral).await?, false)
        };

        let id = field(&opened["thread"], "id")?;
        let expected_effort = if resumed { saved.and_then(|c| c.effort.as_deref()) } else { effort };
        let verified = async {
            ensure!(
                opened["cwd"] == json!(settings.cwd)
                    && opened["runtimeWorkspaceRoots"] == json!([settings.cwd])
                    && opened["approvalPolicy"] == expected_approval
                    && opened["sandbox"]["type"] == sandbox_type
                    && (settings.mode == PermissionMode::AllowAll || opened["sandbox"]["networkAccess"] == false),
                "Codex did not confirm the desk working directory and permission policy"
            );
            ensure!(
                opened["model"] == model
                    && model_provider.is_none_or(|provider| opened["modelProvider"] == provider)
                    && expected_effort.is_none_or(|effort| opened["reasoningEffort"] == effort)
                    && (!resumed || saved.is_some_and(|saved| saved.id == id)),
                "Codex did not confirm the desk conversation settings"
            );
            // Older CLIs can omit the tier entirely. Only accept that for
            // ordinary service, and reject any explicitly conflicting tier.
            ensure!(
                opened["serviceTier"] == service_tier || (!settings.fast && opened["serviceTier"].is_null()),
                "Codex did not acknowledge the requested service tier {service_tier}"
            );
            self.verify_mcp(id, &mcp, settings.summary_only).await
        }
        .await;
        if let Err(error) = verified {
            self.disconnect(id.to_owned()).await;
            return Err(error);
        }

        Ok(Opened {
            text_only: settings.summary_only,
            conversation: Conversation {
                id: id.to_owned(),
                runtime: RUNTIME.to_owned(),
                model_provider: opened["modelProvider"].as_str().map(str::to_owned),
                model: Some(model.to_owned()),
                // Preserve the requested setting so an omitted effort can resume with the CLI default.
                effort: effort.map(str::to_owned),
                fast: settings.fast,
            },
            resumed,
            effort_changed: resumed && effort_changed,
        })
    }

    async fn start(&self, mut params: Value, ephemeral: bool) -> Result<Value> {
        params["ephemeral"] = json!(ephemeral);
        params["allowProviderModelFallback"] = json!(false);
        self.call("thread/start", params, None).await
    }

    async fn verify_mcp(&self, id: &str, configured: &Map<String, Value>, summary_only: bool) -> Result<()> {
        let status = self
            .call(
                "mcpServerStatus/list",
                json!({
                    "threadId":id, "detail":"toolsAndAuthOnly"
                }),
                None,
            )
            .await?;
        let rows = status["data"]
            .as_array()
            .context("Codex returned invalid MCP status")?;
        ensure!(
            status["nextCursor"].is_null()
                && rows.iter().all(|row| {
                    if summary_only && row["runtimeStatus"] == "disabled" && row["tools"].as_object().is_some_and(Map::is_empty) && row["toolsError"].is_null() { return true; }
                    let Some(config) = row["name"].as_str().and_then(|name| configured.get(name)) else {
                        return false;
                    };
                    row["pluginId"].is_null()
                        && row["environmentId"].is_null()
                        && (config["enabled"] == true || (
                            row["runtimeStatus"] == "disabled"
                                && row["tools"].as_object().is_some_and(Map::is_empty)
                                && row["toolsError"].is_null()
                        ))
                }),
            "Codex did not confirm the desk MCP configuration"
        );
        Ok(())
    }

    pub fn keep(&self, id: String, mode: PermissionMode) {
        self.idle
            .lock()
            .expect("idle threads")
            .insert(id, (Instant::now(), mode));
    }

    fn release_closed(&self, store: &crate::store::Store) -> Result<()> {
        if self.idle.lock().expect("idle threads").is_empty() {
            return Ok(());
        }
        store.release_closed_desk_threads(RUNTIME, |id| self.release_idle(&id))
    }

    // Once an automatic switch replaces the saved session, it cannot be
    // resumed. Leave the idle timeout in charge if the command queue is full.
    pub(super) fn release_idle(&self, id: &str) {
        let mut idle = self.idle.lock().expect("idle threads");
        if idle.contains_key(id) && self.commands.try_send(Command::Disconnect(id.to_owned())).is_ok() {
            idle.remove(id);
        }
    }

    pub async fn disconnect(&self, id: String) {
        let _ = self.commands.send(Command::Disconnect(id)).await;
    }

    pub(super) async fn compact(
        &self, saved: &Conversation, settings: ThreadSettings<'_>,
    ) -> Result<Outcome> {
        let mode = settings.mode;
        self.open_session(settings, Some(saved), false).await?;
        let result = self.compact_open_thread(&saved.id).await;
        if result.is_ok() {
            self.keep(saved.id.clone(), mode);
        } else {
            self.disconnect(saved.id.clone()).await;
        }
        result
    }

    async fn compact_open_thread(&self, thread: &str) -> Result<Outcome> {
        // The RPC only acknowledges acceptance. Its response contains no turn ID.
        let (tx, mut events) = mpsc::unbounded_channel();
        if let Err(error) = self.call("thread/compact/start", json!({"threadId":thread}), Some(tx)).await {
            if matches!(error.downcast_ref::<Rejected>(), Some(Rejected(_, Some(-32601)))) {
                return Ok(Outcome::Unsupported);
            }
            return Err(error);
        }
        let mut turn = None;
        match timeout(TURN_TIMEOUT, follow_compaction(&mut events, thread, &mut turn)).await {
            Ok(result) => result,
            Err(_) => {
                if let Some(turn) = turn {
                    let _ = self.call("turn/interrupt", json!({"threadId":thread, "turnId":turn}), None).await;
                    let _ = timeout(RPC_TIMEOUT, async {
                        while let Some(frame) = events.recv().await {
                            if frame["method"] == "turn/completed" && frame["params"]["turn"]["id"] == turn {
                                break;
                            }
                        }
                    }).await;
                }
                bail!("Codex compaction timed out")
            }
        }
    }

    pub async fn summarize(
        &self, conversation: &Conversation, input: String, deadline: TokioInstant,
    ) -> Result<String> {
        let (tx, mut events) = mpsc::unbounded_channel();
        let thread = &conversation.id;
        let started = tokio::time::timeout_at(deadline, self.call("turn/start", json!({
            "threadId":thread,
            "input":[{"type":"text","text":input,"text_elements":[]}],
            "effort":conversation.effort,
            "approvalPolicy":"never",
            "sandboxPolicy":{"type":"readOnly","networkAccess":false},
        }), Some(tx))).await.context("Model summary start timed out")??;
        let turn = field(&started["turn"], "id")?;
        let remaining = deadline.saturating_duration_since(TokioInstant::now());
        let result = follow(&mut events, thread, turn, conversation.fast, &|| Ok(false), None, remaining, &mut Default::default(), None).await;
        if result.is_err() {
            let _ = self.call("turn/interrupt", json!({"threadId":thread,"turnId":turn}), None).await;
        }
        result?.context("Status summarization did not complete")
    }

    pub async fn turn(
        &self,
        opened: &Opened,
        text: String,
        server: &Server,
        desk_turn: &Turn,
        mcp_servers: Option<&BTreeMap<String, toml::Table>>,
        allow_steering: bool,
        allow_recovery: bool,
    ) -> Result<Option<String>> {
        self.turn_inner(opened, text, server, desk_turn, mcp_servers, allow_steering, allow_recovery, true).await
    }

    async fn turn_inner(
        &self, opened: &Opened, text: String, server: &Server, desk_turn: &Turn,
        mcp_servers: Option<&BTreeMap<String, toml::Table>>, allow_steering: bool,
        may_resume: bool, first_attempt: bool,
    ) -> Result<Option<String>> {
        let conversation = &opened.conversation;
        let cancelled = || server.store.cancel_requested(desk_turn);
        if cancelled()? {
            return Ok(None);
        }
        let thread = &conversation.id;
        let (tx, mut events) = mpsc::unbounded_channel();
        let mut input = vec![json!({"type":"text","text":text,"text_elements":[]})];
        if first_attempt {
            input.extend(desk_turn.attachments.iter().filter(|file| file.is_image()).map(|file| {
                json!({"type":"localImage","path":crate::attachments::path(&server.home, file)})
            }));
        }
        let mode = desk_turn.permission_mode;
        let (_, sandbox_type) = sandbox(mode);
        let mut sandbox_policy = json!({"type":sandbox_type});
        if mode != PermissionMode::AllowAll {
            sandbox_policy["networkAccess"] = json!(false);
        }
        if sandbox_type == "workspaceWrite" {
            sandbox_policy["writableRoots"] = json!([server.home]);
        }
        let mut params = json!({
            "threadId":thread,"input":input,
            "approvalPolicy":approval_policy(mode),"approvalsReviewer":"user","sandboxPolicy":sandbox_policy,
            "collaborationMode":{
                "mode":if mode == PermissionMode::Plan {"plan"} else {"default"},
                "settings":{"model":conversation.model,"reasoning_effort":conversation.effort,"developer_instructions":null}
            }
        });
        if opened.text_only {
            // Do not load the interactive planning instructions or widen the
            // isolated thread's approval policy when sending a text-only turn.
            params.as_object_mut().unwrap().remove("collaborationMode");
            params["approvalPolicy"] = json!("never");
        }
        if let Some(effort) = &conversation.effort {
            params["effort"] = json!(effort);
        }
        let posts = server.store.subscribe_chat_posts();
        let mut recovery_posts = posts.resubscribe();
        let mut usage = ContextUsage::measured(&server.home);
        if let Some(measurement) = usage.measurement.as_mut() {
            // Measure the serialized text sent in turn/start. This excludes
            // session instructions, images and any provider-side history.
            measurement.turn_text_bytes = params["input"][0]["text"].as_str().map(str::len);
        }
        let started = self.call("turn/start", params, Some(tx)).await?;
        let turn = field(&started["turn"], "id")?;
        let terminal = matches!(started["turn"]["status"].as_str(), Some("completed" | "interrupted" | "failed"));
        // A worker notification can occupy the front desk while the user is
        // correcting the plan. Only chat posts can steer it. The original
        // source and permission checks on the turn stay in force.
        let mut steering = (allow_steering && !terminal && matches!(desk_turn.source(), "user" | "worker_event"))
            .then(|| Steering::new(server, desk_turn, self, thread, turn, posts));
        let approval = McpApproval { connection: self, server, turn: desk_turn, mcp_servers };
        let result = async {
            // Only an acknowledged native turn has applied the override.
            // Failed persistence goes through normal interruption and drain.
            if first_attempt && opened.effort_changed {
                server.store.update_conversation_effort(&desk_turn.thread_id, conversation)?;
            }
            follow_with_idle(&mut events, thread, turn, conversation.fast, &cancelled,
                Some(&approval), TURN_TIMEOUT, INTERACTIVE_BUDGET, &mut usage, steering.as_mut()).await
        }.await;
        if let Ok(output) = result {
            if let Some(steering) = &mut steering {
                steering.settle(&mut usage).await?;
            }
            // Failed and interrupted are terminal. Never turn them into empty
            // successful replies (which would send a follow-up), or interrupt twice.
            let output = output.context("Codex desk turn did not complete")?;
            // An isolated consultation has no desk MCP servers and its own
            // context. Only the resumable front session owns this meter.
            if mcp_servers.is_some() {
                server.store.set_desk_context_usage(&desk_turn.thread_id, usage.percent())?;
                server.announce_changes();
            }
            if !may_resume && output.trim().is_empty() {
                bail!("Codex recovery ended without a reply")
            }
            return Ok(Some(output));
        }

        // Drain the terminal event so only this turn is interrupted and the
        // next message on this thread can safely reuse the conversation.
        if let Some(steering) = &mut steering {
            steering.stop_sending();
        }
        let interrupted = self
            .call(
                "turn/interrupt",
                json!({"threadId":thread,"turnId":turn}),
                None,
            )
            .await;
        // Completion can race with the interrupt request.
        if let Err(error) = interrupted {
            if !error.is::<Rejected>() {
                if let Some(steering) = &mut steering {
                    steering.settle(&mut usage).await?;
                }
                return Err(error);
            }
        }
        let mut terminal_status = None;
        let mut drain_uncertain = false;
        let drained = follow_loop(&mut events, thread, turn, false, &|| Ok(false), None,
            RPC_TIMEOUT, None, &mut usage, steering.as_mut(), Some(&mut terminal_status),
            Some(&mut drain_uncertain)).await;
        if let Some(steering) = &mut steering {
            steering.settle(&mut usage).await?;
        }
        let drained = drained.context("Codex did not finish its interrupted desk turn")?;
        if cancelled()? {
            return Ok(None);
        }
        if result.as_ref().err().and_then(|error| error.downcast_ref::<DeskIdleTimeout>())
            .is_some_and(|idle| !idle.unfinished_tool) {
            if let Some(reply) = drained {
                ensure!(!reply.trim().is_empty(), "Codex completed during recovery without a confirmed reply");
                return Ok(Some(reply));
            }
            let steer_pending = steering.as_ref().is_some_and(|steering| steering.has_pending());
            let mut fresh_input = false;
            loop {
                match recovery_posts.try_recv() {
                    Ok(id) => fresh_input |= id == desk_turn.thread_id,
                    Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => { fresh_input = true; break; }
                    Err(_) => break,
                }
            }
            if terminal_status.as_deref() == Some("interrupted") && !drain_uncertain && !terminal && may_resume && !steer_pending && !fresh_input && !server.store.has_chat_followup(desk_turn)?
                && server.store.conversation(&desk_turn.thread_id)?.as_ref() == Some(conversation) {
                // This follow-up cannot recover again, but a new user correction
                // can still reach its own native turn while recovery is running.
                return Box::pin(self.turn_inner(opened, RESUME_CUE.to_owned(), server,
                    desk_turn, mcp_servers, allow_steering, false, false)).await;
            }
            bail!("Codex desk turn stopped after inactivity; recovery requires a fresh user message")
        }
        result
    }

    async fn call(
        &self,
        method: &'static str,
        params: Value,
        stream: Option<mpsc::UnboundedSender<Value>>,
    ) -> Result<Value> {
        let (reply, receive) = oneshot::channel();
        timeout(RPC_TIMEOUT, async {
            self.commands
                .send(Command::Call {
                    method,
                    params,
                    reply,
                    stream,
                })
                .await
                .map_err(|_| anyhow::anyhow!("Codex app-server stopped"))?;
            Ok::<_, anyhow::Error>(receive.await.context("Codex app-server stopped")??)
        })
        .await
        .with_context(|| format!("Codex {method} timed out"))?
    }
}

struct McpApproval<'a> {
    connection: &'a Connection,
    server: &'a Server,
    turn: &'a Turn,
    mcp_servers: Option<&'a BTreeMap<String, toml::Table>>,
}

impl McpApproval<'_> {
    async fn handle(&self, frame: &Value) -> Result<()> {
        let id = &frame["id"];
        let params = &frame["params"];
        if frame["method"] != "mcpServer/elicitation/request" {
            let response = self.native_request(frame).await?;
            return self.respond(id, response).await;
        }
        let name = field(params, "serverName")?;
        let message = field(params, "message")?;
        let configured = self.mcp_servers.and_then(|servers| servers.get(name));
        let enabled = configured.is_some_and(|config| {
            config.get("enabled").and_then(toml::Value::as_bool).unwrap_or(true)
        });
        // An empty MCP form asks for consent. Other forms need their own input UI.
        let action = if enabled
            && params["mode"] == "form"
            && params["requestedSchema"]["properties"].as_object().is_some_and(Map::is_empty)
        {
            super::ask_approval(
                self.server,
                self.turn,
                &format!("mcp-{}-{id}", self.turn.cursor),
                format!("{name}\n{message}"),
            ).await?
        } else {
            "decline"
        };
        self.respond(id, json!({
            "action": action,
            "content": if action == "accept" { json!({}) } else { Value::Null }
        })).await
    }

    async fn native_request(&self, frame: &Value) -> Result<Value> {
        let method = field(frame, "method")?;
        let params = &frame["params"];
        let prompt = format!("native-{}-{}", self.turn.cursor, frame["id"]);
        if method == "item/tool/requestUserInput" {
            let answers = super::ask_fields(self.server, self.turn, &prompt, &params["questions"]).await?
                .unwrap_or_default().into_iter().map(|(id, text)| (id, json!({"answers":[text]})))
                .collect::<Map<_, _>>();
            return Ok(json!({"answers":answers}));
        }
        let text = params["command"].as_str().or_else(|| params["reason"].as_str())
            .unwrap_or(match method {
                "item/fileChange/requestApproval" => "Codex file change",
                "item/permissions/requestApproval" => "Codex permissions request",
                _ => "Codex command execution",
            });
        let decision = super::ask_approval(self.server, self.turn, &prompt, text.to_owned()).await?;
        Ok(if method == "item/permissions/requestApproval" {
            json!({"scope":"turn","permissions":if decision == "accept" {params["permissions"].clone()} else {json!({})}})
        } else {
            json!({"decision":decision})
        })
    }

    async fn respond(&self, id: &Value, result: Value) -> Result<()> {
        self.connection.commands.send(Command::Respond(json!({"id":id,"result":result})))
            .await.map_err(|_| anyhow::anyhow!("Codex stopped awaiting a native response"))
    }
}

fn native_request(method: &str) -> bool {
    matches!(method, "mcpServer/elicitation/request" | "item/commandExecution/requestApproval"
        | "item/fileChange/requestApproval" | "item/permissions/requestApproval" | "item/tool/requestUserInput")
}

fn sandbox(mode: PermissionMode) -> (&'static str, &'static str) {
    match mode {
        PermissionMode::Confirm | PermissionMode::Plan => ("read-only", "readOnly"),
        PermissionMode::AcceptEdits | PermissionMode::Auto => ("workspace-write", "workspaceWrite"),
        PermissionMode::AllowAll => ("danger-full-access", "dangerFullAccess"),
    }
}

fn approval_policy(mode: PermissionMode) -> Value {
    match mode {
        PermissionMode::Confirm | PermissionMode::AllowAll => CodexApproval::Untrusted,
        PermissionMode::AcceptEdits | PermissionMode::Auto => CodexApproval::OnRequest,
        PermissionMode::Plan => CodexApproval::ElicitationOnly,
    }.native_policy()
}

#[derive(Default)]
struct ContextUsage {
    tokens: Option<u64>,
    window: Option<u64>,
    measurement: Option<measurement::TurnMeasurement>,
}

impl ContextUsage {
    fn measured(home: &Path) -> Self {
        Self { measurement: measurement::TurnMeasurement::new(home), ..Self::default() }
    }

    fn measure_event(&mut self, frame: &Value, turn: &str) {
        if let Some(measurement) = &mut self.measurement {
            measurement.observe(frame, turn);
        }
    }

    fn observe(&mut self, update: &Value) {
        let last = &update["last"];
        let tokens = last["totalTokens"].as_u64().or_else(|| {
            last["inputTokens"].as_u64().map(|input| {
                input.saturating_add(last["outputTokens"].as_u64().unwrap_or(0))
            })
        });
        self.tokens = tokens.or(self.tokens);
        self.window = update["modelContextWindow"].as_u64().or(self.window);
    }

    fn percent(&self) -> Option<u8> {
        super::context_percent(self.tokens?, self.window?)
    }
}

async fn follow_compaction(
    events: &mut mpsc::UnboundedReceiver<Value>, thread: &str, turn: &mut Option<String>,
) -> Result<Outcome> {
    let mut boundary = false;
    let mut usage = ContextUsage::default();
    while let Some(frame) = events.recv().await {
        let params = &frame["params"];
        if params["threadId"] != thread {
            continue;
        }
        match frame["method"].as_str() {
            Some("turn/started") if turn.is_none() => {
                *turn = Some(field(&params["turn"], "id")?.to_owned());
            }
            Some("item/completed" | "thread/compacted")
                if frame["method"] == "thread/compacted" || params["item"]["type"] == "contextCompaction" =>
            {
                let id = field(params, "turnId")?;
                boundary |= turn.get_or_insert_with(|| id.to_owned()) == id;
            }
            Some("thread/tokenUsage/updated") if turn.as_ref().is_some_and(|id| params["turnId"] == *id) => {
                usage.observe(&params["tokenUsage"]);
            }
            Some("turn/completed") if turn.as_ref().is_some_and(|id| params["turn"]["id"] == *id) => {
                ensure!(params["turn"]["status"] == "completed" && boundary,
                    "Codex did not confirm context compaction");
                return Ok(Outcome::Completed(usage.percent()));
            }
            _ => {}
        }
    }
    bail!("Codex closed the compaction stream")
}

// A launcher may survive an upgrade, or the package can change mid-turn.
// Only inspect native error fields, never text written by the model or user.
fn missing_helper(error: &Value) -> bool {
    error["message"].as_str().is_some_and(|message| {
        message.contains("codex-code-mode-host") && (message.contains("ENOENT")
            || message.contains("No such file or directory") || message.contains("(os error 2)"))
    })
}

async fn follow(
    events: &mut mpsc::UnboundedReceiver<Value>,
    thread: &str,
    turn: &str,
    fast: bool,
    cancelled: &impl Fn() -> Result<bool>,
    approval: Option<&McpApproval<'_>>,
    budget: Duration,
    usage: &mut ContextUsage,
    steering: Option<&mut Steering<'_>>,
) -> Result<Option<String>> {
    follow_loop(events, thread, turn, fast, cancelled, approval, budget, None, usage, steering, None, None).await
}

async fn follow_with_idle(
    events: &mut mpsc::UnboundedReceiver<Value>, thread: &str, turn: &str, fast: bool,
    cancelled: &impl Fn() -> Result<bool>, approval: Option<&McpApproval<'_>>,
    idle: Duration, overall: Duration, usage: &mut ContextUsage,
    steering: Option<&mut Steering<'_>>,
) -> Result<Option<String>> {
    follow_loop(events, thread, turn, fast, cancelled, approval, idle, Some(overall), usage, steering, None, None).await
}

// Publish each item's first token immediately. Adjacent deltas that have
// already arrived can share a checkpoint. Never read ahead past a boundary:
// cancellation and recovery still need the remaining events in the channel.
#[derive(Default)]
struct ReplyStream {
    item: Option<String>,
    text: String,
    shown: usize,
    pending: usize,
}

impl ReplyStream {
    fn flush(&mut self, desk: Option<&McpApproval<'_>>) -> Result<()> {
        if self.pending > 0 {
            if let Some(desk) = desk {
                super::preview(desk.server, desk.turn, &self.text[self.shown..], self.shown == 0)?;
            }
            self.shown = self.text.len();
            self.pending = 0;
        }
        Ok(())
    }

    fn push(&mut self, item: &str, delta: &str, queued: bool, desk: Option<&McpApproval<'_>>) -> Result<()> {
        let replace = self.item.as_deref() != Some(item);
        if replace {
            self.item = Some(item.to_owned());
            self.text.clear();
            self.shown = 0;
        }
        self.text.push_str(delta);
        self.pending += 1;
        if replace || !queued || self.pending >= 32 || self.text.len() - self.shown >= 4096 {
            self.flush(desk)?;
        }
        Ok(())
    }
}

async fn follow_loop(
    events: &mut mpsc::UnboundedReceiver<Value>, thread: &str, turn: &str, fast: bool,
    cancelled: &impl Fn() -> Result<bool>, approval: Option<&McpApproval<'_>>,
    budget: Duration, overall: Option<Duration>, usage: &mut ContextUsage,
    mut steering: Option<&mut Steering<'_>>,
    mut terminal_status: Option<&mut Option<String>>,
    mut drain_uncertain: Option<&mut bool>,
) -> Result<Option<String>> {
    let mut deadline = TokioInstant::now() + budget;
    let mut overall_deadline = overall.map(|duration| TokioInstant::now() + duration);
    let mut active_work_deadline = None;
    let mut active_items = HashSet::new();
    let mut tracking_uncertain = false;
    let mut tick = interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut tracking = approval.filter(|a| a.mcp_servers.is_some())
        .map(|a| super::activity::Tracking::new(a.server, a.turn));
    let mut final_text = None;
    let mut preview = ReplyStream::default();
    let desk = approval.filter(|a| a.mcp_servers.is_some());
    let mut tasks = desk.map(turn_tasks::Progress::new);
    loop {
        // A stream of deltas must not starve a stop or a new correction.
        // During a submission, consume queued client-ID evidence before an
        // RPC rejection can put that same message back on the regular queue.
        let observe_first = !events.is_empty() && steering.as_ref().is_some_and(|s| s.awaiting_user_item());
        let frame = tokio::select! {
            biased;
            _ = tick.tick() => {
                ensure!(!cancelled()?, "Codex desk turn cancelled");
                continue;
            }
            ready = Steering::ready(&mut steering), if !observe_first => {
                preview.flush(desk)?;
                if let Some(steering) = steering.as_mut() {
                    steering.process(ready, usage)?;
                }
                continue;
            }
            frame = events.recv() => frame.context("Codex stopped delivering desk turn events")?,
            _ = sleep_until(if active_items.is_empty() { deadline } else {
                active_work_deadline.unwrap_or(deadline)
            }.min(overall_deadline.unwrap_or(deadline))) => {
                if overall_deadline.is_some_and(|end| TokioInstant::now() >= end) {
                    return Err(DeskHardTimeout.into());
                }
                if overall.is_some() { return Err(DeskIdleTimeout { unfinished_tool: tracking_uncertain || !active_items.is_empty() }.into()); }
                bail!("Codex desk turn timed out")
            },
        };
        let params = &frame["params"];
        if preview.pending > 0 && !(frame["method"] == "item/agentMessage/delta"
            && params["threadId"] == thread && params["turnId"] == turn
            && params["itemId"].as_str() == preview.item.as_deref()
            && params["delta"].as_str().is_some_and(|delta| !delta.is_empty())) {
            preview.flush(desk)?;
        }
        if params["threadId"] != thread {
            continue;
        }
        if let Some(uncertain) = drain_uncertain.as_mut() {
            if params["turnId"] == turn &&
                (native_request(frame["method"].as_str().unwrap_or(""))
                    || matches!(frame["method"].as_str(), Some("item/started" | "item/completed"))
                        && matches!(params["item"]["type"].as_str(),
                            Some("commandExecution" | "fileChange" | "mcpToolCall" | "dynamicToolCall"))) {
                **uncertain = true;
            }
        }
        let completed_now = frame["method"] == "turn/completed" && params["turn"]["id"] == turn;
        if !completed_now && overall_deadline.is_some_and(|end| TokioInstant::now() >= end) {
            return Err(DeskHardTimeout.into());
        }
        let mut lifecycle_progress = false;
        if overall.is_some() && params["turnId"] == turn {
            let item = &params["item"];
            if matches!(item["type"].as_str(), Some(
                "commandExecution" | "fileChange" | "mcpToolCall" | "dynamicToolCall")) {
                if let Some(id) = item["id"].as_str().filter(|id| !id.is_empty()) {
                    match frame["method"].as_str() {
                        Some("item/started") => {
                            if active_items.len() >= 32 && !active_items.contains(id) {
                                tracking_uncertain = true;
                            } else if active_items.insert(id.to_owned()) {
                                lifecycle_progress = true;
                                active_work_deadline = Some(TokioInstant::now() + ACTIVE_WORK_TIMEOUT);
                            }
                        }
                        Some("item/completed") => {
                            lifecycle_progress = active_items.remove(id);
                            if !lifecycle_progress { tracking_uncertain = true; }
                            if active_items.is_empty() { active_work_deadline = None; }
                        }
                        _ => {}
                    }
                } else {
                    tracking_uncertain = true;
                }
            }
        }
        let matching_turn = params["turnId"] == turn || params["turn"]["id"] == turn;
        let item = &params["item"];
        let meaningful = match frame["method"].as_str() {
            Some("item/agentMessage/delta") => params["delta"].as_str().is_some_and(|delta| !delta.is_empty()),
            Some("item/completed") if item["type"] == "agentMessage" =>
                item["error"].is_null() && item["text"].as_str().is_some_and(|text| !text.trim().is_empty()),
            Some("item/started" | "item/completed") => lifecycle_progress,
            _ => false,
        };
        if overall.is_some() && matching_turn && meaningful {
            deadline = TokioInstant::now() + budget;
        }
        usage.measure_event(&frame, turn);
        if params["turnId"] == turn {
            if let Some(tasks) = &mut tasks {
                tasks.observe(&frame)?;
            }
            if let (Some(tracking), Some(method @ ("item/started" | "item/completed"))) =
                (&mut tracking, frame["method"].as_str())
            {
                tracking.observe(method, params);
            }
        }
        match frame["method"].as_str() {
            Some("item/completed") if params["item"]["type"] == "userMessage" => {
                if let Some(steering) = &mut steering {
                    // A matching user item is actual progress, unlike an RPC
                    // acknowledgment. Keep the overall and tool limits intact.
                    if steering.observe_user(params, usage)? && overall.is_some() {
                        deadline = TokioInstant::now() + budget;
                    }
                }
            }
            Some("model/rerouted") if fast && (params["turnId"].is_null() || params["turnId"] == turn) => {
                // The original model's Fast acknowledgement no longer applies.
                // The caller interrupts this turn and discards the connection.
                bail!("Codex rerouted the Fast request to a different model")
            }
            Some("error" | "item/completed") if params["turnId"] == turn
                && (missing_helper(&params["error"]) || missing_helper(&params["item"]["error"])) =>
            {
                bail!("Codex could not start codex-code-mode-host")
            }
            Some("error") if params["turnId"] == turn => {
                bail!("Codex desk turn reported an error")
            }
            Some("item/completed") if params["turnId"] == turn
                && !params["item"]["error"].is_null() => {
                bail!("Codex desk tool reported an error")
            }
            Some(method) if native_request(method) && (params["turnId"].is_null() || params["turnId"] == turn) => {
                // A response can authorize work whose lifecycle has not arrived yet.
                // Never reconcile an idle turn after such a request.
                if overall.is_some() { tracking_uncertain = true; }
                if let Some(approval) = approval {
                    let started = TokioInstant::now();
                    tokio::select! {
                        result = approval.handle(&frame) => result?,
                        _ = approval.connection.commands.closed() => bail!("Codex stopped awaiting approval"),
                    }
                    deadline += started.elapsed();
                    if let Some(end) = &mut overall_deadline { *end += started.elapsed(); }
                    if let Some(end) = &mut active_work_deadline { *end += started.elapsed(); }
                }
            }
            Some("thread/tokenUsage/updated") if params["turnId"].is_null() || params["turnId"] == turn => {
                usage.observe(&params["tokenUsage"]);
            }
            Some("turn/completed") if params["turn"]["id"] == turn => {
                if let Some(status) = &mut terminal_status {
                    **status = params["turn"]["status"].as_str().map(str::to_owned);
                }
                return match params["turn"]["status"].as_str() {
                    Some("completed") => Ok(Some(final_text.filter(|text: &String| !text.trim().is_empty())
                        .unwrap_or(preview.text))),
                    _ => Ok(None),
                };
            }
            Some("item/completed") if params["turnId"] == turn
                && params["item"]["type"] == "mcpToolCall"
                && params["item"]["server"] == super::memory::NAME =>
            {
                if let Some(approval) = approval {
                    super::memory::tool_line(approval.server, approval.turn, field(&params["item"], "tool")?)?;
                }
            }
            Some("item/agentMessage/delta") if params["turnId"] == turn => {
                let delta = field(params, "delta")?;
                if delta.is_empty() {
                    continue;
                }
                preview.push(field(params, "itemId")?, delta, !events.is_empty(), desk)?;
            }
            Some("item/completed")
                if params["turnId"] == turn && params["item"]["type"] == "agentMessage" =>
            {
                let item = &params["item"];
                if item["phase"] != "commentary" {
                    final_text = Some(field(item, "text")?.to_owned());
                }
                if preview.item.as_deref() == item["id"].as_str() {
                    preview.item = None;
                }
            }
            _ => {}
        }
    }
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name]
        .as_str()
        .filter(|s| name != "id" || !s.is_empty())
        .with_context(|| format!("Codex omitted {name}"))
}

async fn drive(
    mut rpc: CodexTransport,
    mut commands: mpsc::Receiver<Command>,
    idle: IdleThreads,
    usage: Arc<crate::rate_limits::Usage>,
) -> Result<()> {
    if let Some(limits) = rpc.take_rate_limits() {
        usage.record(None, limits);
    }
    let result = dispatch(&mut rpc, &mut commands, &idle, &usage).await;
    // Closing the receiver unblocks callers promptly on app-server death.
    drop(commands);
    let _ = rpc.shutdown().await;
    result
}

async fn dispatch(
    rpc: &mut CodexTransport,
    commands: &mut mpsc::Receiver<Command>,
    idle: &IdleThreads,
    usage: &crate::rate_limits::Usage,
) -> Result<()> {
    let mut pending: HashMap<u64, (&'static str, Reply)> = HashMap::new();
    let mut streams: HashMap<String, mpsc::UnboundedSender<Value>> = HashMap::new();
    let mut sequence = rpc.request_sequence();
    // Quota telemetry must never gate thread/start. Multiplex this optional
    // request and ignore its snapshot if a newer push arrives first.
    sequence += 1;
    let mut quota_request = Some(sequence);
    send(rpc, json!({"id":sequence, "method":"account/rateLimits/read", "params":{}})).await?;
    let mut clean = interval(Duration::from_secs(15));
    clean.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            cmd = commands.recv() => match cmd {
                Some(Command::Call { method, params, reply, stream }) => {
                    if reply.is_closed() {
                        continue;
                    }
                    if let Some(stream) = stream {
                        streams.insert(field(&params, "threadId")?.to_owned(), stream);
                    }
                    sequence += 1;
                    pending.insert(sequence, (method, reply));
                    send(rpc, json!({"id":sequence,"method":method,"params":params})).await?;
                }
                Some(Command::Respond(frame)) => send(rpc, frame).await?,
                Some(Command::Disconnect(id)) => {
                    streams.remove(&id);
                    unsubscribe(rpc, &mut sequence, id).await?;
                }
                Some(Command::Shutdown) | None => return Ok(()),
            },
            frame = rpc.read() => {
                let frame = frame.map_err(|_| anyhow::anyhow!("Codex app-server stream closed"))?;
                if let Some(limits) = rpc.take_rate_limits() {
                    quota_request = None;
                    usage.record(None, limits);
                }
                if let Some(method) = frame["method"].as_str() {
                    let native = native_request(method) && frame.get("id").is_some();
                    let forwarded = if native {
                        Some(frame.clone())
                    } else if frame.get("id").is_none() {
                        if matches!(method, "error" | "model/rerouted" | "thread/compacted"
                            | "item/agentMessage/delta" | "thread/tokenUsage/updated") {
                            Some(frame.clone())
                        } else {
                            turn_tasks::public_frame(method, &frame["params"])
                        }
                    } else {
                        None
                    };
                    if let Some(frame) = forwarded {
                        if let Some(thread) = frame["params"]["threadId"].as_str().map(str::to_owned) {
                            if let Some(stream) = streams.get(&thread) {
                                // A desk may be waiting on an approval.
                                if stream.send(frame).is_ok() {
                                    continue;
                                }
                                streams.remove(&thread);
                            }
                        }
                    }
                    if let Some(id) = frame.get("id") {
                        send(rpc, json!({"id":id,"error":{
                            "code":-32601,"message":"The desk cannot handle this native request"
                        }})).await?;
                    }
                } else if quota_request.is_some_and(|id| frame["id"] == id) {
                    use fuzukue_server_protocol::rate_limits::{self, RateLimits};
                    quota_request = None;
                    if let Some(result) = frame.get("result") {
                        usage.record(None, RateLimits::codex_account(result, rate_limits::now()));
                    }
                } else if let Some((method, reply)) = frame["id"].as_u64().and_then(|id| pending.remove(&id)) {
                    let value = frame.get("result").map(|result| {
                        if method == "turn/start" {
                            json!({"turn":turn_tasks::turn_identity(&result["turn"])})
                        } else {
                            result.clone()
                        }
                    }).ok_or_else(|| Rejected(method, frame["error"]["code"].as_i64()));
                    let _ = reply.send(value);
                }
            }
            _ = clean.tick() => {
                pending.retain(|_, (_, reply)| !reply.is_closed());
                streams.retain(|_, stream| !stream.is_closed());
                let mut expired = Vec::new();
                idle.lock().expect("idle threads").retain(|id, (last_used, _)| {
                    let keep = last_used.elapsed() < IDLE_TIMEOUT;
                    if !keep {
                        expired.push(id.clone());
                    }
                    keep
                });
                for id in expired {
                    unsubscribe(rpc, &mut sequence, id).await?;
                }
            }
        }
    }
}

async fn unsubscribe(rpc: &mut CodexTransport, sequence: &mut u64, id: String) -> Result<()> {
    *sequence += 1;
    send(
        rpc,
        json!({
            "id":*sequence,"method":"thread/unsubscribe","params":{"threadId":id}
        }),
    )
    .await
}

async fn send(rpc: &mut CodexTransport, frame: Value) -> Result<()> {
    rpc.send(frame)
        .await
        .map_err(|_| anyhow::anyhow!("Could not send to the Codex app-server"))
}

#[cfg(test)]
#[tokio::test]
async fn only_a_successful_matching_thread_and_turn_can_supply_the_reply() -> Result<()> {
    for status in ["completed", "failed", "interrupted"] {
        let (tx, mut events) = mpsc::unbounded_channel();
        for (thread, turn) in [("desk", "earlier"), ("another", "current")] {
            tx.send(json!({"method":"item/completed", "params":{
                "threadId":thread, "turnId":turn, "item":{"type":"agentMessage","text":"stale"}
            }}))?;
            tx.send(json!({"method":"turn/completed", "params":{
                "threadId":thread, "turn":{"id":turn,"status":"completed"}
            }}))?;
        }
        tx.send(json!({"method":"item/agentMessage/delta", "params":{
            "threadId":"desk", "turnId":"current", "itemId":"reply", "delta":"new"
        }}))?;
        tx.send(json!({"method":"turn/completed", "params":{
            "threadId":"desk", "turn":{"id":"current","status":status}
        }}))?;
        drop(tx);
        let reply = follow(&mut events, "desk", "current", false, &|| Ok(false), None,
            RPC_TIMEOUT, &mut ContextUsage::default(), None).await?;
        assert_eq!(reply.as_deref(), (status == "completed").then_some("new"));
    }
    Ok(())
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn interactive_progress_outlives_five_minutes_but_noise_does_not() -> Result<()> {
    let (tx, mut events) = mpsc::unbounded_channel();
    let waiter = tokio::spawn(async move {
        follow_with_idle(&mut events, "desk", "active", false, &|| Ok(false), None,
            Duration::from_secs(300), Duration::from_secs(1800), &mut ContextUsage::default(), None).await
    });
    tokio::task::yield_now().await;
    for _ in 0..6 {
        tokio::time::advance(Duration::from_secs(100)).await;
        tx.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"desk","turnId":"active","itemId":"reply","delta":"."}}))?;
        tx.send(json!({"method":"item/started","params":{"threadId":"other","turnId":"active"}}))?;
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());
    }
    tx.send(json!({"method":"turn/completed","params":{"threadId":"desk","turn":{"id":"active","status":"completed"}}}))?;
    assert_eq!(waiter.await??, Some("......".into()));

    let (tx, mut events) = mpsc::unbounded_channel();
    let waiter = tokio::spawn(async move {
        follow_with_idle(&mut events, "desk", "active", false, &|| Ok(false), None,
            Duration::from_secs(300), Duration::from_secs(1800), &mut ContextUsage::default(), None).await
    });
    tokio::task::yield_now().await;
    for _ in 0..4 {
        tokio::time::advance(Duration::from_secs(75)).await;
        tx.send(json!({"method":"item/started","params":{"threadId":"other","turnId":"active"}}))?;
        tokio::task::yield_now().await;
    }
    assert!(waiter.await?.unwrap_err().is::<DeskIdleTimeout>());
    Ok(())
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn worker_completion_verification_can_finish_after_five_minutes() -> Result<()> {
    let worker_event = Turn {
        thread_id: "front".into(), cursor: 1, text: "worker receipt".into(),
        attachments: Vec::new(), request_id: "worker:receipt".into(), work: None,
        cancel: false, permission_mode: PermissionMode::Confirm,
    };
    assert_eq!(worker_event.source(), "worker_event");
    let (tx, mut events) = mpsc::unbounded_channel();
    let waiter = tokio::spawn(async move {
        follow_with_idle(&mut events, "front", "verify", false, &|| Ok(false), None,
            TURN_TIMEOUT, INTERACTIVE_BUDGET, &mut ContextUsage::default(), None).await
    });
    tokio::task::yield_now().await;
    let projected = turn_tasks::public_frame("item/started", &json!({
        "threadId":"front", "turnId":"verify", "item":{"id":"tool-1", "type":"mcpToolCall",
            "arguments":{"private":"value"}}
    })).context("Tool lifecycle was not forwarded")?;
    assert!(projected["params"]["item"]["arguments"].is_null());
    tx.send(projected)?;
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(360)).await;
    assert!(!waiter.is_finished());
    tx.send(turn_tasks::public_frame("item/completed", &json!({
        "threadId":"front", "turnId":"verify", "item":{"id":"tool-1", "type":"mcpToolCall"}
    })).context("Tool completion was not forwarded")?)?;
    tx.send(json!({"method":"item/completed","params":{"threadId":"front","turnId":"verify",
        "item":{"type":"agentMessage","text":"Verified worker result"}}}))?;
    tx.send(json!({"method":"turn/completed","params":{"threadId":"front",
        "turn":{"id":"verify","status":"completed"}}}))?;
    assert_eq!(waiter.await??.as_deref(), Some("Verified worker result"));
    Ok(())
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn manual_cancellation_precedes_idle_recovery() -> Result<()> {
    let (_tx, mut events) = mpsc::unbounded_channel();
    let result = follow_with_idle(&mut events, "desk", "active", false, &|| Ok(true), None,
        Duration::from_secs(300), Duration::from_secs(1800), &mut ContextUsage::default(), None).await;
    assert!(result.unwrap_err().to_string().contains("cancelled"));
    Ok(())
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn overall_budget_stops_continuous_progress() -> Result<()> {
    let (tx, mut events) = mpsc::unbounded_channel();
    let waiter = tokio::spawn(async move {
        follow_with_idle(&mut events, "desk", "active", false, &|| Ok(false), None,
            Duration::from_secs(300), Duration::from_secs(650), &mut ContextUsage::default(), None).await
    });
    tokio::task::yield_now().await;
    for _ in 0..6 {
        tokio::time::advance(Duration::from_secs(100)).await;
        tx.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"desk","turnId":"active","itemId":"reply","delta":"."}}))?;
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_secs(51)).await;
    assert!(waiter.await?.unwrap_err().is::<DeskHardTimeout>());
    Ok(())
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn queued_terminal_completion_wins_before_idle_timeout() -> Result<()> {
    let (tx, mut events) = mpsc::unbounded_channel();
    tx.send(json!({"method":"item/completed","params":{"threadId":"desk","turnId":"active",
        "item":{"type":"agentMessage","text":"Finished"}}}))?;
    tx.send(json!({"method":"turn/completed","params":{"threadId":"desk",
        "turn":{"id":"active","status":"completed"}}}))?;
    tokio::time::advance(Duration::from_secs(500)).await;
    assert_eq!(follow_with_idle(&mut events, "desk", "active", false, &|| Ok(false), None,
        Duration::from_secs(1), Duration::from_secs(2), &mut ContextUsage::default(), None).await?, Some("Finished".into()));
    Ok(())
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn isolated_follow_keeps_its_original_deadline_despite_progress() -> Result<()> {
    let (tx, mut events) = mpsc::unbounded_channel();
    let waiter = tokio::spawn(async move {
        follow(&mut events, "desk", "isolated", false, &|| Ok(false), None,
            Duration::from_secs(300), &mut ContextUsage::default(), None).await
    });
    tokio::task::yield_now().await;
    for _ in 0..4 {
        tokio::time::advance(Duration::from_secs(75)).await;
        tx.send(json!({"method":"item/agentMessage/delta","params":{
            "threadId":"desk","turnId":"isolated","itemId":"reply","delta":"progress"}}))?;
        tokio::task::yield_now().await;
    }
    assert!(waiter.await?.unwrap_err().to_string().contains("timed out"));
    Ok(())
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn unfinished_tool_cannot_become_a_safe_idle_recovery() -> Result<()> {
    let (tx, mut events) = mpsc::unbounded_channel();
    let waiter = tokio::spawn(async move {
        follow_with_idle(&mut events, "desk", "active", false, &|| Ok(false), None,
            Duration::from_secs(300), Duration::from_secs(4000), &mut ContextUsage::default(), None).await
    });
    tokio::task::yield_now().await;
    tx.send(json!({"method":"item/started","params":{"threadId":"desk","turnId":"active",
        "item":{"id":"tool-1","type":"mcpToolCall"}}}))?;
    tokio::task::yield_now().await;
    tokio::time::advance(ACTIVE_WORK_TIMEOUT + Duration::from_secs(1)).await;
    assert!(waiter.await?.unwrap_err().downcast_ref::<DeskIdleTimeout>()
        .is_some_and(|idle| idle.unfinished_tool));
    Ok(())
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn lifecycle_tracking_overflow_blocks_idle_recovery() -> Result<()> {
    let (tx, mut events) = mpsc::unbounded_channel();
    let waiter = tokio::spawn(async move {
        follow_with_idle(&mut events, "desk", "active", false, &|| Ok(false), None,
            TURN_TIMEOUT, Duration::from_secs(4000), &mut ContextUsage::default(), None).await
    });
    tokio::task::yield_now().await;
    for id in 0..33 {
        tx.send(json!({"method":"item/started","params":{"threadId":"desk","turnId":"active",
            "item":{"id":format!("tool-{id}"),"type":"mcpToolCall"}}}))?;
    }
    tokio::task::yield_now().await;
    for id in 0..32 {
        tx.send(json!({"method":"item/completed","params":{"threadId":"desk","turnId":"active",
            "item":{"id":format!("tool-{id}"),"type":"mcpToolCall"}}}))?;
    }
    tokio::task::yield_now().await;
    tokio::time::advance(TURN_TIMEOUT + Duration::from_secs(1)).await;
    assert!(waiter.await?.unwrap_err().downcast_ref::<DeskIdleTimeout>()
        .is_some_and(|idle| idle.unfinished_tool));
    Ok(())
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn approval_request_blocks_idle_recovery() -> Result<()> {
    let (tx, mut events) = mpsc::unbounded_channel();
    let waiter = tokio::spawn(async move {
        follow_with_idle(&mut events, "desk", "active", false, &|| Ok(false), None,
            TURN_TIMEOUT, Duration::from_secs(4000), &mut ContextUsage::default(), None).await
    });
    tokio::task::yield_now().await;
    tx.send(json!({"method":"item/commandExecution/requestApproval","id":"approval",
        "params":{"threadId":"desk","turnId":"active","command":"test"}}))?;
    tokio::task::yield_now().await;
    tokio::time::advance(TURN_TIMEOUT + Duration::from_secs(1)).await;
    assert!(waiter.await?.unwrap_err().downcast_ref::<DeskIdleTimeout>()
        .is_some_and(|idle| idle.unfinished_tool));
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn terminal_drain_distinguishes_interrupted_failed_and_unknown() -> Result<()> {
    for status in ["interrupted", "failed", "completed"] {
        let (tx, mut events) = mpsc::unbounded_channel();
        tx.send(json!({"method":"turn/completed","params":{"threadId":"desk",
            "turn":{"id":"active","status":status}}}))?;
        drop(tx);
        let mut observed = None;
        let _ = follow_loop(&mut events, "desk", "active", false, &|| Ok(false), None,
            RPC_TIMEOUT, None, &mut ContextUsage::default(), None, Some(&mut observed), None).await?;
        assert_eq!(observed.as_deref(), Some(status));
    }
    let (tx, mut events) = mpsc::unbounded_channel();
    drop(tx);
    let mut observed = None;
    assert!(follow_loop(&mut events, "desk", "active", false, &|| Ok(false), None,
        RPC_TIMEOUT, None, &mut ContextUsage::default(), None, Some(&mut observed), None).await.is_err());
    assert!(observed.is_none());
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn fast_never_accepts_a_rerouted_model_for_the_current_turn() -> Result<()> {
    for (fast, id, rejected) in [(true, "t1", true), (true, "t0", false), (false, "t1", false)] {
        let (tx, mut events) = mpsc::unbounded_channel();
        tx.send(json!({"method":"model/rerouted","params":{"threadId":"desk","turnId":id,"toModel":"other"}}))?;
        tx.send(json!({"method":"turn/completed","params":{"threadId":"desk","turn":{"id":"t1","status":"completed"}}}))?;
        drop(tx);
        let reply = follow(&mut events, "desk", "t1", fast, &|| Ok(false), None,
            RPC_TIMEOUT, &mut ContextUsage::default(), None).await;
        assert_eq!(reply.is_err(), rejected);
    }
    Ok(())
}

#[cfg(test)]
mod tab_cleanup_tests {
    use super::*;
    use crate::store::{
        Store,
        tabs::{TabChange, TabOutcome},
    };
    use fuzukue_server_protocol::{DocumentLocator, EditorTab, EditorTabTarget, EventBody};

    fn fixture_tab(store: &Store, key: &str, change: TabChange) -> Result<EditorTab> {
        match store.change_editor_tab(key, change)? {
            TabOutcome::Applied(Some(tab)) => Ok(tab),
            _ => bail!("Expected fixture tab change"),
        }
    }

    fn close(store: &Store, tab: EditorTab, key: &str) -> Result<()> {
        fixture_tab(store, key, TabChange::Close(tab))?;
        Ok(())
    }

    #[test]
    fn editor_tab_cleanup_unsubscribes_only_after_views_and_reporting_finish() -> Result<()> {
        let home = tempfile::tempdir()?;
        let store = Store::open(&home.path().join("conversation.sqlite3"))?;
        let thread = store.create("Close this thread")?.id;
        let other = store.create("Keep this thread")?.id;
        let (commands, mut incoming) = mpsc::channel(1);
        let connection = Connection {
            commands,
            idle: IdleThreads::default(),
            disabled_mcp: Arc::default(),
        };
        for (thread, native_id) in [(&thread, "native-closed"), (&other, "native-open")] {
            store.set_conversation(thread, &Conversation {
                id: native_id.into(), runtime: RUNTIME.into(),
                model: None, model_provider: None, effort: None, fast: false,
            })?;
            connection.keep(native_id.into(), PermissionMode::Confirm);
        }

        let target = EditorTabTarget::Conversation { thread_id: thread.clone() };
        let tab = fixture_tab(&store, "open", TabChange::Open(target.clone()))?;
        let crate::store::documents::DocumentOutcome::Accepted(document) = store.register_document(
            &DocumentLocator {
                toryo_id: "fixture-pc".into(), root_id: "root".into(), relative_path: "test.md".into(),
            },
            "test.md",
            Some(&thread),
        )? else {
            bail!("Expected fixture document");
        };
        let doc_tab = fixture_tab(&store, "open-document", TabChange::Open(
            EditorTabTarget::Document { document_id: document.id },
        ))?;

        store.admit(&thread, "message", "Run a worker")?;
        let turn = store.active_turn(&thread)?.context("Missing active fixture turn")?;
        store.delegate(&thread, "fixture", &json!({"instruction": "Work"}), 1)?;
        let worker = store.active_workers()?.pop().context("Missing fixture worker")?;
        let finished = || EventBody::TurnFinished { outcome: "completed".into() };

        close(&store, tab, "close")?;
        connection.release_closed(&store)?;
        assert!(incoming.try_recv().is_err());
        let reopened = fixture_tab(&store, "restore", TabChange::Restore)?;
        assert_eq!(reopened.target, target);

        store.checkpoint(&turn, None, None, &[finished()])?;
        close(&store, reopened, "close-after-reopen")?;
        close(&store, doc_tab.clone(), "close-document")?;
        connection.release_closed(&store)?;
        assert!(incoming.try_recv().is_err(), "The worker is still running");

        store.finish_worker(&worker, "completed", "Fixture report", None, None, None)?;
        connection.release_closed(&store)?;
        assert!(incoming.try_recv().is_err(), "The report is still queued");
        assert!(store.admit_external_events()?);
        let reporting = store.active_turn(&thread)?.context("Missing report turn")?;
        connection.release_closed(&store)?;
        assert!(incoming.try_recv().is_err(), "The report turn is still running");

        let doc_tab = fixture_tab(&store, "reopen-document", TabChange::Open(doc_tab.target))?;
        store.checkpoint(&reporting, None, None, &[finished()])?;
        connection.release_closed(&store)?;
        assert!(incoming.try_recv().is_err(), "The document view still uses its parent");

        close(&store, doc_tab, "close-reopened-document")?;
        let reopened = fixture_tab(&store, "reopen-conversation", TabChange::Open(target))?;
        connection.release_closed(&store)?;
        assert!(incoming.try_recv().is_err(), "The reopened conversation uses its session");

        close(&store, reopened, "close-idle")?;
        assert!(connection.commands.try_send(Command::Respond(Value::Null)).is_ok());
        connection.release_closed(&store)?;
        assert!(connection.idle.lock().unwrap().contains_key("native-closed"));
        assert!(matches!(incoming.try_recv()?, Command::Respond(_)));

        connection.release_closed(&store)?;
        assert!(matches!(incoming.try_recv()?, Command::Disconnect(id) if id == "native-closed"));
        connection.release_closed(&store)?;
        assert!(incoming.try_recv().is_err());
        let idle = connection.idle.lock().unwrap();
        assert!(!idle.contains_key("native-closed"));
        assert!(idle.contains_key("native-open"));
        assert_eq!(store.conversation(&thread)?.unwrap().id, "native-closed");
        Ok(())
    }
}

#[cfg(test)]
mod compaction_tests {
    use super::*;

    async fn response(frames: impl IntoIterator<Item = Value>) -> Result<Outcome> {
        let (send, mut stream) = mpsc::unbounded_channel();
        for frame in frames {
            send.send(frame)?;
        }
        drop(send);
        follow_compaction(&mut stream, "desk", &mut None).await
    }

    #[tokio::test]
    async fn compaction_requires_a_matching_boundary_and_terminal_status() {
        let start = json!({"method":"turn/started","params":{"threadId":"desk","turn":{"id":"compact"}}});
        let boundary = json!({"method":"thread/compacted","params":{"threadId":"desk","turnId":"compact"}});
        let completed = json!({"method":"turn/completed","params":{
            "threadId":"desk","turn":{"id":"compact","status":"completed"}
        }});
        let other = json!({"method":"item/completed","params":{
            "threadId":"desk","turnId":"other","item":{"type":"contextCompaction"}
        }});
        let usage = json!({"method":"thread/tokenUsage/updated","params":{
            "threadId":"another","turnId":"compact","tokenUsage":{"modelContextWindow":100,"last":{"totalTokens":5}}
        }});
        assert!(response([start.clone(), other, completed.clone()]).await.is_err());
        assert!(response([start.clone(), boundary.clone()]).await.is_err());
        let mut interrupted = completed.clone();
        interrupted["params"]["turn"]["status"] = json!("interrupted");
        assert!(response([start.clone(), boundary.clone(), interrupted]).await.is_err());
        assert_eq!(response([start, boundary, usage, completed]).await.unwrap(), Outcome::Completed(None));
    }
}
