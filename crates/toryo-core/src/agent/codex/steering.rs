use super::{transport, AgentInputId, AgentRun, Failure};
use crate::agent::InputDelivery;
use serde_json::{json, Value};
use tokio::sync::Notify;

/// Only one input can be in flight. Its durable status stays Accepted until
/// both Codex frames arrive, so a second input cannot pass it in the queue.
struct Attempt {
    input: AgentInputId,
    rpc_id: u64,
    client_id: String,
    acknowledged: bool,
    observed: bool,
}

pub(super) struct Steering<'a> {
    pub(super) ready: &'a Notify,
    thread: &'a str,
    turn: &'a str,
    disabled: bool,
    pending: Option<Attempt>,
}

impl<'a> Steering<'a> {
    pub(super) fn new(run: &'a AgentRun<'_>, thread: &'a str, turn: &'a str) -> Self {
        let ready = &run.entry.agent.as_ref().expect("agent job").steer_ready;
        // Include persisted inputs queued before startup or a restart.
        ready.notify_one();
        Self {
            ready,
            thread,
            turn,
            disabled: false,
            pending: None,
        }
    }

    pub(super) fn can_send(&self) -> bool {
        !self.disabled && !self.pending()
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) async fn send(
        &mut self,
        rpc: &mut transport::Server,
        run: &AgentRun<'_>,
        command: AgentInputId,
    ) -> Result<(), Failure> {
        let Some((input, text)) = run
            .pending_steer(command)
            .map_err(|e| Failure::Turn(e.to_string()))?
        else {
            return Ok(());
        };
        let client_id = format!("{}-input-{}", run.entry.job.id.0, input.0);
        let rpc_id = rpc.allocate();
        // Use the existing reader loop for the reply. A blocking RPC here
        // would eat concurrent questions, cancellation and completion frames.
        rpc.send(json!({
            "id": rpc_id, "method": "turn/steer", "params": {
                "threadId": self.thread, "expectedTurnId": self.turn,
                "clientUserMessageId": client_id,
                "input": [{"type":"text", "text":text, "text_elements":[]}],
            }
        }))
        .await
        .map_err(Failure::Turn)?;
        self.pending = Some(Attempt {
            input,
            rpc_id,
            client_id,
            acknowledged: false,
            observed: false,
        });
        Ok(())
    }

    pub(super) fn observe(&mut self, run: &AgentRun<'_>, frame: &Value) -> Result<(), Failure> {
        let Some(attempt) = &mut self.pending else {
            return Ok(());
        };
        let params = &frame["params"];
        if frame.get("method").is_none() && frame["id"] == attempt.rpc_id {
            if frame["result"]["turnId"] == self.turn {
                attempt.acknowledged = true;
            } else if matches!(
                frame["error"]["code"].as_i64(),
                Some(-32600 | -32601 | -32602)
            ) && !attempt.observed
                && !attempt.acknowledged
            {
                // Explicit rejection, including an older CLI. Leave the head
                // queued for the next command and don't try again this turn.
                self.disabled = true;
                self.pending = None;
                return Ok(());
            }
        } else if frame["method"] == "item/completed"
            && frame.get("id").is_none()
            && params["threadId"] == self.thread
            && params["turnId"] == self.turn
            && params["item"]["type"] == "userMessage"
            && params["item"]["clientId"] == attempt.client_id
        {
            attempt.observed = true;
        }
        if attempt.acknowledged && attempt.observed {
            run.delivered(attempt.input)
                .map_err(|e| Failure::Turn(e.to_string()))?;
            self.pending = None;
            // Multiple notifications can coalesce into one.
            self.ready.notify_one();
        }
        Ok(())
    }

    pub(super) fn unconfirmed(&self, run: &AgentRun<'_>) -> Failure {
        let reason = "Codex did not confirm turn/steer delivery. Input was not retried.";
        if let Some(attempt) = &self.pending {
            let result = run.update(|saved| {
                saved.delivery(
                    attempt.input,
                    InputDelivery::Undelivered {
                        reason: reason.into(),
                    },
                )
            });
            if let Err(error) = result {
                return Failure::Turn(error.to_string());
            }
        }
        Failure::Turn(reason.into())
    }
}
