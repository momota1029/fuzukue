//! Multiplex user input with the existing JSONL stream. In particular,
//! Rpc::call cannot be used here: it would consume intervening tool and
//! agent notifications while looking for the steering receipt.
use super::*;
use crate::{Delivery, FastMode, Steering};
use tokio::sync::oneshot;

use super::speed::Speed;

pub(super) struct Input<'a> {
    pub(super) speed: Option<Speed>,
    handle: Option<Steering>,
    thread: &'a str,
    turn: &'a str,
    events: &'a mpsc::Sender<Event>,
    waiting: Option<oneshot::Receiver<Delivery>>,
    sent: Option<Delivery>,
    request: u64,
    // Server-initiated tool IDs and client RPC IDs have separate namespaces.
    phase_request: Option<(Value, bool)>,
}

impl<'a> Input<'a> {
    pub async fn start(
        handle: Option<Steering>,
        thread: &'a str,
        turn: &'a str,
        events: &'a mpsc::Sender<Event>,
    ) -> Self {
        let waiting = handle.as_ref().map(Steering::listen);
        if waiting.is_some() {
            let _ = events.send(Event::Steering(true)).await;
        }
        Self {
            handle,
            thread,
            turn,
            events,
            waiting,
            sent: None,
            speed: None,
            request: 4,
            phase_request: None,
        }
    }

    async fn change_speed(&mut self, rpc: &mut Rpc, mode: FastMode) -> Result<()> {
        let speed = self.speed.as_mut().unwrap();
        let fast = speed.allowed && mode.choose(speed.policy.short);
        self.request += 1;
        speed.pending = Some((
            mode,
            fast,
            tokio::time::Instant::now() + Duration::from_secs(3),
        ));
        rpc.send(json!({
            "id":self.request, "method":"turn/settings/update",
            "params":{"threadId":self.thread,"turnId":self.turn,
                      "serviceTier":if fast && speed.ultra && mode==FastMode::Auto {"ultrafast"} else if fast { "priority" } else { "default" }}
        }))
        .await
    }

    async fn progress(&self, text: &str) {
        let _ = self
            .events
            .send(Event::Progress(fuzukue_v3::ChatUpdate::Message {
                text: text.into(),
            }))
            .await;
    }

    async fn phase_reply(rpc: &mut Rpc, id: Value, accepted: bool) -> Result<()> {
        let text = if accepted {
            "Phase accepted for subsequent steps."
        } else {
            "Phase unavailable or overridden. Continue without retrying."
        };
        rpc.send(json!({"id": id, "result":{"success":accepted,
            "contentItems":[{"type":"inputText","text":text}]}}))
            .await
    }

    async fn process_frame(&mut self, rpc: &mut Rpc, frame: Value) -> Result<Option<Value>> {
        let p = &frame["params"];
        let current = p["threadId"] == self.thread && p["turnId"] == self.turn;
        let tool = frame["method"] == "item/tool/call" && !frame["id"].is_null();
        if tool {
            // Do not let a delayed hint race a user override or acknowledge
            // publication before the CLI has accepted turn/settings/update.
            let accepted = current
                && self.sent.is_none()
                && self
                    .speed
                    .as_mut()
                    .is_some_and(|s| s.pending.is_none() && s.hint(p));
            if !accepted {
                Self::phase_reply(rpc, frame["id"].clone(), false).await?;
                return Ok(None);
            }
            self.phase_request = Some((frame["id"].clone(), p["arguments"]["phase"] == "light"));
        }
        let receipt = !tool && self.receipt(&frame, true).await;
        if let Some(speed) = &mut self.speed {
            if current && !tool {
                speed.observe(&frame);
            }
            // Re-evaluate on receipts too. A tool may have started while a
            // previous setting or supplement was awaiting acknowledgement.
            if self.sent.is_none() && speed.needs_update() {
                self.change_speed(rpc, FastMode::Auto).await?;
            } else if speed.pending.is_none() && self.sent.is_none() {
                speed.release_workspace();
                if let Some((id, desired)) = self.phase_request.take() {
                    Self::phase_reply(rpc, id, speed.automatic() && speed.applied == desired)
                        .await?;
                }
            }
        }
        Ok((!tool && !receipt).then_some(frame))
    }

    pub async fn frame(&mut self, rpc: &mut Rpc) -> Result<Value> {
        loop {
            // Keep the listener armed during an automatic change. A concurrent
            // supplement waits for the receipt, without losing any JSONL frames.
            let pending = self.speed.as_ref().and_then(|s| s.pending);
            if self.waiting.is_none() || pending.is_some() {
                // A missing settings receipt must never strand a phase tool,
                // or prevent user steering for the rest of the turn.
                let frame = if let Some((_, _, deadline)) = pending {
                    match tokio::time::timeout_at(deadline, rpc.read(true)).await {
                        Ok(result) => result?,
                        Err(_) => {
                            json!({"id": self.request, "error":{"message":"settings timeout"}})
                        }
                    }
                } else {
                    rpc.read(true).await?
                };
                if let Some(frame) = self.process_frame(rpc, frame).await? {
                    return Ok(frame);
                }
                continue;
            }
            tokio::select! {
                frame = rpc.read(true) => {
                    if let Some(frame) = self.process_frame(rpc, frame?).await? { return Ok(frame); }
                },
                delivery = self.waiting.as_mut().unwrap() => {
                    self.waiting = None;
                    let Ok(note) = delivery else { continue };
                    if note.submitted.elapsed() > Duration::from_secs(8) {
                        self.waiting = self.handle.as_ref().map(Steering::listen);
                        note.rejected();
                        continue;
                    }
                    if let Some(speed) = &self.speed {
                        if note.uploads.is_empty() && FastMode::control(&note.note.message) {
                            let mode = FastMode::command(&note.note.message);
                            if let Some(mode) = mode.filter(|_| speed.allowed) {
                                self.sent = Some(note);
                                self.change_speed(rpc, mode).await?;
                            } else {
                                self.waiting = self.handle.as_ref().map(Steering::listen);
                                note.speed_error(if mode.is_some() {
                                    "このモデル・担当では Fast がオフです。"
                                } else {
                                    "作業中の速度変更には /fast on、/fast off、/fast auto を使ってください。"
                                });
                            }
                            continue;
                        }
                    }
                    self.request += 1;
                    rpc.send(json!({
                        "id": self.request,
                        "method": "turn/steer",
                        "params": {
                            "threadId": self.thread, "expectedTurnId": self.turn,
                            "input": [{"type":"text", "text":note.note.input()}]
                        }
                    })).await?;
                    self.sent = Some(note);
                }
            }
        }
    }

    async fn receipt(&mut self, frame: &Value, running: bool) -> bool {
        if !frame["method"].is_null() || frame["id"] != self.request {
            return false;
        }
        if let Some((mode, fast, _)) = self.speed.as_mut().and_then(|s| s.pending.take()) {
            let note = self.sent.take();
            let manual = note.is_some();
            if manual && running {
                self.waiting = self.handle.as_ref().map(Steering::listen);
            }
            if frame["error"].is_null() && frame["result"]["status"] == "applied" {
                let speed = self.speed.as_mut().unwrap();
                speed.applied = fast;
                if manual {
                    *speed.policy.mode.lock().unwrap() = mode;
                    speed.unsupported = false;
                }
                let _ = self
                    .events
                    .send(Event::Tuning {
                        effort: speed.effort.clone(),
                        fast,
                    })
                    .await;
                if let Some(note) = note {
                    let _ = self.events.send(Event::Supplement(note)).await;
                }
                let tier = if fast && speed.ultra && mode == FastMode::Auto {
                    "Ultrafast"
                } else if fast {
                    "Fast"
                } else {
                    "通常速度"
                };
                self.progress(&format!(
                    "この依頼の後続の推論に{tier}を指定しました（{}）。",
                    mode.label()
                ))
                .await;
            } else if let Some(note) = note {
                note.speed_error("実行中の速度変更は適用されませんでした。");
            } else {
                self.speed.as_mut().unwrap().unsupported = true;
                self.progress(
                    "速度の自動変更を確認できなかったため、この処理での自動切り替えを止めました。",
                )
                .await;
            }
            return true;
        }
        let Some(mut note) = self.sent.take() else {
            return false;
        };
        // Both rejection and recording can wake the submitting thread
        // immediately, even before a rejected upload directory is dropped.
        // Re-arm this turn first, but never while draining a terminal reply.
        if running {
            self.waiting = self.handle.as_ref().map(Steering::listen);
        }
        if frame["error"].is_null() && frame["result"]["turnId"] == self.turn {
            if let Some(speed) = &mut self.speed {
                if !note.uploads.is_empty() || !crate::fast::short(&note.note.message) {
                    speed.work();
                }
            }
            if let Some(handle) = &self.handle {
                handle.remember(&mut note);
            }
            let _ = self.events.send(Event::Supplement(note)).await;
        } else {
            note.rejected();
        }
        true
    }

    pub async fn close(&mut self, rpc: &mut Rpc) {
        if self.handle.is_none() {
            return;
        }
        if let Some(mut waiting) = self.waiting.take() {
            waiting.close();
            if let Ok(note) = waiting.try_recv() {
                note.rejected();
            }
        }
        let _ = self.events.send(Event::Steering(false)).await;
        // The terminal notification and the reply to a concurrent steer
        // can cross. Do not turn a completed answer into a failed turn.
        if self.sent.is_some() {
            let _ = timeout(Duration::from_secs(2), async {
                while let Ok(frame) = rpc.read(true).await {
                    if self.receipt(&frame, false).await {
                        break;
                    }
                }
            })
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unsupported_speed_change_keeps_tier_and_steering_listener() {
        let handle = Steering::default();
        let (events, mut rx) = mpsc::channel(3);
        let mut input = Input::start(Some(handle.clone()), "chat", "turn", &events).await;
        assert!(matches!(rx.recv().await, Some(Event::Steering(true))));
        let config = Config::demo()
            .with_fast_mode(FastMode::Auto)
            .with_model_policy(
                crate::Model::new("test".into(), "high".into(), true),
                vec![],
            );
        let mut speed = Speed::new(&config).unwrap();
        speed.pending = Some((FastMode::On, true, tokio::time::Instant::now()));
        input.speed = Some(speed);
        let sender = handle.clone();
        let change = tokio::task::spawn_blocking(move || {
            sender.deliver("change".into(), "/fast on".into(), vec![])
        });
        input.sent = Some(input.waiting.take().unwrap().await.unwrap());
        input.request = 5;
        assert!(
            input
                .receipt(&json!({"id":5,"result":{"status":"unsupported"}}), true)
                .await
        );
        assert!(change.await.unwrap().is_err());
        let speed = input.speed.as_ref().unwrap();
        assert!(!speed.applied);
        assert_eq!(*speed.policy.mode.lock().unwrap(), FastMode::Auto);
        let next = tokio::task::spawn_blocking(move || {
            handle.deliver("next".into(), "追記".into(), vec![])
        });
        input.sent = Some(input.waiting.take().unwrap().await.unwrap());
        input.request = 6;
        assert!(
            input
                .receipt(&json!({"id":6,"result":{"turnId":"turn"}}), true)
                .await
        );
        let Some(Event::Supplement(note)) = rx.recv().await else {
            panic!("missing ordinary supplement")
        };
        note.recorded(true);
        assert!(next.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn a_rejected_supplement_does_not_close_the_rest_of_the_turn() {
        let handle = Steering::default();
        let (events, mut rx) = mpsc::channel(2);
        let mut input = Input::start(Some(handle.clone()), "chat", "turn", &events).await;
        assert!(matches!(rx.recv().await, Some(Event::Steering(true))));
        for (id, running, accepted) in [(5, true, false), (6, true, true), (7, false, false)] {
            let sender = handle.clone();
            let task = tokio::task::spawn_blocking(move || {
                sender.deliver(id.to_string(), "補足".into(), vec![])
            });
            let note = input.waiting.take().unwrap().await.unwrap();
            input.sent = Some(note);
            input.request = id;
            let reply = if accepted {
                json!({"id":id, "result":{"turnId":"turn"}})
            } else {
                json!({"id":id, "error":{"message":"rejected"}})
            };
            assert!(input.receipt(&reply, running).await);
            assert_eq!(input.waiting.is_some(), running);
            if accepted {
                let Some(Event::Supplement(note)) = rx.recv().await else {
                    panic!("missing accepted supplement")
                };
                note.recorded(true);
            }
            assert_eq!(task.await.unwrap().is_ok(), accepted);
        }
        assert!(handle
            .deliver("late".into(), "終了後".into(), vec![])
            .is_err());
    }
}
