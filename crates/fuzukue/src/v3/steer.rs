//! Deliver input to the exact task displayed by the composer. Never replay an
//! undelivered supplement as a new request, even across a tab change or retry.
use super::*;

pub(super) struct Pending {
    turn: String,
    id: String,
    message: String,
    attachments: Vec<fuzukue_v3::Upload>,
    pub error: Option<String>,
}

impl Desk {
    pub(super) fn supplement_target(&self) -> Option<&str> {
        if let Some(id) = self
            .sent_turn
            .as_ref()
            .filter(|id| !self.chat.iter().any(|t| &t.id == *id))
        {
            return Some(id);
        }
        self.chat
            .last()
            .filter(|t| t.phase.active())
            .map(|t| t.id.as_str())
    }
    pub(super) fn supplement_sending(&self) -> bool {
        self.supplements
            .get(&self.room_key())
            .is_some_and(|s| s.error.is_none())
    }
    pub(super) fn accepts_supplement(&self) -> bool {
        self.chat
            .last()
            .is_some_and(|t| t.steerable && self.supplement_target() == Some(&t.id))
    }

    // A click must not become a new question if a final answer arrived
    // between rendering the button and handling its event.
    pub(super) fn submit_to(
        &mut self,
        room: &str,
        turn: Option<&str>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if w.has_marked_text(cx) || self.room_key() != room {
            return;
        }
        if self.supplement_target() != turn {
            self.status = tr!("v3-steer-finished").into();
            cx.notify();
            return;
        }
        self.ask(w, cx);
    }

    pub(crate) fn comment_queued(&self, key: &str) -> bool {
        matches!(self.pending.as_ref(),Some(sync::Operation::Ask{id,..}) if id==key)
            || self
                .supplements
                .get(&self.room_key())
                .is_some_and(|p| p.id == key)
    }
    pub(super) fn send_supplement(
        &mut self,
        message: String,
        comment: Option<String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if w.has_marked_text(cx) || self.supplement_sending() {
            return;
        }
        let room = self.room_key();
        let Some(turn) = self.supplement_target().map(str::to_owned) else {
            return;
        };

        if !self.online
            || !self.accepts_supplement()
            || self.uploads.loading(&room)
            || (!self.uploads.supported && !self.uploads.pending(&room).is_empty())
            || (self.uploads.pending(&room).is_empty() && message.trim().is_empty())
        {
            return;
        }
        let attachments = self
            .uploads
            .pending(&room)
            .iter()
            .map(|p| p.upload.clone())
            .collect::<Vec<_>>();
        // Reuse the id on a manual retry after a lost receipt.
        let id = self
            .supplements
            .get(&room)
            .filter(|s| s.turn == turn && s.message == message && s.attachments == attachments)
            .map(|s| s.id.clone())
            .unwrap_or_else(|| {
                comment
                    .clone()
                    .unwrap_or_else(|| format!("{:032x}", rand::random::<u128>()))
            });
        if let Some(key) = comment {
            self.comments.rekey(&key, &id)
        }
        let endpoint = self.config.endpoint.clone();
        let request = Request::Steer {
            file: self.file.clone(),
            app_id: self.apps[self.active].key.clone(),
            key: roots::key(&endpoint).unwrap_or_default(),
            id: turn.clone(),
            note_id: id.clone(),
            message: message.clone(),
            attachments: attachments.clone(),
        };
        self.supplements.insert(
            room.clone(),
            Pending {
                turn,
                id: id.clone(),
                message,
                attachments,
                error: None,
            },
        );
        self.status.clear();
        cx.notify();
        // An acknowledgement can arrive while the user is typing or when
        // another tab is visible. Do not pause chat polling or autosave.
        cx.spawn_in(w, async move |desk, cx| {
            let result = smol::unblock(move || endpoint.connection().call(request)).await;
            let _ = desk.update_in(cx, |s, w, cx| {
                let Some(p) = s.supplements.get_mut(&room).filter(|p| p.id == id) else {
                    return;
                };
                match result {
                    Ok(Reply::Accepted) => s.clear_supplement(&room, w, cx),
                    Ok(Reply::Error { message }) => p.error = Some(message),
                    _ => p.error = Some(tr!("v3-steer-uncertain").into()),
                }
                s.next_sync = Instant::now();
                cx.notify();
            });
        })
        .detach()
    }

    pub(super) fn confirm_supplement(&mut self, w: &mut Window, cx: &mut Cx) {
        let room = self.room_key();
        if let Some(p) = self.supplements.get(&room) {
            if self.chat.iter().rev().any(|t| {
                t.id == p.turn
                    && t.supplements
                        .iter()
                        .any(|s| s.id == p.id && s.message == p.message)
            }) {
                self.clear_supplement(&room, w, cx);
            }
        }
    }

    fn clear_supplement(&mut self, room: &str, w: &mut Window, cx: &mut Cx) {
        let Some(p) = self.supplements.remove(room) else {
            return;
        };
        self.uploads.accept(room, &p.attachments);
        if self.room_key() == room {
            if !p.attachments.is_empty() {
                self.uploads.close_preview();
                self.inbox = "@files".into();
            }
            if !self.comments.accepted(&p.id, &p.turn) {
                self.clear_targeted(&p.message, w, cx)
            }
        } else if self.drafts.get(room) == Some(&p.message) {
            self.drafts.remove(room);
        }
    }
}
