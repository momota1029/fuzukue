mod desk;
mod handoff;
mod inspector;
mod model;
mod panel;

use fuzukue_server_protocol::{Document, EditorTabTarget};
use gpui_kit::{
    component::input::TextareaState, prelude::*, Context, Entity, Focusable as _, Window,
};
use std::{cell::RefCell, collections::HashMap};

use crate::{client_state_dir, composing, rich_document::Viewer, wire, Client};
pub(crate) use model::{Anchor, Position, Span};
use model::{Batch, Book, Change, Draft, Link};

pub(crate) struct StartComment(pub Anchor);
pub(crate) struct InspectQuestion(pub usize);

struct Editor {
    draft: Draft,
    input: Entity<TextareaState>,
}

impl Editor {
    fn link(&self, source: &Viewer, cx: &gpui_kit::App) -> Option<Link> {
        let mut draft = self.draft.clone();
        let thread = draft.thread.as_deref()?;
        draft.note = self.input.read(cx).value().to_string();
        if draft.note.trim().is_empty()
            || source.comment_position(&draft.anchor, cx) != Position::Current
            || draft.anchor.projection.is_none()
            || draft.anchor.projection != source.comment_fingerprint(cx)
        {
            return None;
        }
        Some(Link {
            unsaved: source.has_unsaved_changes(cx),
            sources: source
                .comment_sources(&draft.anchor, thread, cx)
                .unwrap_or_default(),
            draft,
            confirmed: false,
            attachment: None,
        })
    }
}

#[derive(Default)]
struct Positions {
    revision: Option<(gpui_kit::EntityId, usize)>,
    by_id: HashMap<String, Position>,
    fingerprint: Option<String>,
}

pub(super) struct Comments {
    positions: RefCell<Positions>,
    book: Option<Book>,
    // Only affects future selections. Existing drafts own their destinations.
    origin: Option<String>,
    open: bool,
    editing: Option<Editor>,
    review: Option<handoff::Review>,
    choosing: bool,
    inspecting: Option<String>,
    pub(super) sending: bool,
    notice: Option<&'static str>,
}

impl Comments {
    pub(super) fn editing(&self) -> bool {
        self.editing.is_some()
    }

    // Moving a selection, scrolling or typing in a comment must not search
    // the manuscript again. Only a new projection, edit or changed anchor can
    // invalidate these results. Recheck independently at jump and send time.
    fn positions(&self, viewer: &Viewer) -> std::cell::RefMut<'_, Positions> {
        let mut cache = self.positions.borrow_mut();
        let revision = viewer.comment_revision();
        if cache.revision != revision {
            *cache = Positions {
                revision,
                ..Default::default()
            };
        }
        cache
    }

    fn fingerprint(&self, viewer: &Viewer, cx: &gpui_kit::App) -> Option<String> {
        let mut cache = self.positions(viewer);
        if cache.fingerprint.is_none() {
            cache.fingerprint = viewer.comment_fingerprint(cx);
        }
        cache.fingerprint.clone()
    }

    fn position(&self, viewer: &Viewer, draft: &Draft, cx: &gpui_kit::App) -> Position {
        self.positions(viewer)
            .by_id
            .entry(draft.id.clone())
            .or_insert_with(|| viewer.comment_position(&draft.anchor, cx))
            .clone()
    }

    fn pinned_position(
        &self,
        viewer: &Viewer,
        id: &str,
        anchor: &Anchor,
        cx: &gpui_kit::App,
    ) -> Position {
        let Some(fingerprint) = self.fingerprint(viewer, cx) else {
            return Position::Missing;
        };
        let position = self
            .positions(viewer)
            .by_id
            .entry(id.to_owned())
            .or_insert_with(|| viewer.comment_position(anchor, cx))
            .clone();
        anchor.pinned(position, &fingerprint)
    }

    fn save(&mut self, change: Change) -> bool {
        self.positions.get_mut().by_id.clear();
        let saved = self
            .book
            .as_mut()
            .is_some_and(|book| book.change(&client_state_dir(), change).is_ok());
        self.notice = (!saved).then_some("editor-comment-store-error");
        saved
    }
}

impl Client {
    pub(super) fn init_comments(
        &mut self,
        document: &Document,
        viewer: &Entity<Viewer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !viewer.read(cx).is_tex() {
            return;
        }
        let id = document.id.clone();
        self.manuscript_comments.insert(
            id.clone(),
            Comments {
                positions: Default::default(),
                book: Book::load(&client_state_dir(), self.address, &document.locator).ok(),
                origin: document.parent.as_ref().map(|p| p.thread_id.clone()),
                open: false,
                editing: None,
                review: None,
                choosing: false,
                inspecting: None,
                sending: false,
                notice: None,
            },
        );
        self.observe_question_marks(&id, viewer, window, cx);
        cx.subscribe_in(
            viewer,
            window,
            move |this, view, event: &StartComment, window, cx| {
                if this.active_document().and_then(Result::ok).as_ref() != Some(&view) {
                    return;
                }
                let Some(state) = this.manuscript_comments.get(&id) else {
                    return;
                };
                this.edit_comment(
                    &id,
                    Draft {
                        id: format!("{:032x}", rand::random::<u128>()),
                        thread: state.origin.clone(),
                        anchor: event.0.clone(),
                        note: String::new(),
                    },
                    window,
                    cx,
                );
            },
        )
        .detach();
    }

    pub(super) fn comment_origin(&mut self, document_id: &str, source: &EditorTabTarget) {
        if let EditorTabTarget::Conversation { thread_id } = source {
            if let Some(state) = self.manuscript_comments.get_mut(document_id) {
                state.origin = Some(thread_id.clone());
            }
        }
    }

    fn edit_comment(
        &mut self,
        id: &str,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.manuscript_comments.get_mut(id) else {
            return;
        };
        if state.sending || state.review.is_some() || window.has_marked_text(cx) {
            return;
        }
        state.open = true;
        state.inspecting = None;
        state.choosing = false;
        if let Some(edit) = &state.editing {
            edit.input.read(cx).focus_handle(cx).focus(window, cx);
        } else if state.book.is_some() {
            let label = self.locale.text("editor-comment-placeholder");
            let input = cx.new(|cx| {
                let mut input = TextareaState::new(window, cx)
                    .auto_grow(2, 4)
                    .placeholder(label);
                input.set_value(draft.note.clone(), window, cx);
                input
            });
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input.read(cx).focus_handle(cx).focus(window, cx);
            state.editing = Some(Editor { draft, input });
            state.notice = None;
            self.load_threads(None, window, cx);
        }
        self.report_tab_drafts();
        cx.notify();
    }

    fn finish_comment(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab.map(|i| &self.tabs[i]) else {
            return;
        };
        let Some(state) = tab
            .document
            .as_ref()
            .and_then(|d| self.manuscript_comments.get_mut(&d.id))
        else {
            return;
        };
        let Some(edit) = &state.editing else { return };
        if state.review.is_some() || composing(&edit.input, window, cx) {
            return;
        }
        if save {
            let mut draft = edit.draft.clone();
            draft.note = edit.input.read(cx).value().to_string();
            if draft.note.trim().is_empty() || !state.save(Change::Save(draft)) {
                cx.notify();
                return;
            }
        }
        // Cancelling an edited attachment restores the original draft.
        state.positions.get_mut().by_id.clear();
        state.editing = None;
        state.open = save || state.book.as_ref().is_some_and(|b| !b.entries.is_empty());
        if let Some(focus) = tab.viewer.as_ref().and_then(|v| v.read(cx).tab_focus(cx)) {
            focus.focus(window, cx);
        }
        self.report_tab_drafts();
        cx.notify();
    }

    fn send_comments(
        &mut self,
        id: &str,
        thread: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tab_busy
            || self.close_request.is_some()
            || window.has_marked_text(cx)
            || !self.threads.iter().any(|t| t.id == thread)
        {
            return;
        }
        let Some(tab) = self.active_tab.map(|i| &self.tabs[i]) else {
            return;
        };
        let (Some(document), Some(viewer)) = (&tab.document, &tab.viewer) else {
            return;
        };
        let viewer = viewer.read(cx);
        if document.id != id || viewer.comment_manuscript(cx).is_none() || viewer.rename_pending() {
            return;
        }
        let Some(state) = self.manuscript_comments.get_mut(id) else {
            return;
        };
        let Some(book) = &state.book else { return };
        if !state.open
            || state.sending
            || state.editing()
            || state.review.is_some()
            || state.choosing
            || book.locator != document.locator
        {
            return;
        }
        // Another window may have edited or deleted a reviewed note.
        if !book.review_matches(&client_state_dir(), self.address, thread) {
            state.notice = Some("editor-comment-review-changed");
            cx.notify();
            return;
        }
        let Some(batch) = Batch::new(book, thread, self.locale, |anchor| {
            viewer.comment_position(anchor, cx)
        }) else {
            return;
        };
        state.sending = true;
        state.notice = None;
        self.report_tab_drafts();
        cx.notify();
        let address = self.address;
        let id = id.to_owned();
        cx.spawn(async move |client, cx| {
            let result = wire::command(address, &batch.request).await;
            let _ = client.update(cx, |this, cx| {
                let Some(state) = this.manuscript_comments.get_mut(&id) else {
                    return;
                };
                state.sending = false;
                state.notice = Some(if !result.as_ref().is_ok_and(|r| batch.accepted(r)) {
                    "editor-comment-failed"
                } else if state.save(Change::Delivered(batch.entries)) {
                    "editor-comment-sent"
                } else {
                    "editor-comment-sent-error"
                });
                this.report_tab_drafts();
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Comments {
    pub(super) fn shot_preview(&self) -> Option<(&str, bool)> {
        self.review
            .as_ref()
            .map(|r| (r.post.text.as_str(), r.consent))
    }

    pub(super) fn shot_link(&self) -> Option<(String, String, bool, String)> {
        let link = self.links().last()?;
        Some((
            link.thread().to_owned(),
            link.draft.id.clone(),
            link.confirmed,
            link.draft.anchor.quote(),
        ))
    }

    pub(super) fn shot_input(&self) -> Option<Entity<TextareaState>> {
        Some(self.editing.as_ref()?.input.clone())
    }

    pub(super) fn shot_notice(&self) -> Option<&'static str> {
        self.notice
    }
}
