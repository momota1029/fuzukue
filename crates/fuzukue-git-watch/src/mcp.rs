//! Stdio MCP for the desk. The polling daemon and this process share the watch database.

use crate::{push, store::Store, watch::Config};
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, BufWriter, Stdout},
    net::TcpStream,
    sync::Mutex,
    task::JoinSet,
};

struct Client {
    output: Mutex<BufWriter<Stdout>>,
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
}

// Claude's stdio tool uses the same scoped desk endpoint as its other MCP calls.
async fn desk_push(args: Value) -> Result<String> {
    let url = std::env::var("FUZUKUE_GIT_WATCH_APPROVAL_URL")
        .context("Use the front desk push tool when Git Watch has no scoped server connection")?;
    let (port, path) = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|url| url.split_once('/'))
        .context("Invalid local desk approval endpoint")?;
    let port: u16 = port.parse()?;
    let auth = std::env::var("FUZUKUE_GIT_WATCH_APPROVAL_AUTH")
        .context("The desk approval connection needs its authorization header")?;
    anyhow::ensure!(
        !auth.contains(['\r', '\n']) && !path.contains(['\r', '\n']),
        "Invalid desk approval connection"
    );
    let body = serde_json::to_vec(&json!({
        "jsonrpc":"2.0","id":1,"method":"fuzukue/push","params":args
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
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .context("Incomplete desk approval response")?;
    anyhow::ensure!(
        headers.starts_with("HTTP/1.1 200 "),
        "The desk could not request approval"
    );
    let response: Value = serde_json::from_str(body)?;
    let result = response.get("result").context("Missing push outcome")?;
    if let Some(error) = result["error"].as_str() {
        anyhow::bail!("{error}");
    }
    anyhow::ensure!(result["status"].is_string(), "Missing push status");
    Ok(result.to_string())
}

pub(crate) async fn serve(root: PathBuf) -> Result<()> {
    Store::open(&root)?;
    let client = Arc::new(Client {
        output: Mutex::new(BufWriter::new(tokio::io::stdout())),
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
                    let result = match call_tool(&root, &frame["params"]).await {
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
            None => continue,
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
            "description": "Request front desk approval for Toryo to push one full commit SHA to a named remote and branch.",
            "annotations": {"destructiveHint": true, "openWorldHint": true},
            "inputSchema": object(json!({
                "workspace": text,
                "working_directory": {"type": "string", "description": "Absolute Git worktree root on the selected environment. Required unless it has a configured project workspace."},
                "remote": text, "branch": text, "commit": text
            }), &["workspace", "remote", "branch", "commit"])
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

async fn call_tool(root: &Path, params: &Value) -> Result<String> {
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
            anyhow::ensure!(
                args["workspace"].is_string(),
                "Specify a Toryo workspace for this push"
            );
            desk_push(args).await
        }
        _ => anyhow::bail!("Unknown tool"),
    }
}
