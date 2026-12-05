use crate::store::Conversation;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    ffi::OsString,
    path::Path,
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot, Mutex},
    task::JoinHandle,
    time::{interval, timeout, MissedTickBehavior},
};
use toryo_core::CodexTransport;

pub const RUNTIME: &str = "codex";
const RPC_TIMEOUT: Duration = Duration::from_secs(20);
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const TURN_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Default)]
pub struct CodexDesk {
    instance: Mutex<Option<Instance>>,
}

struct Instance {
    connection: Connection,
    driver: JoinHandle<Result<()>>,
}

#[derive(Clone)]
pub struct Connection {
    commands: mpsc::Sender<Command>,
    idle: IdleThreads,
    disabled_mcp: Arc<Map<String, Value>>,
}

type IdleThreads = Arc<StdMutex<HashMap<String, Instant>>>;
type Reply = oneshot::Sender<Result<Value, Rejected>>;

#[derive(Debug)]
struct Rejected(&'static str);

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
        stream: Option<mpsc::Sender<Value>>,
    },
    Disconnect(String),
    Shutdown,
}

pub struct Opened {
    pub conversation: Conversation,
    pub resumed: bool,
}

pub struct ThreadSettings<'a> {
    pub cwd: &'a Path,
    pub developer: &'a str,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub ephemeral: bool,
}

impl CodexDesk {
    pub async fn connection(&self, home: &Path) -> Result<Connection> {
        let mut slot = self.instance.lock().await;
        if let Some(instance) = slot.as_ref().filter(|instance| {
            !instance.driver.is_finished() && !instance.connection.commands.is_closed()
        }) {
            return Ok(instance.connection.clone());
        }

        let executable =
            std::env::var_os("FUZUKUE_SERVER_CODEX").unwrap_or_else(|| OsString::from("codex"));
        let mut rpc = CodexTransport::start_resident(&executable, home)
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
        let driver = tokio::spawn(drive(rpc, incoming, Arc::clone(&idle)));
        let connection = Connection {
            commands,
            idle,
            disabled_mcp: Arc::new(disabled_mcp),
        };
        *slot = Some(Instance {
            connection: connection.clone(),
            driver,
        });
        Ok(connection)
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
        let model = saved
            .and_then(|c| c.model.as_deref())
            .unwrap_or(settings.model);
        let model_provider = saved.and_then(|c| c.model_provider.as_deref());
        let effort = match saved.filter(|c| c.model.is_some()) {
            Some(c) => c.effort.as_deref(),
            None => settings.effort,
        };
        let mut params = json!({
            "model":model, "cwd":settings.cwd, "runtimeWorkspaceRoots":[settings.cwd],
            "approvalPolicy":"never", "sandbox":"read-only",
            "developerInstructions":settings.developer,
            "config":{
                "mcp_servers":self.disabled_mcp.as_ref(),
                "thread_unload_delay_secs":0,
                "sandbox_workspace_write":{"network_access":false}
            }
        });
        if let Some(provider) = model_provider {
            params["modelProvider"] = json!(provider);
        }
        if let Some(effort) = effort {
            params["config"]["model_reasoning_effort"] = json!(effort);
        }
        let (opened, resumed) = if let Some(saved) = saved {
            if self
                .idle
                .lock()
                .expect("idle threads")
                .remove(&saved.id)
                .is_some()
            {
                return Ok(Opened {
                    conversation: saved.clone(),
                    resumed: true,
                });
            }
            let mut resume = params.clone();
            resume["threadId"] = json!(saved.id);
            resume["excludeTurns"] = json!(true);
            match self.call("thread/resume", resume, None).await {
                Ok(opened) => (opened, true),
                Err(error) if error.is::<Rejected>() => (self.start(params, false).await?, false),
                Err(error) => return Err(error),
            }
        } else {
            (self.start(params, settings.ephemeral).await?, false)
        };

        let id = field(&opened["thread"], "id")?;
        let verified = async {
            ensure!(
                opened["cwd"] == json!(settings.cwd)
                    && opened["runtimeWorkspaceRoots"] == json!([settings.cwd])
                    && opened["approvalPolicy"] == "never"
                    && opened["sandbox"]["type"] == "readOnly"
                    && opened["sandbox"]["networkAccess"] == false,
                "Codex did not confirm the read-only desk working directory and policy"
            );
            ensure!(
                opened["model"] == model
                    && model_provider.is_none_or(|provider| opened["modelProvider"] == provider)
                    && effort.is_none_or(|effort| opened["reasoningEffort"] == effort)
                    && (!resumed || saved.is_some_and(|saved| saved.id == id)),
                "Codex did not confirm the desk conversation settings"
            );
            self.verify_mcp(id).await
        }
        .await;
        if let Err(error) = verified {
            self.disconnect(id.to_owned()).await;
            return Err(error);
        }

        Ok(Opened {
            conversation: Conversation {
                id: id.to_owned(),
                runtime: RUNTIME.to_owned(),
                model_provider: opened["modelProvider"].as_str().map(str::to_owned),
                model: Some(model.to_owned()),
                effort: opened["reasoningEffort"].as_str().map(str::to_owned),
            },
            resumed,
        })
    }

    async fn start(&self, mut params: Value, ephemeral: bool) -> Result<Value> {
        params["ephemeral"] = json!(ephemeral);
        params["allowProviderModelFallback"] = json!(false);
        self.call("thread/start", params, None).await
    }

    async fn verify_mcp(&self, id: &str) -> Result<()> {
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
                    row["name"]
                        .as_str()
                        .is_some_and(|name| self.disabled_mcp.contains_key(name))
                        && row["runtimeStatus"] == "disabled"
                        && row["pluginId"].is_null()
                        && row["environmentId"].is_null()
                        && row["tools"].as_object().is_some_and(Map::is_empty)
                        && row["toolsError"].is_null()
                }),
            "Codex did not confirm that the desk has no available MCP servers"
        );
        Ok(())
    }

    pub fn keep(&self, id: String) {
        self.idle
            .lock()
            .expect("idle threads")
            .insert(id, Instant::now());
    }

    pub async fn disconnect(&self, id: String) {
        let _ = self.commands.send(Command::Disconnect(id)).await;
    }

    pub async fn turn(
        &self,
        conversation: &Conversation,
        text: String,
        cancelled: impl Fn() -> Result<bool>,
    ) -> Result<Option<String>> {
        if cancelled()? {
            return Ok(None);
        }
        let thread = &conversation.id;
        let (tx, mut events) = mpsc::channel(256);
        let mut params = json!({
            "threadId":thread,
            "input":[{"type":"text","text":text,"text_elements":[]}]
        });
        if let Some(effort) = &conversation.effort {
            params["effort"] = json!(effort);
        }
        let started = self.call("turn/start", params, Some(tx)).await?;
        let turn = field(&started["turn"], "id")?;
        let result = timeout(TURN_TIMEOUT, follow(&mut events, turn, &cancelled)).await;
        match result {
            Ok(Ok(Some(output))) => return Ok(Some(output)),
            Ok(Ok(None)) => {}
            Ok(Err(error)) => return Err(error),
            Err(_) => {}
        }

        // Drain the terminal event so only this turn is interrupted and the
        // next message on this thread can safely reuse the conversation.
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
                return Err(error);
            }
        }
        timeout(RPC_TIMEOUT, follow(&mut events, turn, &|| Ok(false)))
            .await
            .context("Codex did not finish its interrupted desk turn")??;
        if result.is_err() {
            bail!("Codex desk turn timed out");
        }
        Ok(None)
    }

    async fn call(
        &self,
        method: &'static str,
        params: Value,
        stream: Option<mpsc::Sender<Value>>,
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

async fn follow(
    events: &mut mpsc::Receiver<Value>,
    turn: &str,
    cancelled: &impl Fn() -> Result<bool>,
) -> Result<Option<String>> {
    let mut tick = interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut final_text = None;
    let mut draft = String::new();
    let mut draft_id = None;
    loop {
        let frame = tokio::select! {
            frame = events.recv() => frame.context("Codex stopped delivering desk turn events")?,
            _ = tick.tick() => {
                if cancelled()? {
                    return Ok(None);
                }
                continue;
            }
        };
        let params = &frame["params"];
        match frame["method"].as_str() {
            Some("turn/completed") if params["turn"]["id"] == turn => {
                return match params["turn"]["status"].as_str() {
                    Some("completed") => Ok(Some(final_text.unwrap_or(draft))),
                    Some("interrupted") => Ok(Some(String::new())),
                    _ => bail!("Codex desk turn failed"),
                };
            }
            Some("item/agentMessage/delta") if params["turnId"] == turn => {
                if draft_id.as_ref() != params.get("itemId") {
                    draft.clear();
                    draft_id = params.get("itemId").cloned();
                }
                draft.push_str(field(params, "delta")?);
            }
            Some("item/completed")
                if params["turnId"] == turn && params["item"]["type"] == "agentMessage" =>
            {
                let item = &params["item"];
                if item["phase"] != "commentary" {
                    final_text = Some(field(item, "text")?.to_owned());
                }
                if draft_id.as_ref() == item.get("id") {
                    draft.clear();
                    draft_id = None;
                }
            }
            _ => {}
        }
    }
}

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name]
        .as_str()
        .with_context(|| format!("Codex omitted {name}"))
}

async fn drive(
    mut rpc: CodexTransport,
    mut commands: mpsc::Receiver<Command>,
    idle: IdleThreads,
) -> Result<()> {
    let result = dispatch(&mut rpc, &mut commands, &idle).await;
    // Closing the receiver unblocks callers promptly on app-server death.
    drop(commands);
    let _ = rpc.shutdown().await;
    result
}

async fn dispatch(
    rpc: &mut CodexTransport,
    commands: &mut mpsc::Receiver<Command>,
    idle: &IdleThreads,
) -> Result<()> {
    let mut pending: HashMap<u64, (&'static str, Reply)> = HashMap::new();
    let mut streams: HashMap<String, mpsc::Sender<Value>> = HashMap::new();
    let mut sequence = 0;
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
                Some(Command::Disconnect(id)) => {
                    streams.remove(&id);
                    unsubscribe(rpc, &mut sequence, id).await?;
                }
                Some(Command::Shutdown) | None => return Ok(()),
            },
            frame = rpc.read() => {
                let frame = frame.map_err(|_| anyhow::anyhow!("Codex app-server stream closed"))?;
                if let Some(method) = frame["method"].as_str() {
                    if let Some(id) = frame.get("id") {
                        send(rpc, json!({"id":id,"error":{
                            "code":-32601,"message":"The read-only desk does not grant native requests"
                        }})).await?;
                    } else if matches!(method, "turn/completed" | "item/agentMessage/delta" | "item/completed") {
                        if let Some(thread) = frame["params"]["threadId"].as_str().map(str::to_owned) {
                            if let Some(stream) = streams.get(&thread) {
                                if stream.try_send(frame).is_err() {
                                    streams.remove(&thread);
                                }
                            }
                        }
                    }
                } else if let Some((method, reply)) = frame["id"].as_u64().and_then(|id| pending.remove(&id)) {
                    let value = frame.get("result").cloned().ok_or(Rejected(method));
                    let _ = reply.send(value);
                }
            }
            _ = clean.tick() => {
                pending.retain(|_, (_, reply)| !reply.is_closed());
                streams.retain(|_, stream| !stream.is_closed());
                let mut expired = Vec::new();
                idle.lock().expect("idle threads").retain(|id, last_used| {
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
