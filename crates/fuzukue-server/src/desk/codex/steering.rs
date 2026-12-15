use super::*;
use std::future::pending;
use tokio::{sync::broadcast, time::timeout_at};

pub(super) struct Steering<'a> {
    server: &'a Server,
    local: &'a Turn,
    connection: &'a Connection,
    thread: &'a str,
    turn: &'a str,
    posts: broadcast::Receiver<String>,
    check_queue: bool,
    enabled: bool,
    attempt: Option<Attempt>,
}

struct Attempt {
    request: String,
    deadline: TokioInstant,
    reply: Option<oneshot::Receiver<Result<Value, Rejected>>>,
    acknowledged: bool,
    observed: bool,
}

pub(super) enum Ready {
    Queue,
    Reply(Option<Result<Value, Rejected>>),
}

impl<'a> Steering<'a> {
    pub(super) fn new(
        server: &'a Server,
        local: &'a Turn,
        connection: &'a Connection,
        thread: &'a str,
        turn: &'a str,
        posts: broadcast::Receiver<String>,
    ) -> Self {
        Self {
            server,
            local,
            connection,
            thread,
            turn,
            posts,
            check_queue: true,
            enabled: true,
            attempt: None,
        }
    }

    pub(super) fn stop_sending(&mut self) {
        self.enabled = false;
    }

    pub(super) fn has_pending(&self) -> bool {
        self.attempt.is_some()
    }

    pub(super) async fn ready(steering: &mut Option<&mut Self>) -> Ready {
        let Some(steering) = steering else {
            return pending().await;
        };
        if let Some(attempt) = &mut steering.attempt {
            return match &mut attempt.reply {
                Some(reply) => Ready::Reply(
                    timeout_at(attempt.deadline, reply)
                        .await
                        .ok()
                        .and_then(Result::ok),
                ),
                None => pending().await,
            };
        }
        if !steering.enabled {
            return pending().await;
        }
        if !steering.check_queue {
            loop {
                match steering.posts.recv().await {
                    Ok(thread) if thread == steering.local.thread_id => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => break,
                    Ok(_) => continue,
                    Err(broadcast::error::RecvError::Closed) => return pending().await,
                }
            }
            steering.check_queue = true;
        }
        Ready::Queue
    }

    pub(super) fn process(&mut self, ready: Ready) -> Result<()> {
        match ready {
            Ready::Queue => {
                self.check_queue = false;
                // Reserve transport capacity before claiming durable input.
                // Backpressure leaves this message on the normal queue.
                let Ok(permit) = self.connection.commands.try_reserve() else {
                    return Ok(());
                };
                let Some((request, text)) =
                    self.server
                        .store
                        .claim_steer(self.local, self.thread, self.turn)?
                else {
                    return Ok(());
                };
                let (reply, receive) = oneshot::channel();
                permit.send(Command::Call {
                    method: "turn/steer",
                    params: json!({
                        "threadId": self.thread,
                        "expectedTurnId": self.turn,
                        "clientUserMessageId": request,
                        "input": [{"type":"text","text":text,"text_elements":[]}],
                    }),
                    reply,
                    stream: None,
                });
                self.attempt = Some(Attempt {
                    request,
                    deadline: TokioInstant::now() + RPC_TIMEOUT,
                    reply: Some(receive),
                    acknowledged: false,
                    observed: false,
                });
            }
            Ready::Reply(reply) => {
                let attempt = self
                    .attempt
                    .as_mut()
                    .context("Missing Codex steering attempt")?;
                attempt.reply = None;
                match reply {
                    Some(Ok(result)) if result["turnId"] == self.turn => {
                        attempt.acknowledged = true;
                        self.confirm()?;
                    }
                    // These JSON-RPC errors reject submission. An internal
                    // error, missing reply, or mismatched success is ambiguous.
                    Some(Err(Rejected(_, Some(-32600 | -32601 | -32602)))) if !attempt.observed => {
                        self.server.store.resolve_steer(
                            self.local,
                            self.thread,
                            self.turn,
                            &attempt.request,
                            false,
                        )?;
                        self.attempt = None;
                        self.enabled = false;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub(super) fn observe_user(&mut self, params: &Value) -> Result<()> {
        if let Some(attempt) = self.attempt.as_mut().filter(|attempt| {
            params["turnId"] == self.turn && params["item"]["clientId"] == attempt.request
        }) {
            attempt.observed = true;
            self.confirm()?;
        }
        Ok(())
    }

    fn confirm(&mut self) -> Result<()> {
        // The RPC accepts pending input. The matching user item shows that
        // Codex actually took it into this turn, even with frames reordered.
        if let Some(attempt) = self
            .attempt
            .as_ref()
            .filter(|a| a.acknowledged && a.observed)
        {
            self.server.store.resolve_steer(
                self.local,
                self.thread,
                self.turn,
                &attempt.request,
                true,
            )?;
            self.attempt = None;
            self.check_queue = true;
            self.server.announce_changes();
        }
        Ok(())
    }

    pub(super) async fn settle(&mut self) -> Result<()> {
        self.stop_sending();
        if self
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.reply.is_some())
        {
            let ready = Self::ready(&mut Some(&mut *self)).await;
            self.process(ready)?;
        }
        Ok(())
    }
}
