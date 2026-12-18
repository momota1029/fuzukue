use super::*;
use crate::research::{self, Connection};
use fuzukue_server_protocol::Response;

impl Comments {
    pub(super) fn links(&self) -> &[Link] {
        self.book.as_ref().map_or(&[], |book| &book.links)
    }

    fn mark_offsets(&self, viewer: &Viewer, cx: &gpui_kit::App) -> Vec<usize> {
        let Some(fingerprint) = self.fingerprint(viewer, cx) else {
            return Vec::new();
        };
        let mut offsets = self
            .links()
            .iter()
            .filter(|l| l.anchor().projection.as_deref() == Some(&fingerprint))
            .filter(|l| {
                self.pinned_position(viewer, &l.draft.id, l.anchor(), cx) == Position::Current
            })
            .map(|l| l.anchor().source.range.start)
            .collect::<Vec<_>>();
        offsets.sort_unstable();
        offsets.dedup();
        offsets
    }

    fn update_marks(&self, viewer: &Entity<Viewer>, cx: &mut gpui_kit::App) {
        let viewer = viewer.read(cx);
        let Some(input) = viewer.manuscript_input().cloned() else {
            return;
        };
        let offsets = self.mark_offsets(viewer, cx);
        input.update(cx, |view, cx| view.set_margin_offsets(offsets, cx));
    }
}

impl Client {
    pub(super) fn observe_question_marks(
        &mut self,
        document: &str,
        viewer: &Entity<Viewer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = document.to_owned();
        let mut seen = None;
        cx.observe(viewer, move |this, entity, cx| {
            let Some(state) = this.manuscript_comments.get(&id) else {
                return;
            };
            let viewer = entity.read(cx);
            let revision = viewer
                .comment_revision()
                .filter(|_| viewer.comment_manuscript(cx).is_some());
            if seen != revision && !state.links().is_empty() {
                seen = revision;
                // Read the mapped projection after SudaRe has committed the edit.
                state.update_marks(&entity, cx);
            }
        })
        .detach();
        let id = document.to_owned();
        cx.subscribe_in(
            viewer,
            window,
            move |this, viewer, event: &InspectQuestion, window, cx| {
                if this.local_tab_active()
                    || this.active_document().and_then(Result::ok).as_ref() != Some(&viewer)
                {
                    return;
                }
                let Some(state) = this.manuscript_comments.get(&id) else {
                    return;
                };
                let Some(link) = state.links().iter().find(|l| {
                    l.anchor().source.range.start == event.0
                        && state.pinned_position(viewer.read(cx), &l.draft.id, l.anchor(), cx)
                            == Position::Current
                }) else {
                    return;
                };
                this.inspect_question(&id, &link.draft.id.clone(), window, cx);
            },
        )
        .detach();
    }

    pub(super) fn inspect_question(
        &mut self,
        document: &str,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_marked_text(cx) {
            return;
        }
        let Some(state) = self.manuscript_comments.get_mut(document) else {
            return;
        };
        if state.editing() || state.sending {
            return;
        }
        let Some(link) = state.links().iter().find(|l| l.draft.id == key) else {
            return;
        };
        let thread = link.thread().to_owned();
        state.open = true;
        state.choosing = false;
        state.inspecting = Some(key.to_owned());
        state.notice = None;
        self.remember_question(&thread, key, None, Some(document.to_owned()));
        self.refresh_linked_questions(thread, cx);
        cx.notify();
    }

    pub(super) fn attach_question(
        &mut self,
        document: &str,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.local_tab_active() || window.has_marked_text(cx) {
            return;
        }
        let Some(viewer) = self.active_document().and_then(Result::ok) else {
            return;
        };
        let Some(state) = self.manuscript_comments.get_mut(document) else {
            return;
        };
        if state.sending
            || viewer.read(cx).rename_pending()
            || self
                .active_tab
                .and_then(|i| self.tabs[i].document.as_ref())
                .is_none_or(|d| {
                    d.id != document || state.book.as_ref().is_none_or(|b| b.locator != d.locator)
                })
        {
            return;
        }
        let Some(anchor) = viewer.read(cx).comment_selection(cx) else {
            return;
        };
        if let Some(link) = state.links().iter().find(|l| l.draft.id == key).cloned() {
            let thread = link.thread().to_owned();
            if state.save(Change::Attach(link, anchor)) {
                state.update_marks(&viewer, cx);
                self.remember_question(&thread, key, None, Some(document.to_owned()));
            }
        } else if let Some(editor) = state.editing.as_mut().filter(|e| e.draft.id == key) {
            if composing(&editor.input, window, cx) {
                return;
            }
            editor.draft.anchor = anchor;
            state.positions.get_mut().by_id.clear();
        }
        cx.notify();
    }

    pub(super) fn pin_question(
        &mut self,
        document: &str,
        key: &str,
        retry: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.local_tab_active()
            || self.tab_busy
            || self.close_request.is_some()
            || window.has_marked_text(cx)
        {
            return;
        }
        let Some(viewer) = self.active_document().and_then(Result::ok) else {
            return;
        };
        let Some(doc) = self
            .active_tab
            .and_then(|i| self.tabs[i].document.as_ref())
            .filter(|d| d.id == document)
        else {
            return;
        };
        let Some(state) = self.manuscript_comments.get_mut(document) else {
            return;
        };
        let Some(book) = &state.book else { return };
        if !state.open
            || state.sending
            || book.locator != doc.locator
            || viewer.read(cx).rename_pending()
            || viewer
                .read(cx)
                .comment_manuscript(cx)
                .is_none_or(|m| m.is_composing())
        {
            return;
        }

        let link = if retry {
            let Some(link) = state
                .links()
                .iter()
                .find(|l| l.draft.id == key && !l.confirmed)
                .cloned()
            else {
                return;
            };
            if state.editing() || state.inspecting.as_deref() != Some(key) {
                return;
            }
            if !Book::load(&client_state_dir(), self.address, &doc.locator)
                .is_ok_and(|latest| latest.links.contains(&link))
            {
                state.notice = Some("editor-comment-review-changed");
                cx.notify();
                return;
            }
            link
        } else {
            let Some(editor) = state.editing.as_ref().filter(|e| e.draft.id == key) else {
                return;
            };
            if composing(&editor.input, window, cx) {
                return;
            }
            let mut draft = editor.draft.clone();
            let Some(thread) = &draft.thread else { return };
            draft.note = editor.input.read(cx).value().to_string();
            let source = viewer.read(cx);
            if draft.note.trim().is_empty()
                || source.comment_position(&draft.anchor, cx) != Position::Current
                || draft.anchor.projection != source.comment_fingerprint(cx)
            {
                return;
            }
            Link {
                unsaved: source.has_unsaved_changes(cx),
                sources: source
                    .comment_sources(&draft.anchor, thread, cx)
                    .unwrap_or_default(),
                draft,
                confirmed: false,
                attachment: None,
            }
        };
        if (!retry && self.research.supported == Some(false))
            || !self.threads.iter().any(|t| t.id == link.thread())
        {
            return;
        }
        if !link.fits() {
            state.notice = Some("research-size");
            cx.notify();
            return;
        }
        if !retry {
            if !state.save(Change::Stage(link.clone())) {
                cx.notify();
                return;
            }
            state.editing = None;
            state.inspecting = Some(key.to_owned());
            state.update_marks(&viewer, cx);
            if let Some(focus) = viewer.read(cx).tab_focus(cx) {
                focus.focus(window, cx);
            }
        }
        state.sending = true;
        state.notice = None;
        self.remember_question(link.thread(), key, None, Some(document.to_owned()));
        self.report_tab_drafts();
        cx.notify();

        let address = self.address;
        let id = document.to_owned();
        cx.spawn(async move |client, cx| {
            let result = research::transport::write(address, link.thread(), link.action()).await;
            let _ = client.update(cx, |this, cx| {
                if this.address != address {
                    return;
                }
                let Some(state) = this.manuscript_comments.get_mut(&id) else {
                    return;
                };
                if !state.links().contains(&link) {
                    return;
                }
                state.sending = false;
                let thread = link.thread().to_owned();
                if result.as_ref().is_ok_and(|r| link.accepted(r)) {
                    state.save(Change::Confirm(link));
                } else {
                    let rejected = match result {
                        Err(Connection::Unsupported) => {
                            this.research.supported = Some(false);
                            Some("research-unsupported")
                        }
                        Ok(Response::Error { code, .. })
                            if matches!(
                                code.as_str(),
                                "busy" | "not_found" | "invalid_request"
                            ) =>
                        {
                            Some("research-rejected")
                        }
                        _ => None,
                    };
                    // Only the first, definitely rejected attempt may return to
                    // batch drafts. A missing earlier receipt stays frozen.
                    if let Some(reason) = rejected.filter(|_| !retry) {
                        if state.save(Change::Restore(link)) {
                            state.inspecting = None;
                            state.notice = Some(reason);
                            state.update_marks(&viewer, cx);
                        }
                    } else {
                        state.notice = Some(rejected.unwrap_or("research-save-unknown"));
                    }
                }
                this.refresh_after_pin(thread, cx);
                this.report_tab_drafts();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Client {
    // Only called for a matching, explicitly requested tab activation. The
    // projection may arrive later than the tab. Never search by quote.
    pub(crate) fn reveal_question_when_ready(
        &mut self,
        document: &str,
        thread: &str,
        question: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = self.active_document().and_then(Result::ok) else {
            return;
        };
        let Some(tab) = self
            .active_tab
            .and_then(|i| self.tabs[i].document.as_ref())
            .filter(|d| d.id == document)
        else {
            return;
        };
        let Some(state) = self.manuscript_comments.get(document).filter(|s| {
            s.book
                .as_ref()
                .is_some_and(|book| book.locator == tab.locator)
        }) else {
            return;
        };
        if state.editing() || state.sending {
            return;
        }
        let Some(link) = state
            .links()
            .iter()
            .find(|l| l.thread() == thread && l.draft.id == question)
        else {
            self.creation_notice = Some(self.locale.text("editor-comment-missing").into());
            return;
        };
        let anchor = link.anchor().clone();
        let document = document.to_owned();
        let question = question.to_owned();
        let reveal = move |this: &mut Self,
                           viewer: Entity<Viewer>,
                           window: &mut Window,
                           cx: &mut Context<Self>| {
            if this.local_tab_active()
                || this.active_document().and_then(Result::ok).as_ref() != Some(&viewer)
                || window.has_marked_text(cx)
                || this.close_request.is_some()
            {
                this.research.reveal = None;
                return;
            }
            if viewer.read(cx).comment_manuscript(cx).is_none() {
                return;
            }
            this.research.reveal = None;
            this.inspect_question(&document, &question, window, cx);
            viewer.update(cx, |v, cx| v.jump_to_question(&anchor, window, cx));
        };
        viewer.update(cx, |v, cx| v.prepare_question(window, cx));
        if viewer.read(cx).comment_manuscript(cx).is_some() {
            reveal(self, viewer, window, cx);
        } else {
            self.research.reveal = Some(cx.observe_in(&viewer, window, reveal));
        }
    }
}
