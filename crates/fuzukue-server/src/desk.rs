//! The desk owns conversational turns. Project workers use the separate Toryo route.

mod codex;

use crate::store::{Store, Turn};
use anyhow::{ensure, Context, Result};
use codex::{CodexDesk, ThreadSettings};
use serde_json::Value;
use std::path::Path;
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
        home: &Path,
        store: &Store,
        turn: &Turn,
        mut request: Request<'_>,
    ) -> Result<Option<String>> {
        let saved = if request.persist {
            store.conversation(&turn.thread_id)?
        } else {
            None
        };
        ensure!(
            saved
                .as_ref()
                .is_none_or(|saved| saved.runtime == codex::RUNTIME),
            "The desk conversation runtime is unavailable"
        );
        let connection = self.codex.connection(home).await?;
        let opened = connection
            .open(
                ThreadSettings {
                    cwd: home,
                    developer: request.developer,
                    model: request.model,
                    effort: request.effort,
                    ephemeral: !request.persist,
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
                .turn(&conversation, request.input.to_string(), || {
                    store.cancel_requested(turn)
                })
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
