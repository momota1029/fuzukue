//! The server owns the queue. The editor is local and stays separate from the
//! composer, including when a question arrives or the original turn finishes.
use super::*;
use fuzukue_server_protocol::{ChatFollowup, FollowupChange};

pub(super) struct Edit {
    cursor: u64,
    id: String,
    revision: u64,
    pub(super) input: Entity<TextareaState>,
}

impl Client {
    /// The work stream may confirm a queued post before its command socket
    /// replies, or after a lost acknowledgement and reconnect.
    pub(super) fn receive_work(
        &mut self,
        thread: &str,
        work: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_open_work(work);
        if let Some(post) = &self.drafts[thread].post {
            // Direct posts can be steered into the active turn. They appear
            // in the lightweight preview until steering or delivery succeeds.
            let direct = self.open_work["chat_followups"].as_array()
                .is_some_and(|items| items.iter().any(|item| item["request_id"] == post.id));
            if direct || self.followups.iter().flatten().any(|entry| {
                entry.id == post.id
                    && entry.text == post.text
                    && entry.attachments.iter().map(|file| &file.id).eq(&post.attachment_ids)
            }) {
                self.confirm_post(thread, &post.id.clone(), window, cx);
            }
        }
    }

    /// Only negotiated work snapshots include a queue, even when it is empty.
    /// An old snapshot can briefly overlap the next turn during replay.
    pub(super) fn followup_cursor(&self) -> Option<u64> {
        let transcript = self.transcript.as_ref()?;
        let desk = &self.open_work["desk"];
        let cursor = desk["cursor"].as_u64()?;
        (transcript.turn_cursor() == Some(cursor) && self.followups.is_some()).then_some(cursor)
    }

    fn edit_followup(&mut self, cursor: u64, entry: &ChatFollowup, window: &mut Window, cx: &mut Context<Self>) {
        if self.followup_cursor() != Some(cursor) {
            return;
        }
        let input = cx.new(|cx| chat_input::new(4, window, cx));
        input.update(cx, |input, cx| input.set_value(entry.text.clone(), window, cx));
        input.read(cx).focus_handle(cx).focus(window, cx);
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        let draft = self.drafts.get_mut(self.selected.as_ref().unwrap()).unwrap();
        draft.followup_edit = Some(Edit { cursor, id: entry.id.clone(), revision: entry.revision, input });
        cx.notify();
    }

    fn save_followup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.selected.clone() else { return };
        let Some(edit) = &self.drafts[&thread].followup_edit else { return };
        let text = edit.input.read(cx).value().to_string();
        if composing(&edit.input, window, cx) || text.trim().is_empty() {
            return;
        }
        let request = Request::ChangeFollowup {
            thread_id: thread.clone(),
            turn_cursor: edit.cursor,
            id: edit.id.clone(),
            change: FollowupChange::Edit { revision: edit.revision, text },
        };
        self.action(thread, request, None, window, cx);
    }

    pub(super) fn followup_panel(&self, thread: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let draft = &self.drafts[thread];
        let entries = self.followups.as_deref().unwrap_or_default();
        let disabled = draft.action_pending || self.stream_error.is_some();
        let panel = v_flex()
            .id("pending-followups")
            .min_w_0()
            .w_full()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().button_primary.opacity(0.05))
            .px_2()
            .text_sm();
        if let Some(edit) = &draft.followup_edit {
            let current = self.followup_cursor() == Some(edit.cursor)
                && entries.iter().any(|entry| entry.id == edit.id && entry.revision == edit.revision);
            let label = self.locale.text(if current {
                "fuzukue-client-followup-editing"
            } else {
                "fuzukue-client-followup-changed"
            });
            return Some(
                panel
                    .child(
                        h_flex()
                            .gap_1()
                            .child(div().flex_1().min_w_0().child(label))
                            .child(
                                touch_button("followup-discard")
                                    .ghost()
                                    .label(self.locale.text("fuzukue-client-cancel"))
                                    .disabled(draft.action_pending)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(id) = &this.selected {
                                            this.drafts.get_mut(id).unwrap().followup_edit = None;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                touch_button("followup-save")
                                    .primary()
                                    .label(self.locale.text("fuzukue-client-document-save"))
                                    .disabled(
                                        disabled || !current || edit.input.read(cx).value().trim().is_empty(),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| this.save_followup(window, cx))),
                            ),
                    )
                    .child(sizes::touch_textarea(&edit.input, label))
                    .into_any_element(),
            );
        }
        let cursor = self.followup_cursor()?;
        if entries.is_empty() {
            return None;
        }
        let rows = entries.iter().enumerate().map(|(index, entry)| {
            let thread = thread.to_owned();
            let id = entry.id.clone();
            let edit_id = id.clone();
            let revision = entry.revision;
            let mut preview: String =
                entry.text.trim().chars().take(160).map(|c| if c.is_whitespace() { ' ' } else { c }).collect();
            for attachment in &entry.attachments {
                if !preview.is_empty() {
                    preview.push_str("  ·  ");
                }
                preview.push_str(&attachment.name);
            }
            h_flex()
                .w_full()
                .min_w_0()
                .flex_none()
                .gap_1()
                .child(div().min_w_0().flex_1().truncate().child(preview))
                .child(
                    touch_button(format!("followup-edit-{index}"))
                        .ghost()
                        .label(self.locale.text("workbench-edit"))
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(entry) = this.followups.iter().flatten().find(|e| e.id == edit_id).cloned()
                            {
                                this.edit_followup(cursor, &entry, window, cx);
                            }
                        })),
                )
                .child(
                    touch_button(format!("followup-cancel-{index}"))
                        .ghost()
                        .label(self.locale.text("fuzukue-client-followup-cancel"))
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.action(
                                thread.clone(),
                                Request::ChangeFollowup {
                                    thread_id: thread.clone(),
                                    turn_cursor: cursor,
                                    id: id.clone(),
                                    change: FollowupChange::Cancel { revision },
                                },
                                None,
                                window,
                                cx,
                            );
                        })),
                )
        });
        Some(
            panel
                .child(
                    div()
                        .pt_2()
                        .text_color(cx.theme().muted_foreground)
                        .child(self.locale.text("fuzukue-client-followup-pending")),
                )
                .child(v_flex().id("followup-list").max_h(px(132.)).overflow_y_scroll().children(rows))
                .into_any_element(),
        )
    }
}
