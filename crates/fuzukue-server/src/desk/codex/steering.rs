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
    Queue(mpsc::OwnedPermit<Command>),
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

    pub(super) fn awaiting_user_item(&self) -> bool {
        self.attempt.as_ref().is_some_and(|attempt| !attempt.observed)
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
        // Wait for capacity inside the select so a full channel neither
        // blocks cancellation nor loses the only wakeup for this post.
        // check_queue stays set if a progress frame wins the race.
        match steering.connection.commands.clone().reserve_owned().await {
            Ok(permit) => Ready::Queue(permit),
            Err(_) => pending().await,
        }
    }

    pub(super) fn process(&mut self, ready: Ready, usage: &mut ContextUsage) -> Result<()> {
        match ready {
            Ready::Queue(permit) => {
                self.check_queue = false;
                let Some((request, text)) =
                    self.server
                        .store
                        .claim_steer(self.local, self.thread, self.turn)?
                else {
                    return Ok(());
                };
                let (reply, receive) = oneshot::channel();
                if let Some(measurement) = &mut usage.measurement {
                    measurement.steer_submitted();
                }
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
                        self.confirm(usage)?;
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

    pub(super) fn observe_user(&mut self, params: &Value, usage: &mut ContextUsage) -> Result<bool> {
        if let Some(attempt) = self.attempt.as_mut().filter(|attempt| {
            !attempt.observed && params["turnId"] == self.turn && params["item"]["clientId"] == attempt.request
        }) {
            attempt.observed = true;
            self.confirm(usage)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn confirm(&mut self, usage: &mut ContextUsage) -> Result<()> {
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
            if let Some(measurement) = &mut usage.measurement {
                measurement.steer_confirmed();
            }
            self.attempt = None;
            self.check_queue = true;
            self.server.announce_changes();
        }
        Ok(())
    }

    pub(super) async fn settle(&mut self, usage: &mut ContextUsage) -> Result<()> {
        self.stop_sending();
        if self
            .attempt
            .as_ref()
            .is_some_and(|attempt| attempt.reply.is_some())
        {
            let ready = Self::ready(&mut Some(&mut *self)).await;
            self.process(ready, usage)?;
        }
        Ok(())
    }
}
