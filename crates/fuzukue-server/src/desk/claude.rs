//! A Claude Code front turn over the same supervised CLI transport used by Toryo.

use super::{Request, history, memory};
use crate::{
    service::Server,
    store::{Conversation, Turn},
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{collections::HashSet, ffi::OsString, io::Write, time::Duration};
use tokio::time::{MissedTickBehavior, interval, sleep};
use toryo_core::{ClaudeLaunch, ClaudePermissionMode, ClaudeProcess};

pub(super) const RUNTIME: &str = "claude";

pub(super) async fn reply(
    server: &Server,
    turn: &Turn,
    mut request: Request<'_>,
    saved: Option<&Conversation>,
) -> Result<Option<String>> {
    let mut prompt = tempfile::NamedTempFile::new()?;
    prompt.write_all(request.developer.as_bytes())?;
    let executable =
        std::env::var_os("FUZUKUE_SERVER_CLAUDE").unwrap_or_else(|| OsString::from("claude"));
    let model = saved
        .and_then(|c| c.model.as_deref())
        .unwrap_or(request.model);
    let effort = saved.map_or(request.effort, |c| c.effort.as_deref());
    let mut launch = ClaudeLaunch {
        model: model.to_owned(),
        resume: saved.map(|c| c.id.clone()),
        permission_mode: Some(ClaudePermissionMode::DontAsk),
        restricted: true,
        unattended: true,
        effort: effort.map(str::to_owned),
        mcp: Some(server.memory_mcp.clone()),
        mcp_name: Some(memory::NAME),
        mcp_only: true,
        allowed_mcp_tools: memory::tool_names(),
        system_prompt_file: Some(prompt.path().to_owned()),
        ..Default::default()
    };
    loop {
        if server.store.cancel_requested(turn)? {
            return Ok(None);
        }
        if launch.resume.is_none() || request.include_history {
            request.input["history"] = serde_json::to_value(history(&server.store, turn)?)?;
        }
        let mut process = ClaudeProcess::start(&executable, &server.home, &launch)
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
            Ok(Outcome::Finished { session, output }) => {
                process.finish().await.map_err(|error| anyhow!(error))?;
                server.store.set_conversation(
                    &turn.thread_id,
                    &Conversation {
                        id: session,
                        runtime: RUNTIME.to_owned(),
                        model_provider: None,
                        model: Some(model.to_owned()),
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
    Finished { session: String, output: String },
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
                let connected = frame["mcp_servers"].as_array().is_some_and(|servers| {
                    servers
                        .iter()
                        .any(|s| s["name"] == memory::NAME && s["status"] == "connected")
                });
                anyhow::ensure!(connected, "Claude Code did not connect to fuzukue memory");
            }
            (Some("assistant"), _) => {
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
                let output = frame["result"]
                    .as_str()
                    .context("Claude Code omitted its desk reply")?;
                return Ok(Outcome::Finished {
                    session,
                    output: output.to_owned(),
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
