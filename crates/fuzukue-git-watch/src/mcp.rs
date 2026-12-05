//! Stdio MCP for the desk. The polling daemon and this process share the watch database.

use crate::{push, store::Store, watch::Config};
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex as StdMutex,
    },
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, BufWriter, Stdout},
    net::TcpStream,
    sync::{oneshot, Mutex},
    task::JoinSet,
};

#[derive(Default)]
struct Approvals {
    sequence: AtomicU64,
    pending: StdMutex<HashMap<u64, oneshot::Sender<Value>>>,
}

struct Client {
    output: Mutex<BufWriter<Stdout>>,
    approvals: Approvals,
}

impl Client {
    async fn send(&self, frame: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&frame)?;
        bytes.push(b'\n');
        let mut output = self.output.lock().await;
        output.write_all(&bytes).await?;
        output.flush().await?;
        Ok(())
    }

    async fn confirm(&self, message: String) -> Result<bool> {
        let id = self.approvals.sequence.fetch_add(1, Ordering::Relaxed);
        if let Ok(url) = std::env::var("FUZUKUE_GIT_WATCH_APPROVAL_URL") {
            return desk_confirm(&url, id, &message).await;
        }
        let (send, receive) = oneshot::channel();
        self.approvals.pending.lock().unwrap().insert(id, send);
        let result = self
            .send(json!({
                "jsonrpc": "2.0", "id": id, "method": "elicitation/create",
                "params": {
                    "mode": "form", "message": message,
                    "requestedSchema": {"type": "object", "properties": {}}
                }
            }))
            .await;
        if let Err(error) = result {
            self.approvals.pending.lock().unwrap().remove(&id);
            return Err(error);
        }
        let response = receive
            .await
            .context("The client disconnected while awaiting approval")?;
        anyhow::ensure!(
            response.get("error").is_none(),
            "The client could not request approval"
        );
        Ok(response["result"]["action"] == "accept")
    }

    fn decision(&self, id: &Value, frame: Value) {
        if let Some(waiting) = id
            .as_u64()
            .and_then(|id| self.approvals.pending.lock().unwrap().remove(&id))
        {
            let _ = waiting.send(frame);
        }
    }
}

// Claude's stdio tool uses the same scoped desk endpoint as its other MCP calls.
async fn desk_confirm(url: &str, id: u64, message: &str) -> Result<bool> {
    let (port, path) = url.strip_prefix("http://127.0.0.1:")
        .and_then(|url| url.split_once('/'))
        .context("Invalid local desk approval endpoint")?;
    let port: u16 = port.parse()?;
    let auth = std::env::var("FUZUKUE_GIT_WATCH_APPROVAL_AUTH")
        .context("The desk approval connection needs its authorization header")?;
    anyhow::ensure!(!auth.contains(['\r', '\n']) && !path.contains(['\r', '\n']),
        "Invalid desk approval connection");
    let body = serde_json::to_vec(&json!({
        "jsonrpc":"2.0","id":id,"method":"fuzukue/approval","params":{"message":message}
    }))?;
    let mut stream = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let headers = format!(
        "POST /{path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {auth}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(headers.as_bytes()).await?;
    stream.write_all(&body).await?;
    let mut bytes = Vec::new();
    stream.take(64 * 1024).read_to_end(&mut bytes).await?;
    let response = std::str::from_utf8(&bytes)?;
    let (headers, body) = response.split_once("\r\n\r\n").context("Incomplete desk approval response")?;
    anyhow::ensure!(headers.starts_with("HTTP/1.1 200 "), "The desk could not request approval");
    let response: Value = serde_json::from_str(body)?;
    Ok(response["result"]["action"] == "accept")
}

pub(crate) async fn serve(root: PathBuf) -> Result<()> {
    Store::open(&root)?;
    let client = Arc::new(Client {
        output: Mutex::new(BufWriter::new(tokio::io::stdout())),
        approvals: Approvals::default(),
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut tasks = JoinSet::new();
    loop {
        let line = tokio::select! {
            line = lines.next_line() => line?,
            done = tasks.join_next(), if !tasks.is_empty() => {
                done.context("Missing MCP request task")???;
                continue;
            }
        };
        let Some(line) = line else {
            return Ok(());
        };
        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
            client
                .send(error(&Value::Null, -32700, "Invalid JSON"))
                .await?;
            continue;
        };
        let Some(id) = frame.get("id").cloned() else {
            continue;
        };
        let params = &frame["params"];
        let response = match frame["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": match params["protocolVersion"].as_str() {
                    Some("2025-06-18") => "2025-06-18",
                    Some("2025-11-25") => "2025-11-25",
                    _ => "2025-06-18",
                },
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fuzukue-git-watch", "version": env!("CARGO_PKG_VERSION")}
            }),
            Some("ping") => json!({}),
            Some("tools/list") => tools(),
            Some("tools/call") => {
                let client = Arc::clone(&client);
                let root = root.clone();
                tasks.spawn(async move {
                    let result = match call_tool(&root, &client, &frame["params"]).await {
                        Ok(data) => tool_text(&data, false),
                        Err(error) => tool_text(&format!("{error:#}"), true),
                    };
                    client.send(reply(id, result)).await
                });
                continue;
            }
            Some(_) => {
                client.send(error(&id, -32601, "Method not found")).await?;
                continue;
            }
            None => {
                client.decision(&id, frame);
                continue;
            }
        };
        client.send(reply(id, response)).await?;
    }
}

fn reply(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tool_text(text: &str, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn tools() -> Value {
    let text = json!({"type": "string"});
    let integer = json!({"type": "integer", "minimum": 0});
    let boolean = json!({"type": "boolean"});
    json!({"tools": [
        {
            "name": "watch_status",
            "description": "Show Git watches, their last file numbers, heartbeat, check time, errors and undelivered events.",
            "annotations": {"readOnlyHint": true},
            "inputSchema": object(json!({}), &[])
        },
        {
            "name": "watch_configure",
            "description": "Configure a Git watch on a local clone and send new report or heartbeat events to an existing thread. last_seen seeds a new watch only.",
            "inputSchema": object(json!({
                "name": text, "thread": text, "repo": text, "remote": text, "branch": text,
                "interval_seconds": {"type": "integer", "minimum": 15}, "paused": boolean,
                "files": {"type": "array", "items": object(json!({"glob": text, "regex": text, "last_seen": integer}), &[])},
                "heartbeat": object(json!({"file": text, "stale_minutes": {"type": "integer", "minimum": 1}}), &["file"])
            }), &["name", "thread", "repo", "branch"])
        },
        {
            "name": "watch_pause",
            "description": "Pause or resume polling and delivery for a Git watch.",
            "inputSchema": object(json!({"name": text, "paused": boolean}), &["name", "paused"])
        },
        {
            "name": "watch_delete",
            "description": "Delete a Git watch, its saved cursors and its undelivered events.",
            "inputSchema": object(json!({"name": text}), &["name"])
        },
        {
            "name": "push",
            "description": "Push one full commit SHA to the configured integration branch after showing the exact range and asking the user to approve. Reports the outcome.",
            "annotations": {"destructiveHint": true, "openWorldHint": true},
            "inputSchema": object(json!({"commit": text}), &["commit"])
        }
    ]})
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WatchName {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pause {
    name: String,
    paused: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Push {
    commit: String,
}

async fn call_tool(root: &Path, client: &Client, params: &Value) -> Result<String> {
    let args = params["arguments"].clone();
    match params["name"].as_str() {
        Some("watch_status") => Ok(serde_json::to_string(&json!({
            "watches": Store::open(root)?.status()?,
            "integration_branch": push::integration(root)?.map(|integration| integration.branch),
        }))?),
        Some("watch_configure") => {
            let config: Config = serde_json::from_value(args)?;
            Store::open(root)?.configure(&config)?;
            Ok(format!("Saved watch {}.", config.name))
        }
        Some("watch_pause") => {
            let args: Pause = serde_json::from_value(args)?;
            Store::open(root)?.pause(&args.name, args.paused)?;
            Ok(format!(
                "Watch {} {}.",
                args.name,
                if args.paused { "paused" } else { "resumed" }
            ))
        }
        Some("watch_delete") => {
            let args: WatchName = serde_json::from_value(args)?;
            Store::open(root)?.delete(&args.name)?;
            Ok(format!("Deleted watch {}.", args.name))
        }
        Some("push") => {
            let args: Push = serde_json::from_value(args)?;
            let integration =
                push::integration(root)?.context("No integration branch is configured")?;
            let plan = integration.plan(&args.commit).await?;
            if !client.confirm(plan.message()).await? {
                return Ok("The integration push was declined.".into());
            }
            plan.push().await
        }
        _ => anyhow::bail!("Unknown tool"),
    }
}
