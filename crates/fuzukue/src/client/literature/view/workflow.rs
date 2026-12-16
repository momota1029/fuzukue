use fuzukue_server_protocol::{
    valid_document_text, DocumentSnapshot, DocumentWriteOutcome, MAX_DOCUMENT_PASSAGE_REQUEST_BYTES,
};
use gpui_kit::{base::Disableable as _, component::input::TextareaState, App, ClipboardItem};

use super::*;
use crate::document_content::{recovery_notice, write_document_at};
use crate::sizes::touch_textarea;

#[derive(Default)]
pub(super) struct Workflow {
    drafts: Vec<Draft>,
    active: Option<usize>,
    preparing: Option<Task<()>>,
    navigation: u64,
    busy: bool,
    notice: Option<String>,
}

struct Draft {
    selection: Selection,
    passage: Passage,
    purpose: Purpose,
    instruction: Entity<TextareaState>,
    replacement: Entity<TextareaState>,
    request_id: String,
    thread: Option<String>,
    submitted: Option<String>,
    sent: bool,
    preview: Option<String>,
    finished: bool,
}

impl Workflow {
    pub(super) fn clear_selection(&mut self) {
        self.invalidate_selection();
        self.active = None;
        self.notice = None;
    }

    fn invalidate_selection(&mut self) {
        self.preparing = None;
        self.navigation = self.navigation.wrapping_add(1);
    }

    fn existing(&self, passage: &Passage, purpose: Purpose) -> Option<usize> {
        self.drafts
            .iter()
            .position(|draft| draft.passage.id() == passage.id() && draft.purpose == purpose)
    }
}

impl Literature {
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn passage_conflict_visible(&self) -> bool {
        self.workflow.notice.as_deref()
            == Some(self.locale.text("fuzukue-client-edit-revision-changed"))
    }

    pub(crate) fn passage_draft_pending(&self, cx: &App) -> bool {
        self.workflow.drafts.iter().any(|draft| {
            !draft.sent
                || (!draft.finished
                    && (draft.preview.is_some() || !draft.replacement.read(cx).value().is_empty()))
        })
    }

    pub(crate) fn passage_busy(&self) -> bool {
        self.workflow.busy
    }

    pub(crate) fn clear_passage_selection(&mut self, cx: &mut Context<Self>) {
        self.workflow.invalidate_selection();
        if let Some(body) = &self.body {
            body.update(cx, |body, cx| {
                let offset = body.selected_range().end;
                body.set_selected_range(offset..offset, cx);
            });
        }
        cx.notify();
    }

    pub(super) fn is_active(&self, cx: &App) -> bool {
        self.client
            .upgrade()
            .is_some_and(|client| client.read(cx).literature_is_active(&self.file.id))
    }

    pub(super) fn selection_snapshot(&self, cx: &App) -> Option<Selection> {
        let Load::Ready((location, manifest)) = &self.manifest else {
            return None;
        };
        let Load::Ready(detail) = &self.detail else {
            return None;
        };
        let index = self.selected?;
        let editor = self.body.as_ref()?.read(cx);
        let body = editor.value().to_string();
        let range = editor.selected_range();
        selected_text(&body, range.clone())?;
        Some(Selection {
            generation: manifest.generation.clone(),
            index,
            entry: manifest.entries[index].id.clone(),
            card: location.reference(detail.card.as_deref()?, Target::Claim)?,
            body,
            range,
        })
    }

    fn prepare_passage(&mut self, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) {
        if self.workflow.busy || self.workflow.preparing.is_some() || !self.is_active(cx) {
            return;
        }
        self.workflow.notice = None;
        let Some(selection) = self.selection_snapshot(cx) else {
            self.workflow.notice = Some(self.locale.text("literature-select-passage").into());
            cx.notify();
            return;
        };
        let editor = self.body.as_ref().map(Entity::entity_id);
        let (address, file) = (self.address, self.file.clone());
        self.workflow.preparing = Some(cx.spawn_in(window, async move |view, cx| {
            let result = timely(selection.resolve(address, &file)).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.workflow.preparing = None;
                if !this.is_active(cx)
                    || this.body.as_ref().map(Entity::entity_id) != editor
                    || this
                        .selection_snapshot(cx)
                        .is_none_or(|current| current.range != selection.range)
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(passage) => {
                        let index = if let Some(index) = this.workflow.existing(&passage, purpose) {
                            this.workflow.drafts[index].selection = selection;
                            index
                        } else {
                            let locale = this.locale;
                            let instruction = cx.new(|cx| {
                                TextareaState::new(window, cx)
                                    .auto_grow(2, 5)
                                    .placeholder(locale.text("literature-add-instructions"))
                            });
                            let replacement = cx.new(|cx| {
                                TextareaState::new(window, cx)
                                    .auto_grow(2, 5)
                                    .placeholder(locale.text("literature-paste-proposal"))
                            });
                            cx.observe(&replacement, |_, _, cx| cx.notify()).detach();
                            this.workflow.drafts.push(Draft {
                                selection,
                                passage,
                                purpose,
                                instruction,
                                replacement,
                                request_id: format!("{:032x}", rand::random::<u128>()),
                                thread: None,
                                submitted: None,
                                sent: false,
                                preview: None,
                                finished: false,
                            });
                            this.workflow.drafts.len() - 1
                        };
                        this.workflow.active = Some(index);
                    }
                    Err(_) => {
                        this.workflow.notice =
                            Some(this.locale.text("literature-passage-stale").into())
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn send_passage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workflow.busy || self.workflow.preparing.is_some() || !self.is_active(cx) {
            return;
        }
        let Some(index) = self.workflow.active else {
            return;
        };
        let draft = &self.workflow.drafts[index];
        if draft.sent || crate::composing(&draft.instruction, window, cx) {
            return;
        }
        let text = draft.submitted.clone().unwrap_or_else(|| {
            draft.passage.draft_message(
                self.locale,
                draft.purpose,
                draft.instruction.read(cx).value().as_ref(),
            )
        });
        if text.len() > MAX_DOCUMENT_PASSAGE_REQUEST_BYTES {
            self.workflow.notice = Some(self.locale.text("literature-request-too-large").into());
            cx.notify();
            return;
        }
        let (address, file) = (self.address, self.file.clone());
        let (selection, reference) = (draft.selection.clone(), draft.passage.id().to_owned());
        let title = self.locale.text(draft.purpose.key()).to_owned();
        let request = draft.request_id.clone();
        let navigation = self.workflow.navigation;
        self.workflow.busy = true;
        self.workflow.notice = None;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = timely(async {
                let current = selection.resolve(address, &file).await?;
                ensure!(current.id() == reference, "Passage changed");
                let still_active = view.update(cx, |this, cx| {
                    if this.workflow.active != Some(index)
                        || this.workflow.navigation != navigation
                        || !this.is_active(cx)
                    {
                        return false;
                    }
                    this.workflow.drafts[index].submitted = Some(text.clone());
                    cx.notify();
                    true
                })?;
                ensure!(still_active, "Selection changed");
                passage::send(address, current.file, title, request, text).await
            })
            .await;
            let _ = view.update(cx, |this, cx| {
                this.workflow.busy = false;
                let sent = result.is_ok();
                let draft = &mut this.workflow.drafts[index];
                draft.sent = sent;
                draft.thread = result.ok();
                if this.workflow.active == Some(index) {
                    let key = if sent {
                        "literature-draft-sent"
                    } else if this.workflow.drafts[index].submitted.is_none() {
                        "literature-passage-stale"
                    } else {
                        "literature-send-unconfirmed"
                    };
                    this.workflow.notice = Some(this.locale.text(key).into());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_passage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workflow.busy || self.workflow.preparing.is_some() || !self.is_active(cx) {
            return;
        }
        let Some(index) = self.workflow.active else {
            return;
        };
        let draft = &mut self.workflow.drafts[index];
        let Some(text) = draft
            .preview
            .as_deref()
            .filter(|_| !draft.finished)
            .and_then(|proposal| draft.passage.replacement(proposal))
        else {
            return;
        };
        let passage = draft.passage.clone();
        if self.client.upgrade().is_none_or(|client| {
            client
                .read(cx)
                .document_has_local_changes(&passage.file.id, cx)
        }) {
            self.workflow.notice = Some(self.locale.text("fuzukue-client-edit-unsaved").into());
            cx.notify();
            return;
        }
        let (address, locale) = (self.address, self.locale);
        self.workflow.busy = true;
        self.workflow.notice = None;
        draft.finished = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let expected = DocumentSnapshot::new(text.clone()).revision;
            let result = write_document_at(
                address,
                &passage.file.id,
                Some(passage.file.locator),
                passage.base.revision,
                text,
                locale,
            )
            .await;
            let notice = match result {
                Ok(DocumentWriteOutcome::Saved {
                    revision,
                    concurrent_save,
                }) if revision == expected => concurrent_save.map_or_else(
                    || locale.text("fuzukue-client-edit-applied").into(),
                    |notice| {
                        recovery_notice(locale, "fuzukue-client-document-concurrent-save", notice)
                    },
                ),
                Ok(DocumentWriteOutcome::RevisionChanged { .. }) => {
                    locale.text("fuzukue-client-edit-revision-changed").into()
                }
                Ok(DocumentWriteOutcome::RecoveryNeeded { notice }) => {
                    recovery_notice(locale, "fuzukue-client-edit-recovery-needed", notice)
                }
                Ok(DocumentWriteOutcome::Saved { .. }) => {
                    locale.text("fuzukue-client-edit-save-unconfirmed").into()
                }
                Err(error) => error,
            };
            let _ = view.update(cx, |this, cx| {
                this.workflow.busy = false;
                if this.workflow.active == Some(index) {
                    this.workflow.notice = Some(notice);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn passage_controls(&self, cx: &Context<Self>) -> AnyElement {
        let blocked = self.workflow.busy || self.workflow.preparing.is_some();
        let mut controls = v_flex().gap_2().child(
            h_flex().gap_2().flex_wrap().children(
                [Purpose::Research, Purpose::Review]
                    .into_iter()
                    .map(|purpose| {
                        self.button(purpose.key(), purpose.key())
                            .disabled(blocked)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.prepare_passage(purpose, window, cx)
                            }))
                    }),
            ),
        );
        if let Some(notice) = &self.workflow.notice {
            controls = controls.child(
                div()
                    .id("literature-workflow-status")
                    .text_sm()
                    .child(notice.clone()),
            );
        }
        let Some(draft) = self
            .workflow
            .active
            .map(|index| &self.workflow.drafts[index])
        else {
            return controls.into_any_element();
        };
        let locale = self.locale;
        controls = controls
            .child(
                div()
                    .font_semibold()
                    .child(locale.text(draft.purpose.key())),
            )
            .child(div().text_sm().child(locale.text("literature-scope")))
            .child(
                div()
                    .text_sm()
                    .child(locale.text(draft.purpose.instruction())),
            )
            .child(
                div()
                    .id("literature-passage-reference")
                    .max_h(px(150.))
                    .overflow_y_scroll()
                    .text_sm()
                    .child(
                        serde_json::to_string_pretty(&draft.passage.reference_data())
                            .unwrap_or_default(),
                    ),
            );
        controls = controls.child(
            div().id("literature-draft-input").child(
                touch_textarea(
                    &draft.instruction,
                    locale.text("literature-add-instructions"),
                )
                .readonly(blocked || draft.submitted.is_some()),
            ),
        );
        controls = controls.child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .children((!draft.sent).then(|| {
                    self.button(
                        "literature-send",
                        if draft.submitted.is_some() {
                            "literature-send-retry"
                        } else {
                            "literature-send"
                        },
                    )
                    .disabled(blocked)
                    .on_click(cx.listener(|this, _, window, cx| this.send_passage(window, cx)))
                }))
                .children(draft.thread.as_ref().filter(|_| draft.sent).map(|thread| {
                    let thread = thread.clone();
                    self.button("literature-open-result", "literature-open-result")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let _ = this.client.update(cx, |client, cx| {
                                client.open_conversation(thread.clone(), window, cx)
                            });
                        }))
                })),
        );
        controls
            .child(self.proposal_controls(draft, blocked, cx))
            .into_any_element()
    }

    fn proposal_controls(&self, draft: &Draft, blocked: bool, cx: &Context<Self>) -> AnyElement {
        let Some(proposal) = &draft.preview else {
            return v_flex()
                .gap_2()
                .child(
                    div().id("literature-replacement-input").child(
                        touch_textarea(
                            &draft.replacement,
                            self.locale.text("literature-paste-proposal"),
                        )
                        .readonly(blocked),
                    ),
                )
                .child(
                    self.button("literature-preview", "literature-preview")
                        .disabled(blocked)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.workflow.busy {
                                return;
                            }
                            if let Some(index) = this.workflow.active {
                                let draft = &mut this.workflow.drafts[index];
                                if !crate::composing(&draft.replacement, window, cx) {
                                    let replacement = draft.replacement.read(cx).value();
                                    if valid_document_text(&replacement) {
                                        draft.preview = Some(replacement.to_string());
                                        cx.notify();
                                    }
                                }
                            }
                        })),
                )
                .into_any_element();
        };
        let old = draft.passage.reference_data()["passage"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let diff = similar::TextDiff::from_lines(&old, proposal)
            .unified_diff()
            .to_string();
        v_flex()
            .gap_2()
            .child(
                div()
                    .id("literature-proposal-diff")
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .text_sm()
                    .children(diff.lines().map(|line| div().child(line.to_owned()))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        self.button("literature-copy-proposal", "literature-copy-proposal")
                            .on_click(cx.listener({
                                let proposal = proposal.clone();
                                move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        proposal.clone(),
                                    ))
                                }
                            })),
                    )
                    .children((!draft.finished).then(|| {
                        self.button("literature-reject", "literature-reject")
                            .disabled(blocked)
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.workflow.busy {
                                    return;
                                }
                                if let Some(index) = this.workflow.active {
                                    let draft = &mut this.workflow.drafts[index];
                                    draft.preview = None;
                                    draft
                                        .replacement
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                    cx.notify();
                                }
                            }))
                    }))
                    .children(
                        (!draft.finished && draft.passage.replacement(proposal).is_some()).then(
                            || {
                                self.button("literature-accept", "literature-accept")
                                    .disabled(blocked)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.apply_passage(window, cx)
                                    }))
                            },
                        ),
                    ),
            )
            .into_any_element()
    }
}
