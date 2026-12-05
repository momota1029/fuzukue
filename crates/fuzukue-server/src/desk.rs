//! The desk owns conversational turns. Project workers use the separate Toryo route.

mod claude;
mod codex;
pub(crate) mod memory;

use crate::{service::Server, store::{Store, Turn}};
use anyhow::{Context, Result};
use codex::{CodexDesk, ThreadSettings};
use serde_json::Value;
use fuzukue_server_protocol::{Event, EventBody};

#[derive(Default)]
pub struct Desk {
    codex: CodexDesk,
}

pub struct Request<'a> {
    pub developer: &'a str,
    pub model: &'a str,
    pub effort: Option<&'a str>,
    pub persist: bool,
    pub include_history: bool,
    pub input: Value,
}

impl Desk {
    pub async fn reply(
        &self,
        server: &Server,
        turn: &Turn,
        mut request: Request<'_>,
    ) -> Result<Option<String>> {
        let home = &server.home;
        let store = &server.store;
        if !turn.attachments.is_empty() {
            request.input["attachments"] = serde_json::Value::Array(
                turn.attachments.iter().map(|file| serde_json::json!({
                    "name": file.name,
                    "media_type": file.media_type,
                    "path": crate::attachments::path(home, file),
                })).collect()
            );
        }
        let saved = if request.persist {
            store.conversation(&turn.thread_id)?
        } else {
            None
        };
        if request.persist && server.settings.desk.adapter == Some(toryo_core::AgentAdapter::Claude) {
            let saved = saved.as_ref().filter(|c| c.runtime == claude::RUNTIME);
            return claude::reply(server, turn, request, saved).await;
        }
        let saved = saved.filter(|c| c.runtime == codex::RUNTIME);
        let mcp_servers = request
            .persist
            .then(|| memory::codex_servers(server))
            .transpose()?;
        let mcp_servers = mcp_servers.as_ref();
        let connection = self.codex.connection(home).await?;
        let opened = connection
            .open(
                ThreadSettings {
                    cwd: home,
                    developer: request.developer,
                    model: request.model,
                    effort: request.effort,
                    ephemeral: !request.persist,
                    mcp_servers,
                },
                saved.as_ref(),
            )
            .await?;
        let conversation = opened.conversation;

        let result = async {
            if request.persist && saved.as_ref() != Some(&conversation) {
                store.set_conversation(&turn.thread_id, &conversation)?;
            }
            if !opened.resumed || request.include_history {
                request.input["history"] = serde_json::to_value(history(store, turn)?)?;
            }
            connection
                .turn(&conversation, request.input.to_string(), server, turn, mcp_servers)
                .await
        }
        .await;
        if request.persist && result.is_ok() {
            connection.keep(conversation.id);
        } else {
            connection.disconnect(conversation.id).await;
        }
        result
    }

    pub async fn shutdown(&self) {
        self.codex.shutdown().await;
    }
}

/// Keep the card in conversation history while the native tool waits for a decision.
async fn ask_approval(server: &Server, turn: &Turn, prompt_id: &str, text: String) -> Result<&'static str> {
    let mut changed = server.subscribe_changes();
    let mut work = turn.work.clone().unwrap_or_else(|| serde_json::json!({}));
    work["desk_approval"] = serde_json::json!(true);
    server.checkpoint(turn, Some(&work), Some(prompt_id), &[EventBody::Approval {
        prompt_id: prompt_id.to_owned(),
        text,
    }])?;
    loop {
        changed.borrow_and_update();
        if server.store.cancel_requested(turn)? {
            server.checkpoint(turn, Some(&work), None, &[EventBody::PromptClosed {
                prompt_id: prompt_id.to_owned(),
            }])?;
            return Ok("cancel");
        }
        if let Some(EventBody::ApprovalDecided { approved, .. }) =
            server.store.prompt_decision(turn, prompt_id)?
        {
            return Ok(if approved { "accept" } else { "decline" });
        }
        changed.changed().await.context("The desk stopped awaiting approval")?;
    }
}

fn history(store: &Store, turn: &Turn) -> Result<Vec<Event>> {
    let mut history: Vec<_> = store
        .get(&turn.thread_id)?
        .context("Missing active thread")?
        .events
        .into_iter()
        .rev()
        .filter(|event| {
            event.cursor as i64 != turn.cursor
                && matches!(
                    event.body,
                    EventBody::UserMessage { .. }
                        | EventBody::ReplyDelta { .. }
                        | EventBody::Question { .. }
                        | EventBody::Answered { .. }
                )
        })
        .take(24)
        .collect();
    history.reverse();
    Ok(history)
}
