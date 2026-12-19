use crate::sizes::{touch_button, touch_textarea};

use std::net::SocketAddr;

use anyhow::{ensure, Result};
use fuzukue_i18n::FluentArgs;
use fuzukue_server_protocol::{
    Document, DocumentEditContext, DocumentEditPreview, DocumentEditReference,
    DocumentParentExpectation, DocumentRoute, DocumentSnapshot, DocumentWriteOutcome,
    EditorTabTarget, Request, Response,
};
use gpui_kit::{
    base::{input::Enter, Disableable as _, StyledExt as _},
    component::{
        button::ButtonVariants as _,
        h_flex,
        input::TextareaState,
        v_flex, ActiveTheme as _,
    },
    div,
    prelude::*,
    px, AnyElement, Context, Entity, Window,
};

use super::{
    composing,
    document_content::{recovery_notice, write_document},
    rich_document::Viewer,
    unexpected, wire, Client,
};

pub(super) struct DocumentCommand {
    pub(super) input: Entity<TextareaState>,
    retry: Option<CommandPost>,
    pub(super) sending: bool,
    error: Option<String>,
    accepted: Option<String>,
}

#[derive(Clone)]
struct CommandPost {
    id: String,
    text: String,
    route: DocumentRoute,
    edit: DocumentEditContext,
}

#[derive(Default)]
pub(super) struct EditReview {
    pub(super) preview: Option<DocumentEditPreview>,
    pub(super) busy: bool,
    pub(super) notice: Option<String>,
}

impl Client {
    pub(super) fn init_document_command(
        &mut self,
        document_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.document_commands
            .entry(document_id.into())
            .or_insert_with(|| {
                let label = self.locale.text("fuzukue-client-document-command");
                let input = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, 4)
                        .placeholder(label)
                });
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                DocumentCommand {
                    input,
                    retry: None,
                    sending: false,
                    error: None,
                    accepted: None,
                }
            });
    }

    pub(super) fn document_command(
        &self,
        viewer: &Entity<Viewer>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab = &self.tabs[self.active_tab?];
        let document = tab.document.as_ref()?;
        let draft = self.document_commands.get(&document.id)?;
        if !viewer.read(cx).supports_document_command() {
            return None;
        }
        if let Some(panel) = self.comment_panel(document, viewer, cx) {
            return Some(panel);
        }
        let theme = cx.theme();
        let (border, muted, background) = (theme.border, theme.muted_foreground, theme.background);
        let destination = if let Some(parent) = &document.parent {
            let mut args = FluentArgs::new();
            args.set("conversation", parent.title.as_str());
            self.locale.format(
                if parent.archived {
                    "fuzukue-client-document-command-archived"
                } else {
                    "fuzukue-client-document-command-destination"
                },
                &args,
            )
        } else {
            self.locale
                .text("fuzukue-client-document-command-new")
                .into()
        };
        let thread = document
            .parent
            .as_ref()
            .map(|parent| &parent.thread_id)
            .or(draft.accepted.as_ref());
        let input = draft.input.clone();
        let label = self.locale.text("fuzukue-client-document-command");
        let has_request = !input.read(cx).value().trim().is_empty();
        let enabled = !draft.sending
            && !self.tab_busy
            && self.close_request.is_none()
            && viewer.read(cx).is_editable_text()
            && has_request;
        Some(
            v_flex()
                .w_full()
                .flex_shrink_0()
                .gap_1()
                .px_2()
                .py_1()
                .bg(background)
                .border_t_1()
                .border_color(border)
                .when(thread.is_some() || has_request, |panel| panel.child(
                    h_flex()
                        .gap_3()
                        .text_sm()
                        .text_color(muted)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(destination),
                        )
                        .children(thread.cloned().map(|thread| {
                            touch_button("document-command-conversation")
                                .label(
                                    self.locale
                                        .text("fuzukue-client-document-command-conversation"),
                                )
                                .ghost()
                                .disabled(self.tab_busy || self.close_request.is_some())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_conversation(thread.clone(), window, cx);
                                }))
                        })),
                ))
                .children(
                    draft
                        .error
                        .as_ref()
                        .map(|error| div().text_sm().child(error.clone())),
                )
                .child(
                    h_flex()
                        .items_end()
                        .gap_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .p_1()
                        .pl_2()
                        .children(self.comments_button(document, viewer, cx))
                        .children(self.questions_button(document, viewer, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .capture_action(cx.listener(
                                    move |this, action: &Enter, window, cx| {
                                        if composing(&input, window, cx) {
                                            cx.stop_propagation();
                                        } else if action.secondary && !action.shift {
                                            this.send_document_command(window, cx);
                                            cx.stop_propagation();
                                        }
                                    },
                                ))
                                .child(touch_textarea(&draft.input, label)),
                        )
                        .child(
                            touch_button("document-command-send")
                                .label(self.locale.text(if draft.sending {
                                    "fuzukue-client-document-command-sending"
                                } else {
                                    "fuzukue-client-document-command-send"
                                }))
                                .primary()
                                .disabled(!enabled)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.send_document_command(window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    fn send_document_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_busy || self.close_request.is_some() {
            return;
        }
        let Some(tab) = self.active_tab.map(|index| &self.tabs[index]) else {
            return;
        };
        let (Some(document), Some(viewer)) = (&tab.document, &tab.viewer) else {
            return;
        };
        let opening = tab.opening.clone();
        let document_id = document.id.clone();
        let draft = self
            .document_commands
            .get_mut(&document_id)
            .expect("document command");
        if draft.sending || composing(&draft.input, window, cx) {
            return;
        }
        let text = draft.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let post = match &draft.retry {
            Some(post) if post.text == text => post.clone(),
            _ => {
                let Some(edit) = viewer.read(cx).command_context(cx) else {
                    draft.error = Some(
                        self.locale
                            .text("fuzukue-client-document-command-no-text")
                            .into(),
                    );
                    cx.notify();
                    return;
                };
                if !edit.is_valid() {
                    draft.error = Some(
                        self.locale
                            .text("fuzukue-client-document-invalid-text")
                            .into(),
                    );
                    cx.notify();
                    return;
                }
                CommandPost {
                    id: format!("{:032x}", rand::random::<u128>()),
                    text,
                    route: parent_route(document),
                    edit,
                }
            }
        };
        draft.retry = Some(post.clone());
        draft.sending = true;
        draft.error = None;
        let address = self.address;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let response = wire::command(
                address,
                &Request::PostDocumentEdit {
                    document_id: document_id.clone(),
                    client_request_id: post.id,
                    route: post.route,
                    text: post.text.clone(),
                    edit: post.edit,
                },
            )
            .await;
            let mut thread = None;
            let mut refresh = false;
            let _ = view.update_in(cx, |this, window, cx| {
                let draft = this
                    .document_commands
                    .get_mut(&document_id)
                    .expect("posted document command");
                draft.sending = false;
                match response {
                    Ok(Response::Accepted { thread_id, .. }) => {
                        draft.retry = None;
                        draft.accepted = Some(thread_id.clone());
                        if draft.input.read(cx).value().as_ref() == post.text {
                            draft
                                .input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        thread = Some(thread_id);
                        refresh = true;
                    }
                    Ok(response @ Response::Error { .. }) => {
                        draft.retry = None;
                        refresh = true;
                        draft.error = Some(unexpected(response).to_string());
                    }
                    Ok(response) => draft.error = Some(unexpected(response).to_string()),
                    Err(error) => draft.error = Some(error.to_string()),
                }
                if let Some(thread) = thread.take() {
                    if this
                        .active_tab
                        .is_some_and(|index| this.tabs[index].opening == opening)
                    {
                        this.open_conversation(thread, window, cx);
                    }
                }
                cx.notify();
            });
            if refresh {
                if let Ok(Response::Document { document }) = wire::command(
                    address,
                    &Request::GetDocument {
                        document_id: document_id.clone(),
                    },
                )
                .await
                {
                    if document.id == document_id {
                        let _ = view.update(cx, |this, cx| {
                            for tab in &mut this.tabs {
                                if tab.opening.target
                                    == (EditorTabTarget::Document {
                                        document_id: document_id.clone(),
                                    })
                                {
                                    tab.document = Some(document.clone());
                                }
                            }
                            cx.notify();
                        });
                    }
                }
            }
        })
        .detach();
    }

    pub(super) fn proposal_controls(
        &self,
        index: usize,
        reference: &DocumentEditReference,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let review = self.edit_reviews.get(reference);
        let busy = review.is_some_and(|review| review.busy);
        let preview = review.and_then(|review| review.preview.as_ref());
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let reference = reference.clone();
        let mut controls = v_flex().gap_2().items_start();
        if let Some(notice) = review.and_then(|review| review.notice.as_ref()) {
            controls = controls.child(div().text_sm().text_color(muted).child(notice.clone()));
        }
        if let Some(preview) = preview {
            let unchanged =
                DocumentSnapshot::new(preview.text.clone()).revision == preview.current_revision;
            let blocked = self.document_has_local_changes(&reference.document_id, cx);
            controls = controls.child(
                v_flex()
                    .w_full()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .font_semibold()
                            .child(self.locale.text("fuzukue-client-edit-preview")),
                    )
                    .child(
                        div()
                            .id(format!("edit-preview-text-{index}"))
                            .w_full()
                            .max_h(px(200.))
                            .overflow_scroll()
                            .child(
                                div()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_sm()
                                    .child(preview.text.clone()),
                            ),
                    )
                    .when(!preview.conflicts.is_empty(), |panel| {
                        panel
                            .child(
                                div()
                                    .text_sm()
                                    .child(self.locale.text("fuzukue-client-edit-conflicts")),
                            )
                            .children(preview.conflicts.iter().enumerate().map(|(i, conflict)| {
                                let mut args = FluentArgs::new();
                                args.set("start", conflict.base_range.start as i64);
                                args.set("end", conflict.base_range.end as i64);
                                v_flex()
                                    .gap(crate::sizes::TARGET_GAP)
                                    .text_sm()
                                    .child(
                                        self.locale
                                            .format("fuzukue-client-edit-conflict-range", &args),
                                    )
                                    .child(
                                        div()
                                            .id(format!("edit-conflict-{index}-{i}"))
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .child(conflict.proposed_text.clone()),
                                    )
                            }))
                    })
                    .when(blocked || unchanged, |panel| {
                        panel.child(div().text_sm().child(self.locale.text(if blocked {
                            "fuzukue-client-edit-unsaved"
                        } else {
                            "fuzukue-client-edit-unchanged"
                        })))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                touch_button(format!("apply-document-edit-{index}"))
                                    .label(self.locale.text(if preview.conflicts.is_empty() {
                                        "fuzukue-client-edit-apply"
                                    } else {
                                        "fuzukue-client-edit-apply-partial"
                                    }))
                                    .primary()
                                    .disabled(busy || blocked || unchanged)
                                    .on_click(cx.listener({
                                        let reference = reference.clone();
                                        move |this, _, window, cx| {
                                            this.apply_document_edit(reference.clone(), window, cx)
                                        }
                                    })),
                            )
                            .child(
                                touch_button(format!("close-document-edit-{index}"))
                                    .label(self.locale.text("fuzukue-client-edit-close"))
                                    .ghost()
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.edit_reviews.remove(&reference);
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        } else {
            controls = controls.child(
                touch_button(format!("review-document-edit-{index}"))
                    .label(self.locale.text(if busy {
                        "fuzukue-client-edit-loading"
                    } else {
                        "fuzukue-client-edit-review"
                    }))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.preview_document_edit(reference.clone(), window, cx)
                    })),
            );
        }
        controls.into_any_element()
    }

    fn document_has_local_changes(&self, id: &str, cx: &Context<Self>) -> bool {
        self.tabs.iter().any(|tab| {
            matches!(&tab.opening.target, EditorTabTarget::Document { document_id } if document_id == id)
                && tab.viewer.as_ref().is_some_and(|viewer| {
                    let viewer = viewer.read(cx);
                    viewer.saving() || viewer.has_unsaved_changes(cx)
                })
        })
    }

    pub(super) fn preview_document_edit(
        &mut self,
        reference: DocumentEditReference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let review = self.edit_reviews.entry(reference.clone()).or_default();
        if review.busy {
            return;
        }
        *review = EditReview {
            busy: true,
            ..EditReview::default()
        };
        let address = self.address;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = fetch_preview(address, &reference).await;
            let _ = view.update(cx, |this, cx| {
                let review = this.edit_reviews.entry(reference).or_default();
                review.busy = false;
                match result {
                    Ok(preview) => review.preview = Some(preview),
                    Err(error) => review.notice = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_document_edit(
        &mut self,
        reference: DocumentEditReference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.document_has_local_changes(&reference.document_id, cx) {
            return;
        }
        let Some(review) = self
            .edit_reviews
            .get_mut(&reference)
            .filter(|review| !review.busy)
        else {
            return;
        };
        let Some(preview) = review.preview.take() else {
            return;
        };
        let expected = preview.current_revision;
        let text = preview.text;
        let revision = DocumentSnapshot::new(text.clone()).revision;
        if revision == expected {
            return;
        }
        review.busy = true;
        review.notice = None;
        let address = self.address;
        let locale = self.locale;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result =
                write_document(address, &reference.document_id, expected, text, locale).await;
            let _ = view.update(cx, |this, cx| {
                let review = this.edit_reviews.entry(reference).or_default();
                review.busy = false;
                review.notice = Some(match result {
                    Ok(DocumentWriteOutcome::Saved {
                        revision: saved,
                        concurrent_save,
                    }) if saved == revision => concurrent_save.map_or_else(
                        || locale.text("fuzukue-client-edit-applied").into(),
                        |notice| {
                            recovery_notice(
                                locale,
                                "fuzukue-client-document-concurrent-save",
                                notice,
                            )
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
                });
                cx.notify();
            });
        })
        .detach();
    }
}

fn parent_route(document: &Document) -> DocumentRoute {
    DocumentRoute::Parent {
        expected_parent: document.parent.as_ref().map_or(
            DocumentParentExpectation::Unassigned,
            |parent| DocumentParentExpectation::Thread {
                thread_id: parent.thread_id.clone(),
            },
        ),
    }
}

async fn fetch_preview(
    address: SocketAddr,
    reference: &DocumentEditReference,
) -> Result<DocumentEditPreview> {
    let document_id = &reference.document_id;
    let response = wire::command(
        address,
        &Request::GetDocumentEditProposal {
            document_id: document_id.clone(),
            client_request_id: reference.client_request_id.clone(),
        },
    )
    .await?;
    let (base, proposal) = match response {
        Response::DocumentEditProposal {
            document_id: id,
            edit,
            proposal,
        } if id == *document_id => {
            ensure!(
                edit.is_valid() && proposal.base_revision == edit.base.revision
                    && fuzukue_server_protocol::valid_document_text(&proposal.text),
                "Invalid document edit proposal"
            );
            (edit.base, proposal)
        }
        response => return Err(unexpected(response)),
    };
    match wire::command(
        address,
        &Request::PreviewDocumentEdit {
            document_id: document_id.clone(),
            base,
            proposal,
        },
    )
    .await?
    {
        Response::DocumentEditPreview {
            document_id: id,
            preview,
        } if id == *document_id && fuzukue_server_protocol::valid_document_text(&preview.text) =>
            Ok(preview),
        response => Err(unexpected(response)),
    }
}
