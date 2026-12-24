//! Multiplex user input with the existing JSONL stream. In particular,
//! Rpc::call cannot be used here: it would consume intervening tool and
//! agent notifications while looking for the steering receipt.
use super::*;
use crate::{Delivery, Steering};
use tokio::sync::oneshot;

pub(super) struct Input<'a> {
    handle: Option<Steering>,
    thread: &'a str,
    turn: &'a str,
    events: &'a mpsc::Sender<Event>,
    waiting: Option<oneshot::Receiver<Delivery>>,
    sent: Option<Delivery>,
    request: u64,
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
            request: 4,
        }
    }

    pub async fn frame(&mut self, rpc: &mut Rpc) -> Result<Value> {
        loop {
            let Some(waiting) = self.waiting.as_mut() else {
                let frame = rpc.read().await?;
                if self.receipt(&frame).await {
                    self.waiting = self.handle.as_ref().map(Steering::listen);
                    continue;
                }
                return Ok(frame);
            };
            tokio::select! {
                frame = rpc.read() => return frame,
                delivery = waiting => {
                    self.waiting = None;
                    let Ok(note) = delivery else { continue };
                    if note.submitted.elapsed() > Duration::from_secs(8) {
                        note.rejected();
                        self.waiting = self.handle.as_ref().map(Steering::listen);
                        continue;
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

    async fn receipt(&mut self, frame: &Value) -> bool {
        if frame["id"] != self.request {
            return false;
        }
        let Some(mut note) = self.sent.take() else {
            return false;
        };
        if frame["error"].is_null() && frame["result"]["turnId"] == self.turn {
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
                while let Ok(frame) = rpc.read().await {
                    if self.receipt(&frame).await {
                        break;
                    }
                }
            })
            .await;
        }
    }
}
