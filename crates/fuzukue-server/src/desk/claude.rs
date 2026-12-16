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

pub(super) async fn models(home: &Path) -> Result<super::ModelList> {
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
            Some(super::Candidate::from_cli(ConversationModelOption {
                backend: ConversationBackend::Claude,
                supports_fast: false,
                model: model.to_owned(),
                label: row["displayName"].as_str().unwrap_or(model).to_owned(),
                efforts: row["supportedEffortLevels"].as_array().into_iter().flatten()
                    .filter_map(|effort| effort.as_str().map(str::to_owned)).collect(),
            }, row))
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
    anyhow::ensure!(!choice.fast, "Claude does not support Fast");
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
            (Some("rate_limit_event"), _) => {
                use fuzukue_server_protocol::rate_limits::{self, RateLimits};
                server.desk.rate_limits.record(None, RateLimits::claude_event(&frame, rate_limits::now()));
            }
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

pub(super) async fn compact(
    server: &Server, session: &Conversation,
    choice: &fuzukue_server_protocol::ConversationModelSelection, developer: &str,
) -> Result<crate::store::compaction::Outcome> {
    let mut prompt = tempfile::NamedTempFile::new()?;
    prompt.write_all(developer.as_bytes())?;
    let launch = ClaudeLaunch {
        model: choice.model.clone(),
        effort: choice.effort.clone(),
        resume: Some(session.id.clone()),
        system_prompt_file: Some(prompt.path().to_owned()),
        permission_mode: Some(ClaudePermissionMode::DontAsk),
        restricted: true,
        unattended: true,
        mcp_only: true,
        ..Default::default()
    };
    let mut process = ClaudeProcess::start(&executable(), &server.home, &launch)
        .map_err(anyhow::Error::msg)?;
    let result = tokio::time::timeout(Duration::from_secs(300),
        compact_session(&mut process, session, server)).await;
    match result {
        Ok(Ok(outcome)) => {
            process.finish().await.map_err(anyhow::Error::msg)?;
            Ok(outcome)
        }
        other => {
            process.shutdown().await.map_err(anyhow::Error::msg)?;
            other.context("Claude compaction timed out")?
        }
    }
}

async fn compact_session(
    process: &mut ClaudeProcess, session: &Conversation, server: &Server,
) -> Result<crate::store::compaction::Outcome> {
    use crate::store::compaction::Outcome;
    // An unrecognized slash command can be sent to the model as a prompt.
    // Probe this particular resumed CLI before sending any user input.
    process.write_frame(&json!({
        "type":"control_request", "request_id":"desk-compact",
        "request":{"subtype":"initialize"},
    })).await.map_err(anyhow::Error::msg)?;
    let mut sent = false;
    let mut confirmed = false;
    let mut boundary = None;
    while let Some(frame) = process.next().await.map_err(anyhow::Error::msg)? {
        match (frame["type"].as_str(), frame["subtype"].as_str()) {
            (Some("control_response"), _) if !sent && frame["response"]["request_id"] == "desk-compact" => {
                let response = &frame["response"];
                anyhow::ensure!(response["subtype"] == "success", "Claude could not initialize compaction");
                if !response["response"]["commands"].as_array().is_some_and(|commands|
                    commands.iter().any(|command| command["name"] == "compact" || command == "compact"))
                {
                    return Ok(Outcome::Unsupported);
                }
                process.send("/compact").await.map_err(anyhow::Error::msg)?;
                sent = true;
            }
            (Some("system"), Some("init" | "compact_boundary")) | (Some("result"), _) => {
                if let Some(id) = frame["session_id"].as_str() {
                    anyhow::ensure!(id == session.id, "Claude resumed a different session");
                    confirmed = true;
                }
                if frame["type"] == "result" {
                    anyhow::ensure!(sent && confirmed && frame["subtype"] == "success" && frame["is_error"] != true,
                        "Claude compaction failed");
                    let metadata: Value = boundary.context("Claude did not confirm compaction")?;
                    // Result usage aggregates requests. Only a post-boundary
                    // count with a known window describes the new context.
                    let window = metadata["context_window"].as_u64().or_else(|| {
                        let model = session.model.as_deref()?;
                        ["model_usage_since_last_result", "modelUsage"].into_iter()
                            .find_map(|key| frame[key][model]["contextWindow"].as_u64())
                    });
                    let percent = metadata["post_tokens"].as_u64().zip(window)
                        .and_then(|(tokens, window)| super::context_percent(tokens, window));
                    return Ok(Outcome::Completed(percent));
                }
                if sent && frame["subtype"] == "compact_boundary"
                    && frame["compact_metadata"]["trigger"].as_str().is_none_or(|t| t == "manual")
                {
                    boundary = Some(frame["compact_metadata"].clone());
                }
            }
            (Some("rate_limit_event"), _) => {
                use fuzukue_server_protocol::rate_limits::{self, RateLimits};
                server.desk.rate_limits.record(None, RateLimits::claude_event(&frame, rate_limits::now()));
            }
            (Some("control_request"), _) => bail!("Claude requested a tool during compaction"),
            _ => {}
        }
    }
    bail!("Claude closed the compaction stream")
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
        restricted: server.mail_enabled() || turn.permission_mode != PermissionMode::AllowAll,
        user_settings_only: server.mail_enabled(),
        prompt_on_stdio: true,
        effort: effort.map(str::to_owned),
        mcp: Some(memory::connection(server, &turn.thread_id)),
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
            server.checkpoint(turn, turn.work.as_ref(), None, &[])?;
            if images.is_empty() {
                process.send(&text).await.map_err(|error| anyhow!(error))?;
            } else {
                let mut content = vec![json!({"type":"text","text":text})];
                content.extend(images);
                process.send_content(&Value::Array(content)).await.map_err(|error| anyhow!(error))?;
            }
            follow(server, turn, &mut process, model, launch.resume.as_deref()).await
        }
        .await;
        match result {
            Ok(Outcome::Finished { session, model: actual_model, output, context_used_percent }) => {
                process.finish().await.map_err(|error| anyhow!(error))?;
                server.store.set_conversation(
                    &turn.thread_id,
                    &Conversation {
                        id: session,
                        runtime: RUNTIME.to_owned(),
                        model_provider: None,
                        model: actual_model,
                        effort: effort.map(str::to_owned),
                        fast: false,
                    },
                )?;
                server.store.set_desk_context_usage(&turn.thread_id, context_used_percent)?;
                server.announce_changes();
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
    Finished { session: String, model: Option<String>, output: String, context_used_percent: Option<u8> },
    Cancelled,
    ResumeMissing,
}

fn used_tokens(usage: &Value) -> Option<u64> {
    ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens"]
        .into_iter()
        .filter_map(|key| usage[key].as_u64())
        .reduce(u64::saturating_add)
}

fn context_window(model: &str, requested_model: &str, reported: Option<u64>) -> u64 {
    reported.filter(|window| *window > 0).unwrap_or_else(|| {
        if [model, requested_model].iter().any(|name| name.ends_with("[1m]")) {
            return 1_000_000;
        }
        let million_token_models = ["claude-sonnet-5-5"];
        if million_token_models.iter().any(|prefix| model.starts_with(prefix)) {
            1_000_000
        } else {
            200_000
        }
    })
}

async fn follow(server: &Server, turn: &Turn, process: &mut ClaudeProcess, requested_model: &str, resume: Option<&str>) -> Result<Outcome> {
    let deadline = sleep(Duration::from_secs(300));
    tokio::pin!(deadline);
    let mut tick = interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut tracking = super::activity::Tracking::new(server, turn);
    let mut seen_tools = HashSet::new();
    let mut latest_tokens = None;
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
                anyhow::ensure!(resume.is_none() || session.as_deref() == resume, "Claude resumed a different session");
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
            (Some("user"), _) => tracking.claude(&frame),
            (Some("assistant"), _) => {
                tracking.claude(&frame);
                if frame["parent_tool_use_id"].is_null() {
                    let message = &frame["message"];
                    let actual = message["model"].as_str();
                    if !actual.is_some_and(|id| id.starts_with('<')) {
                        if let Some(actual) = actual {
                            model = Some(actual.to_owned());
                        }
                        latest_tokens = used_tokens(&message["usage"]).or(latest_tokens);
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
                anyhow::ensure!(frame["session_id"].as_str().is_none_or(|id| id == session),
                    "Claude replied for a different session");
                let output = frame["result"].as_str().unwrap_or_default();
                let model_name = model.as_deref().unwrap_or(requested_model);
                let reported_window = ["model_usage_since_last_result", "modelUsage"].into_iter()
                    .find_map(|key| frame[key][model_name]["contextWindow"].as_u64().filter(|window| *window > 0));
                // The result aggregates all requests in a turn, including tool loops.
                let tokens = latest_tokens.or_else(|| {
                    (frame["num_turns"].as_u64().unwrap_or(1) <= 1)
                        .then(|| used_tokens(&frame["usage"]))
                        .flatten()
                });
                let context_used_percent = tokens.and_then(|tokens| {
                    super::context_percent(tokens, context_window(model_name, requested_model, reported_window))
                });
                return Ok(Outcome::Finished {
                    context_used_percent,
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

#[cfg(test)]
#[test]
fn context_usage_counts_cached_input_and_uses_reported_window() {
    let usage = json!({
        "input_tokens": 10_000,
        "cache_read_input_tokens": 20_000,
        "cache_creation_input_tokens": 8_000,
        "output_tokens": 2_000,
    });
    let tokens = used_tokens(&usage).unwrap();
    assert_eq!(tokens, 40_000);
    assert_eq!(used_tokens(&Value::Null), None);
    assert_eq!(super::context_percent(tokens, context_window("claude", "claude", None)), Some(20));
    assert_eq!(context_window("claude", "sonnet[1m]", None), 1_000_000);
    assert_eq!(context_window("claude", "sonnet[1m]", Some(250_000)), 250_000);
}
