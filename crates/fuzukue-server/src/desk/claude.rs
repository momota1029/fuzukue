//! A Claude Code front turn over the same supervised CLI transport used by Toryo.

use super::{Request, history, memory};
use fuzukue_server_protocol::{ConversationBackend, ConversationModelOption, PermissionMode};
use crate::{
    service::Server,
    store::{Conversation, Turn},
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{collections::HashSet, ffi::OsString, io::Write, path::Path, process::Stdio, time::Duration};
use tokio::time::{MissedTickBehavior, interval, sleep};
use toryo_core::{ClaudeLaunch, ClaudePermissionMode, ClaudeProcess};

pub(super) const RUNTIME: &str = "claude";

fn executable() -> OsString {
    std::env::var_os("FUZUKUE_SERVER_CLAUDE").unwrap_or_else(|| OsString::from("claude"))
}

pub(super) async fn models(home: &Path) -> Result<Vec<ConversationModelOption>> {
    let executable = executable();
    let signed_in = tokio::process::Command::from(ClaudeProcess::command(&executable))
        .args(["auth", "status"])
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status().await?.success();
    if !signed_in {
        return Ok(Vec::new());
    }

    // This is the Agent SDK's initialize handshake. No user message or model turn is sent.
    let launch = ClaudeLaunch {
        model: "default".into(),
        permission_mode: Some(ClaudePermissionMode::DontAsk),
        no_session_persistence: true,
        mcp_only: true,
        ..Default::default()
    };
    let mut process = ClaudeProcess::start(&executable, home, &launch).map_err(anyhow::Error::msg)?;
    process.write_frame(&json!({
        "type":"control_request", "request_id":"model-catalog",
        "request":{"subtype":"initialize"},
    })).await.map_err(anyhow::Error::msg)?;
    while let Some(frame) = process.next().await.map_err(anyhow::Error::msg)? {
        let response = &frame["response"];
        if frame["type"] != "control_response" || response["request_id"] != "model-catalog" {
            if frame["type"] == "result" {
                break;
            }
            continue;
        }
        let rows = response["response"]["models"].as_array().context("Claude omitted the model catalog")?;
        let models = rows.iter().filter_map(|row| {
            let model = row["value"].as_str().filter(|value| crate::store::valid_model_id(value))?;
            Some(ConversationModelOption {
                backend: ConversationBackend::Claude,
                model: model.to_owned(),
                label: row["displayName"].as_str().unwrap_or(model).to_owned(),
                efforts: row["supportedEffortLevels"].as_array().into_iter().flatten()
                    .filter_map(|effort| effort.as_str().map(str::to_owned)).collect(),
            })
        }).collect();
        process.shutdown().await.map_err(anyhow::Error::msg)?;
        return Ok(models);
    }
    bail!("Claude Code did not return a model catalog")
}

pub(super) async fn consult(
    server: &Server, question: &str, instruction: &str,
    choice: &fuzukue_server_protocol::ConversationModelSelection,
) -> Result<String> {
    let executable = executable();
    let launch = ClaudeLaunch {
        model: choice.model.clone(),
        effort: choice.effort.clone(),
        permission_mode: Some(ClaudePermissionMode::DontAsk),
        restricted: true,
        unattended: true,
        no_session_persistence: true,
        mcp_only: true,
        ..Default::default()
    };
    let mut process = ClaudeProcess::start(&executable, &server.home, &launch).map_err(|error| anyhow!(error))?;
    process.send(&format!("{instruction}\n\n{question}")).await.map_err(|error| anyhow!(error))?;
    let output = tokio::time::timeout(Duration::from_secs(300), async {
        loop {
            let frame = process.next().await.map_err(|error| anyhow!(error))?
                .context("Claude consultation closed without a result")?;
            match (frame["type"].as_str(), frame["subtype"].as_str()) {
                (Some("result"), Some("success")) if frame["is_error"] != true => {
                    return Ok::<String, anyhow::Error>(frame["result"].as_str().context("Claude consultation omitted its result")?.to_owned());
                }
                (Some("result"), _) => bail!("Claude consultation failed"),
                (Some("control_request"), _) => bail!("Claude consultation requested an unavailable tool"),
                _ => {}
            }
        }
    }).await.context("Claude consultation timed out")??;
    process.finish().await.map_err(|error| anyhow!(error))?;
    Ok(output)
}

pub(super) async fn reply(
    server: &Server,
    turn: &Turn,
    mut request: Request<'_>,
    saved: Option<&Conversation>,
    model: &str,
    effort: Option<&str>,
    cwd: &Path,
) -> Result<Option<String>> {
    let mut prompt = tempfile::NamedTempFile::new()?;
    prompt.write_all(request.developer.as_bytes())?;
    let executable = executable();
    let servers = memory::claude_servers(server, turn)?;
    let mode = match turn.permission_mode {
        PermissionMode::Confirm => ClaudePermissionMode::Manual,
        PermissionMode::AcceptEdits | PermissionMode::AllowAll => ClaudePermissionMode::AcceptEdits,
        PermissionMode::Plan => ClaudePermissionMode::Plan,
        PermissionMode::Auto => ClaudePermissionMode::Auto,
    };
    let mut launch = ClaudeLaunch {
        model: model.to_owned(),
        resume: saved.map(|c| c.id.clone()),
        permission_mode: Some(mode),
        restricted: turn.permission_mode != PermissionMode::AllowAll,
        prompt_on_stdio: true,
        effort: effort.map(str::to_owned),
        mcp: Some(memory::connection(server, turn)),
        mcp_name: Some(memory::NAME),
        extra_mcp_servers: servers.configured,
        extra_mcp_env: servers.env,
        allowed_mcp_tools: servers.allowed,
        system_prompt_file: Some(prompt.path().to_owned()),
        ..Default::default()
    };
    loop {
        if server.store.cancel_requested(turn)? {
            return Ok(None);
        }
        if launch.resume.is_none() {
            request.input["history"] = serde_json::to_value(history(&server.store, turn)?)?;
        }
        let mut process = ClaudeProcess::start(&executable, cwd, &launch)
            .map_err(|error| anyhow!(error))?;
        let result = async {
            let text = request.input.to_string();
            let mut images = Vec::new();
            for file in &turn.attachments {
                let path = crate::attachments::path(&server.home, file);
                if let Some(image) = ClaudeProcess::image_content(&path, &file.media_type, file.size)
                    .await.map_err(|error| anyhow!(error))?
                {
                    images.push(image);
                }
            }
            if images.is_empty() {
                process.send(&text).await.map_err(|error| anyhow!(error))?;
            } else {
                let mut content = vec![json!({"type":"text","text":text})];
                content.extend(images);
                process.send_content(&Value::Array(content)).await.map_err(|error| anyhow!(error))?;
            }
            follow(server, turn, &mut process).await
        }
        .await;
        match result {
            Ok(Outcome::Finished { session, model: actual_model, output }) => {
                process.finish().await.map_err(|error| anyhow!(error))?;
                server.store.set_conversation(
                    &turn.thread_id,
                    &Conversation {
                        id: session,
                        runtime: RUNTIME.to_owned(),
                        model_provider: None,
                        model: actual_model,
                        effort: effort.map(str::to_owned),
                    },
                )?;
                return Ok(Some(output));
            }
            Ok(Outcome::ResumeMissing) if launch.resume.is_some() => {
                process.shutdown().await.map_err(|error| anyhow!(error))?;
                launch.resume = None;
            }
            result => {
                process.shutdown().await.map_err(|error| anyhow!(error))?;
                return match result? {
                    Outcome::Cancelled => Ok(None),
                    _ => bail!("Claude Code did not finish the desk turn"),
                };
            }
        }
    }
}

enum Outcome {
    Finished { session: String, model: Option<String>, output: String },
    Cancelled,
    ResumeMissing,
}

async fn follow(server: &Server, turn: &Turn, process: &mut ClaudeProcess) -> Result<Outcome> {
    let deadline = sleep(Duration::from_secs(300));
    tokio::pin!(deadline);
    let mut tick = interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut seen_tools = HashSet::new();
    let mut session = None;
    let mut model = None;
    let mut replace_preview = true;
    let mut preview = String::new();
    loop {
        let frame = tokio::select! {
            frame = process.next() => frame.map_err(|error| anyhow!(error))?
                .context("Claude Code closed its desk stream before replying")?,
            _ = &mut deadline => bail!("Claude Code desk turn timed out"),
            _ = tick.tick() => {
                if server.store.cancel_requested(turn)? {
                    return Ok(Outcome::Cancelled);
                }
                continue;
            }
        };
        match (frame["type"].as_str(), frame["subtype"].as_str()) {
            (Some("system"), Some("init")) => {
                session = frame["session_id"].as_str().map(str::to_owned);
                model = frame["model"].as_str().map(str::to_owned);
                let connected = frame["mcp_servers"].as_array().is_some_and(|servers| {
                    servers
                        .iter()
                        .any(|s| s["name"] == memory::NAME && s["status"] == "connected")
                });
                anyhow::ensure!(connected, "Claude Code did not connect to the fuzukue MCP endpoint");
            }
            (Some("control_request"), _) => {
                handle_request(server, turn, process, &frame).await?;
            }
            (Some("stream_event"), _) if frame["parent_tool_use_id"].is_null() => {
                let event = &frame["event"];
                match event["type"].as_str() {
                    Some("message_start") => replace_preview = true,
                    Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                        if let Some(text) = event["delta"]["text"].as_str().filter(|text| !text.is_empty()) {
                            if replace_preview { preview.clear(); }
                            preview.push_str(text);
                            super::preview(server, turn, text, replace_preview)?;
                            replace_preview = false;
                        }
                    }
                    _ => {}
                }
            }
            (Some("assistant"), _) => {
                if frame["parent_tool_use_id"].is_null() {
                    if let Some(actual) = frame["message"]["model"].as_str().filter(|id| !id.starts_with('<')) {
                        model = Some(actual.to_owned());
                    }
                }
                for block in frame["message"]["content"].as_array().into_iter().flatten() {
                    let Some(name) = block["name"]
                        .as_str()
                        .and_then(|name| name.strip_prefix("mcp__fuzukue_memory__"))
                    else {
                        continue;
                    };
                    if block["type"] == "tool_use"
                        && block["id"]
                            .as_str()
                            .is_some_and(|id| seen_tools.insert(id.to_owned()))
                    {
                        memory::tool_line(server, turn, name)?;
                    }
                }
            }
            (Some("result"), Some("success")) if frame["is_error"] != true => {
                let session = session.context("Claude Code omitted its desk session ID")?;
                let output = frame["result"].as_str().unwrap_or_default();
                return Ok(Outcome::Finished {
                    session,
                    model,
                    output: if output.trim().is_empty() { preview } else { output.to_owned() },
                });
            }
            (Some("result"), _)
                if frame["startup_failure_reason"] == "resume_target_not_found"
                    && session.is_none() =>
            {
                return Ok(Outcome::ResumeMissing);
            }
            (Some("result"), _) => bail!("Claude Code desk turn failed"),
            _ => {}
        }
    }
}

async fn handle_request(server: &Server, turn: &Turn, process: &mut ClaudeProcess, frame: &Value) -> Result<()> {
    let id = frame["request_id"].as_str().context("Claude Code omitted the request ID")?;
    let request = &frame["request"];
    let tool = request["tool_name"].as_str().unwrap_or("Claude Code tool");
    let mut input = request["input"].clone();
    let response = if request["subtype"] != "can_use_tool" {
        json!({"behavior":"deny","message":"Unsupported Claude Code permission request"})
    } else if tool == "AskUserQuestion" {
        match super::ask_fields(server, turn, id, &input["questions"]).await? {
            Some(answers) => {
                input["answers"] = json!(answers);
                json!({"behavior":"allow","updatedInput":input})
            }
            None => json!({"behavior":"deny","message":"The turn was cancelled"}),
        }
    } else {
        let command = input["command"].as_str().or_else(|| input["file_path"].as_str());
        let text = command.map_or_else(|| tool.to_owned(), |command| format!("{tool} · {command}"));
        let prompt = format!("claude-{}-{id}", turn.cursor);
        match super::ask_approval(server, turn, &prompt, text).await? {
            "accept" => json!({"behavior":"allow","updatedInput":input}),
            _ => json!({"behavior":"deny","message":"Permission declined"}),
        }
    };
    process.write_frame(&json!({
        "type":"control_response",
        "response":{"subtype":"success", "request_id":id,"response":response},
    })).await.map_err(|error| anyhow!(error))
}
