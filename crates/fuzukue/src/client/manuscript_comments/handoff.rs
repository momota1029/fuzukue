//! An editor review is short-lived. Only the confirmed question and the
//! desk's immutable pending request survive a disconnect or restart.
use super::*;
use crate::{
    document_content::DocumentFile,
    research::{self, Connection, Post},
    sizes::touch_button,
};
use fuzukue_server_protocol::{research_desk::ResearchAction, Response};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, ActiveTheme as _,
    },
    div, px, AnyElement, SvgRenderer,
};
use std::net::SocketAddr;

const CHANGED: &str = "research-manuscript-changed";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Review {
    address: SocketAddr,
    document: String,
    destination: String,
    pub(super) link: Link,
    files: Vec<(DocumentFile, String)>,
    pub(super) post: Post,
    pub(super) consent: bool,
}

impl Review {
    async fn verify(
        &self,
        locale: fuzukue_i18n::Locale,
        renderer: SvgRenderer,
    ) -> Result<(), &'static str> {
        let link = &self.link;
        let thread = link.thread();
        if link.confirmed {
            // A matching create receipt alone says nothing about subsequent
            // changes, archival, removal of sources or another accepted post.
            let get = ResearchAction::Get {
                question_id: link.draft.id.clone(),
                after: 0,
            };
            match research::transport::write(self.address, thread, get).await {
                Ok(Response::ResearchQuestion {
                    thread_id,
                    question,
                    events,
                    has_more: false,
                }) if thread_id == thread && link.unsent(&question) && events.is_empty() => {}
                Err(Connection::Unsupported) => return Err("research-unsupported"),
                Err(_) => return Err("research-disconnected"),
                _ => return Err("research-conflict"),
            }
        }
        let anchor = &link.draft.anchor;
        let selections = link
            .sources
            .iter()
            .cloned()
            .zip(
                anchor
                    .spans
                    .iter()
                    .map(|span| &anchor.source.text[span.bytes.clone()]),
            )
            .collect::<Vec<_>>();
        research::sources::check_manuscript(
            self.address,
            locale,
            renderer,
            thread,
            &self.files,
            &selections,
        )
        .await
    }
}

impl Comments {
    fn stop_handoff(&mut self, reason: &'static str) {
        self.sending = false;
        self.notice = Some(reason);
        if let Some(review) = &mut self.review {
            review.consent = !review.link.unsaved;
        }
    }
}

impl Client {
    fn current_handoff(
        &self,
        document: &str,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Review, &'static str> {
        if self.local_tab_active()
            || self.tab_busy
            || self.close_request.is_some()
            || window.has_marked_text(cx)
        {
            return Err(CHANGED);
        }
        if self.research.supported == Some(false) {
            return Err("research-unsupported");
        }
        let tab = self.active_tab.map(|i| &self.tabs[i]).ok_or(CHANGED)?;
        let doc = tab
            .document
            .as_ref()
            .filter(|d| d.id == document)
            .ok_or(CHANGED)?;
        let state = self
            .manuscript_comments
            .get(document)
            .filter(|s| s.open)
            .ok_or(CHANGED)?;
        let book = state
            .book
            .as_ref()
            .filter(|b| b.locator == doc.locator)
            .ok_or(CHANGED)?;
        let viewer = tab.viewer.as_ref().ok_or(CHANGED)?;
        if let Some(edit) = &state.editing {
            if composing(&edit.input, window, cx) {
                return Err(CHANGED);
            }
        }
        let source = viewer.read(cx);
        if source.saving()
            || source.rename_pending()
            || source
                .comment_manuscript(cx)
                .is_none_or(|m| m.is_composing())
        {
            return Err(CHANGED);
        }
        let link = if let Some(edit) = &state.editing {
            edit.link(source, cx).ok_or(CHANGED)?
        } else {
            let link = state
                .links()
                .iter()
                .find(|l| {
                    l.draft.id == key && l.confirmed && state.inspecting.as_deref() == Some(key)
                })
                .ok_or(CHANGED)?;
            let anchor = &link.draft.anchor;
            if link.attachment.is_some()
                || anchor.projection.is_none()
                || anchor.projection != source.comment_fingerprint(cx)
                || source.comment_position(anchor, cx) != Position::Current
                || source.has_unsaved_changes(cx) != link.unsaved
                || source
                    .comment_sources(anchor, link.thread(), cx)
                    .unwrap_or_default()
                    != link.sources
            {
                return Err(CHANGED);
            }
            if !Book::load(&client_state_dir(), self.address, &book.locator)
                .is_ok_and(|latest| latest.links.contains(link))
            {
                return Err("editor-comment-review-changed");
            }
            link.clone()
        };
        if link.draft.id != key || !self.threads.iter().any(|t| t.id == link.thread()) {
            return Err("editor-comment-unavailable");
        }
        if !link.fits() {
            return Err("research-size");
        }
        if !link.unsaved && link.sources.len() != link.draft.anchor.spans.len() {
            return Err("research-source-unavailable");
        }
        let files = source.comment_editions(&link.draft.anchor).ok_or(CHANGED)?;
        if files
            .first()
            .is_none_or(|(file, _)| file.id != document || file.locator != doc.locator)
        {
            return Err(CHANGED);
        }
        let post = link.post();
        let linked = self.research.linked(link.thread(), key);
        if linked.pending.is_some_and(|p| p != &post)
            || linked.question.is_some_and(|q| !link.unsent(q))
        {
            return Err("research-conflict");
        }
        Ok(Review {
            address: self.address,
            document: document.into(),
            destination: self.research_destination(link.thread()),
            consent: !link.unsaved,
            files,
            link,
            post,
        })
    }

    pub(super) fn ask_button(
        &self,
        document: &Document,
        key: &str,
        retry: bool,
        disabled: bool,
        cx: &Context<Self>,
    ) -> Button {
        let document = document.id.clone();
        let key = key.to_owned();
        touch_button("question-ask")
            .outline()
            .label(self.locale.text(if retry {
                "research-retry"
            } else {
                "research-manuscript-ask"
            }))
            .disabled(
                disabled
                    || self.research.supported == Some(false)
                    || self.tab_busy
                    || self.close_request.is_some(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if window.has_marked_text(cx)
                    || this
                        .manuscript_comments
                        .get(&document)
                        .is_none_or(|s| s.sending || s.review.is_some())
                {
                    return;
                }
                let result = this.current_handoff(&document, &key, window, cx);
                let state = this.manuscript_comments.get_mut(&document).unwrap();
                match result {
                    Ok(review) => {
                        state.notice = None;
                        state.review = Some(review);
                        // The input stays alive for Back. Don't leave a hidden
                        // textarea receiving keystrokes during the review.
                        if let Some(Ok(viewer)) = this.active_document() {
                            if let Some(focus) = viewer.read(cx).tab_focus(cx) {
                                focus.focus(window, cx);
                            }
                        }
                    }
                    Err(reason) => state.notice = Some(reason),
                }
                cx.notify();
            }))
    }

    pub(super) fn handoff_preview(
        &self,
        review: &Review,
        state: &Comments,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let back = review.document.clone();
        let consent = review.clone();
        let send = review.clone();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .font_semibold()
                    .whitespace_normal()
                    .child(l.text("research-manuscript-preview")),
            )
            .child(div().whitespace_normal().child(format!(
                "{} · {}",
                l.text("research-chat"),
                review.destination
            )))
            .child(self.identity_button("handoff",review.link.thread(),cx))
            .children(self.identity_label("handoff",review.link.thread(),cx))
            .child(
                div()
                    .id("question-payload")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .p_2()
                    .rounded_md()
                    .bg(cx.theme().muted)
                    .line_height(px(21.))
                    .whitespace_normal()
                    .child(review.post.text.clone()),
            )
            .child(div().text_color(muted).whitespace_normal().child(l.text(
                if review.link.unsaved {
                    "research-manuscript-unsaved"
                } else {
                    "research-manuscript-saved"
                },
            )))
            .when(review.link.unsaved, |panel| {
                panel.child(
                    h_flex().child(
                        touch_button("question-consent")
                            .outline()
                            .label(l.text(if review.consent {
                                "research-manuscript-consented"
                            } else {
                                "research-manuscript-consent"
                            }))
                            .disabled(state.sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if window.has_marked_text(cx) {
                                    return;
                                }
                                if let Some(current) = this
                                    .manuscript_comments
                                    .get_mut(&consent.document)
                                    .filter(|s| !s.sending)
                                    .and_then(|s| s.review.as_mut())
                                    .filter(|r| **r == consent)
                                {
                                    current.consent = !current.consent;
                                    cx.notify();
                                }
                            })),
                    ),
                )
            })
            .children(
                state
                    .notice
                    .map(|key| div().whitespace_normal().child(l.text(key))),
            )
            .child(
                h_flex()
                    .justify_end()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        touch_button("question-review-back")
                            .ghost()
                            .label(l.text("research-back"))
                            .disabled(state.sending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if window.has_marked_text(cx) {
                                    return;
                                }
                                if let Some(state) = this
                                    .manuscript_comments
                                    .get_mut(&back)
                                    .filter(|s| !s.sending)
                                {
                                    state.review = None;
                                    state.notice = None;
                                    if let Some(edit) = &state.editing {
                                        edit.input.read(cx).focus_handle(cx).focus(window, cx);
                                    }
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        touch_button("question-send")
                            .primary()
                            .label(l.text(if state.sending {
                                "research-source-checking"
                            } else {
                                "research-manuscript-send"
                            }))
                            .disabled(state.sending || !review.consent)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if !send.consent
                                    || window.has_marked_text(cx)
                                    || this.manuscript_comments.get(&send.document).is_none_or(
                                        |s| s.sending || s.review.as_ref() != Some(&send),
                                    )
                                {
                                    return;
                                }
                                this.check_handoff(send.clone(), window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    // Recheck the frozen preview on both sides of asynchronous source reads.
    // A user can continue typing in the manuscript or switch tabs at any time.
    fn matches_handoff(
        &self,
        review: &Review,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let mut current =
            self.current_handoff(&review.document, &review.link.draft.id, window, cx)?;
        current.consent = review.consent;
        if review.consent && &current == review {
            Ok(())
        } else {
            Err(CHANGED)
        }
    }

    pub(super) fn check_handoff(
        &mut self,
        review: Review,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = &review.document;
        let result = self.matches_handoff(&review, window, cx);
        let Some(state) = self.manuscript_comments.get_mut(id) else {
            return;
        };
        if let Err(reason) = result {
            state.stop_handoff(reason);
            self.refresh_after_pin(review.link.thread().into(), cx);
            self.report_tab_drafts();
            cx.notify();
            return;
        }
        state.sending = true;
        state.notice = None;
        self.report_tab_drafts();
        cx.notify();
        let locale = self.locale;
        let renderer = cx.svg_renderer();
        cx.spawn_in(window, async move |client, cx| {
            let verified = review.verify(locale, renderer).await;
            let _ = client.update_in(cx, |this, window, cx| {
                let document = review.document.clone();
                let key = review.link.draft.id.clone();
                let thread = review.link.thread().to_owned();
                if this.address != review.address
                    || !this
                        .manuscript_comments
                        .get(&document)
                        .is_some_and(|s| s.sending)
                {
                    return;
                }
                let ready = verified.and_then(|()| this.matches_handoff(&review, window, cx));
                if ready.is_ok() && !review.link.confirmed {
                    this.manuscript_comments.get_mut(&document).unwrap().sending = false;
                    this.pin_question(&document, &key, false, Some(review), window, cx);
                    return;
                }
                let result = ready.and_then(|()| {
                    this.post_question(&thread, &key, &review.post, Some(document.clone()), cx)
                });
                let state = this.manuscript_comments.get_mut(&document).unwrap();
                if let Err(reason) = result {
                    state.stop_handoff(reason);
                    this.refresh_after_pin(thread, cx);
                    this.report_tab_drafts();
                } else {
                    state.review = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn finish_manuscript_post(
        &mut self,
        document: &str,
        thread: &str,
        key: &str,
        error: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = self.manuscript_comments.get_mut(document).filter(|s| {
            s.links()
                .iter()
                .any(|l| l.thread() == thread && l.draft.id == key)
        }) {
            state.sending = false;
            state.notice = error;
        }
        self.report_tab_drafts();
        cx.notify();
    }
}
