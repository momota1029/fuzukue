//! Editing belongs to the server's file, reading belongs to a particular tab.
//! Only Desk ticks the active buffer. A parked edit keeps its original base
//! revision, so a concurrent server edit still takes the normal merge path.
use super::*;
use std::mem::take;

struct Buffer {
    source: Input,
    base: String,
    revision: String,
    previous: Option<String>,
    comments: view::Comments,
    owner: usize,
    dirty: bool,
}

struct Reading {
    paper: Entity<paper::Paper>,
    nav: view::Navigator,
    panes: view::Panes,
    page: usize,
    pages: usize,
    sheet: (f32, f32),
    inbox: String,
    selection: std::ops::Range<usize>,
    reversed: bool,
    edition: ropey::Rope,
    chatting: bool,
}

#[derive(Default)]
pub(super) struct LiveTabs {
    buffers: HashMap<String, Buffer>,
    views: HashMap<(usize, String), Reading>,
    pub(super) waiting: Option<(String, usize)>,
}

impl Desk {
    pub(super) fn live_tab(&self) -> bool {
        !self.file.is_empty()
            && !is_dialogue(&self.file)
            && self.article.is_none()
            && !self.known.source.is_empty()
            && !self.tex.reviewing()
    }

    pub(super) fn can_leave_tab(&mut self, cx: &mut Cx) -> bool {
        if !self.live_tab() {
            return self.can_close(cx);
        }
        if self.busy()
            || self.card_dirty(cx)
            || !self.conflicts.is_empty()
            || self.app_dirty(cx).is_some()
            || self.app_event.is_some()
            || self.vm.is_none()
            || self.reading_pending(cx)
            || self.submission.is_some()
        {
            self.status = tr!("v3-pending-changes").into();
            cx.notify();
            return false;
        }
        true
    }
    pub(super) fn tab_source(&self, file: &str) -> Option<&Input> {
        if file == self.file {
            Some(&self.source)
        } else {
            self.live.buffers.get(file).map(|b| &b.source)
        }
    }
    pub(super) fn parked_edit(&self, file: &str, cx: &Cx) -> bool {
        self.live
            .buffers
            .get(file)
            .is_some_and(|b| b.dirty || b.comments.pending(cx))
    }

    pub(super) fn unsaved_tab(&self, cx: &gpui_kit::App) -> Option<(String, usize)> {
        self.live
            .buffers
            .iter()
            .find(|(_, b)| b.dirty || b.comments.pending(cx))
            .map(|(file, b)| (file.clone(), b.owner))
    }

    pub(super) fn forget_tab(&mut self, app: &str, file: &str) {
        if let Some(i) = self.apps.iter().position(|a| a.key == app) {
            self.live.views.remove(&(i, file.to_owned()));
        }
        if !self.live.views.keys().any(|(_, name)| name == file) {
            self.live.buffers.remove(file);
        }
    }

    // Move the view before Desk resets per-request state. Do not keep the
    // server connection, VM, renderer, or asynchronous jobs in a hidden tab.
    pub(super) fn park_tab(&mut self, cx: &mut Cx) {
        self.math_review = None;
        self.release_reference(cx);
        if !self.live_tab() {
            self.navigator.clear_document();
            return;
        }
        let dirty = self.dirty(cx);
        let reading = Reading {
            paper: self.paper.clone(),
            nav: self.navigator.take_view(),
            panes: self.panes,
            page: self.page,
            pages: self.pages,
            sheet: self.sheet,
            inbox: self.inbox.clone(),
            chatting: self.chatting,
            selection: self.source.read(cx).selected_range(),
            reversed: self.source.read(cx).is_selection_reversed(),
            edition: self.source.read(cx).text().clone(),
        };
        self.live
            .views
            .insert((self.active, self.file.clone()), reading);
        self.live.buffers.insert(
            self.file.clone(),
            Buffer {
                source: self.source.clone(),
                dirty,
                owner: self.active,
                base: take(&mut self.base),
                revision: take(&mut self.known.source),
                previous: self.previous_source.take(),
                comments: take(&mut self.comments),
            },
        );
    }

    pub(super) fn mount_tab(&mut self, w: &mut Window, cx: &mut Cx) {
        let buffer = self.live.buffers.remove(&self.file);
        let view = self.live.views.remove(&(self.active, self.file.clone()));
        if let Some(b) = buffer {
            self.source = b.source;
            self.known.source = b.revision;
            self.base = b.base;
            self.previous_source = b.previous;
            self.comments = b.comments;
            self.comments.switch_target(b.owner, self.active);
            if let Some((home, _)) = &self.recall {
                self.comments.bind_document(
                    &self.config.profile,
                    home,
                    &self.file,
                    &self.room_key(),
                    false,
                );
            }
            self.redraw = true;
        } else {
            self.source = Self::new_source(w, cx);
        }
        self.language = language::Support::new(&self.source, cx);
        if let Some(r) = view.filter(|_| !self.known.source.is_empty()) {
            self.paper = r.paper;
            self.page = r.page;
            self.pages = r.pages;
            self.sheet = r.sheet;
            self.panes = r.panes;
            self.inbox = r.inbox;
            self.chatting = r.chatting;
            self.navigator.restore_view(r.nav);
            if ropey::extra::esoterica::ropes_are_instances(&r.edition, self.source.read(cx).text())
            {
                self.source.update(cx, |editor, cx| {
                    editor.set_selected_range_with_direction(r.selection, r.reversed, cx)
                });
            }
        } else {
            self.paper = Self::new_paper(&self.source, w, cx);
        }
    }
}
