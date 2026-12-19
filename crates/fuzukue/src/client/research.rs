mod local;
mod take_break;
mod overview;
mod notebook;
mod pins;
mod layout;
mod plan;
use layout::{Card, Change};
pub(crate) mod recent;
pub(crate) use pins::Resource;
mod model;
mod resume;
pub(crate) mod sources;
#[cfg(test)]
mod tests;
pub(super) mod transport;
mod view;
pub(crate) use view::Drag as DeskDrag;

use crate::{client_state_dir, composing, Client, RightArea};
use fuzukue_server_protocol::{
    research_desk::{QuestionContent, ResearchAction, ResearchQuestion, MAX_SAVE_BYTES},
    Request, Response,
};
use gpui_kit::{
    component::input::{InputEvent, TextareaState},
    AppContext as _, Context, Entity, Focusable as _, Subscription, Task, Window,
};
use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

use local::{Draft, Local, Storage};
pub(super) use model::Connection;
use model::Entry;
pub(crate) use model::Post;

#[derive(Default)]
pub(super) struct Desk {
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) sheet: Option<gpui_kit::WeakEntity<sources::Sheet>>,
    resume: resume::Resume,
    pins: pins::Pins,
    plan: Option<plan::Session>,
    breaks: take_break::Space,
    home_scroll: gpui_kit::ScrollHandle,
    // A view preference for single-column desks. It never filters chat activity.
    compact_group: Option<String>,
    history: recent::History,
    questions: bool,
    overview: overview::Overview,
    identity: Option<(String, String)>,
    notebook: notebook::Notebook,
    pub reveal: Option<Subscription>,
    pub active: bool,
    // Hint from the conversation picker. Every actual save renegotiates.
    pub supported: Option<bool>,
    thread: Option<String>,
    boards: HashMap<String, Board>,
    poll: Option<Task<()>>,
    pub jump: Option<(String, u64, Option<String>)>,
}

struct Board {
    scroll: gpui_kit::ScrollHandle,
    entries: Vec<Entry>,
    local: Local,
    storage: Storage,
    disk_error: bool,
    connection: Connection,
    checked: Option<(Instant, String)>,
    read: Option<Task<()>>,
    writing: Option<String>,
    error: Option<&'static str>,
    editor: Option<Editor>,
    preview: Option<(String, Post)>,
    expanded: Option<String>,
    archived: bool,
    // Only explicit navigation prioritizes a card.
    pinned: Option<String>,
}

struct Editor {
    text: Entity<TextareaState>,
    points: Entity<TextareaState>,
    _subscriptions: Vec<Subscription>,
}

impl Board {
    fn new(address: SocketAddr, thread: &str) -> Self {
        let (storage, local) = Storage::open(&client_state_dir(), address, thread);
        Self {
            scroll: Default::default(),
            entries: vec![],
            local,
            disk_error: storage.unreadable(),
            storage,
            connection: Connection::Unknown,
            checked: None,
            read: None,
            writing: None,
            error: None,
            editor: None,
            preview: None,
            expanded: None,
            archived: false,
            pinned: None,
        }
    }
    fn persist(&mut self) -> bool {
        self.disk_error = self.storage.save(&self.local).is_err();
        !self.disk_error
    }
    fn status(&self) -> Connection {
        self.connection.at(self.checked.as_ref().map(|x| x.0))
    }
    fn ready(&self) -> bool {
        self.writing.is_none() && self.status() == Connection::Ready
    }
    fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.question.question_id == id)
    }
    fn source_posts(&self) -> impl Iterator<Item = u64> + '_ {
        self.entries.iter().filter(|e| !e.question.content.sources.is_empty())
            .flat_map(|e| e.history.posts.keys().copied())
    }
    fn install(&mut self, updates: Vec<transport::Update>) {
        let positions: HashMap<_, _> = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.question.question_id.clone(), i))
            .collect();
        let mut old: HashMap<_, _> = std::mem::take(&mut self.entries)
            .into_iter()
            .map(|e| (e.question.question_id, e.history))
            .collect();
        for update in updates {
            let id = &update.question.question_id;
            let mut history = if update.reset {
                Default::default()
            } else {
                old.remove(id).unwrap_or_default()
            };
            history.append(update.events);
            if self.local.pending.get(id).is_some_and(|p| history.confirms(p)) {
                self.local.pending.remove(id);
                if self.preview.as_ref().is_some_and(|(key, _)| key == id) {
                    self.preview = None;
                }
                self.persist();
            }
            self.entries.push(Entry {
                question: update.question,
                history,
            });
        }
        // A later reply must not move another question under the pointer.
        self.entries.sort_by_key(|e| {
            (
                positions
                    .get(&e.question.question_id)
                    .copied()
                    .unwrap_or(usize::MAX),
                std::cmp::Reverse(e.history.posts.keys().next().copied().unwrap_or(u64::MAX)),
            )
        });
        if let Some(id) = self.pinned.as_deref() {
            if let Some(entry) = self.entry(id) {
                self.archived = entry.question.content.archived;
            }
        }
        self.checked = Some((
            Instant::now(),
            chrono::Local::now().format("%H:%M:%S").to_string(),
        ));
        self.connection = Connection::Ready;
    }
}

pub(super) struct Linked<'a> {
    pub status: &'static str,
    pub question: Option<&'a ResearchQuestion>,
    pub brief: Option<&'a str>,
    pub result: Option<(u64, &'a str)>,
    pub pending: Option<&'a Post>,
}

impl Desk {
    pub fn linked(&self, thread: &str, id: &str) -> Linked<'_> {
        let board = self.boards.get(thread);
        let entry = board.and_then(|b| b.entry(id));
        let latest = entry.and_then(|e| e.history.posts.last_key_value());
        let pending = board.and_then(|b| b.local.pending.get(id));
        let status = match board.map(Board::status).unwrap_or_default() {
            Connection::Unsupported => "research-unsupported",
            Connection::Disconnected => "research-disconnected",
            Connection::Stale => "research-stale",
            Connection::Unknown => "research-unknown",
            Connection::Ready if pending.is_some_and(|p| p.accepted.is_some()) => "research-accepted",
            Connection::Ready if pending.is_some() => "research-uncertain",
            Connection::Ready => entry.map_or("research-unknown", |e| e.state().label()),
        };
        Linked {
            status,
            pending,
            question: entry.map(|e| &e.question),
            brief: latest.map(|(_, h)| h.brief()).filter(|s| !s.is_empty()),
            // The compact inspector describes the latest handoff only.
            // Earlier results remain available in the full desk history.
            result: latest.and_then(|(&cursor, h)| h.results.last().map(|(_, result)| (cursor, result.as_str()))),
        }
    }

    pub fn writing(&self) -> bool {
        self.breaks.rooms.values().any(|r| r.sending) || self.plan.as_ref().is_some_and(|s| s.busy) || self.boards.values().any(|board| board.writing.is_some())
    }

    pub fn unsaved(&self) -> bool {
        self.breaks.rooms.values().any(|r| r.disk_error) || self.plan.as_ref().is_some_and(plan::Session::editing) || (self.notebook.disk_error && self.notebook.editor.is_some()) || self.boards
            .values()
            .any(|board| board.disk_error && board.local.draft.is_some())
    }

    pub(super) fn choosing_plan_chat(&self) -> bool {
        self.active && self.plan.as_ref().is_some_and(|s| matches!(s.page, plan::Page::Ask))
    }

    fn board(&self) -> Option<&Board> {
        self.boards.get(self.thread.as_ref()?)
    }
    fn board_mut(&mut self) -> Option<&mut Board> {
        self.boards.get_mut(self.thread.as_ref()?)
    }
}

fn new_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

impl Client {
    // A section being written or reviewed is a destination in its own right.
    // An ordinary visit to the desk still leaves the previous pair intact.
    pub(super) fn leave_research(&mut self, window: &Window, cx: &Context<Self>) {
        if !std::mem::take(&mut self.research.active) {
            return;
        }
        self.research.poll = None;
        if self.research.breaks.open {
            self.work_history.visit(crate::navigation::Place::Desk);
            return;
        }
        if self.research.questions {
            return;
        }
        if let Some(s) = self.research.plan.as_mut().filter(|s| {
            matches!(s.page, plan::Page::Draft(..) | plan::Page::Review(_))
        }) {
            s.return_input = s.inputs.iter()
                .position(|input| input.read(cx).focus_handle(cx).is_focused(window))
                .unwrap_or(0);
            self.work_history.visit(crate::navigation::Place::Desk);
        }
    }

    pub(super) fn local_tab_active(&self) -> bool {
        self.book_active || self.research.active || self.files_panes.active.is_some()
    }

    pub(super) fn open_research(&mut self, overview: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_request.is_some() {
            return;
        }
        self.sidebar.dismiss_overlay(window);
        self.work_history.forget(&crate::navigation::Place::Desk);
        let thread = self
            .selected
            .clone()
            .filter(|_| overview)
            .or_else(|| self.research.thread.clone())
            .or_else(|| self.selected.clone())
            .or_else(|| self.threads.first().map(|t| t.id.clone()));
        self.flush_desk_position(cx);
        self.activating = None;
        self.files_panes.active = None;
        self.sidebar_search.visible = false;
        self.clear_conversation();
        if matches!(self.right_area, Some(RightArea::History | RightArea::Progress)) {
            self.select_right_area(None, cx);
        }
        if overview {
            self.research.breaks.open = false;
            self.research.questions = false;
            self.research.resume.active = false;
            if self.research.plan.as_ref().is_some_and(|s| !s.editing() && !s.busy) {
                self.research.plan = None;
            }
        }
        self.research.reveal = None;
        self.book_active = false;
        self.research.active = true;
        self.research.jump = None;
        self.tab_focus.focus(window, cx);
        self.research.thread = thread;
        if self.research.breaks.open {
            self.resume_break(window, cx);
        } else if self.research.questions {
            self.show_questions(self.research.resume.active, window, cx);
        } else {
            self.desk_home(window, cx);
            if let Some(session) = self.research.plan.as_ref().filter(|s| matches!(s.page, plan::Page::Summary) && !s.busy) {
                let group = session.store.group.clone();
                self.open_plan(&group, window, cx);
            } else if let Some(s) = self.research.plan.as_ref().filter(|s| {
                !s.busy && matches!(s.page, plan::Page::Draft(..) | plan::Page::Review(_))
            }) {
                if let Some(input) = s.inputs.get(s.return_input) {
                    input.read(cx).focus_handle(cx).focus(window, cx);
                }
            }
        }
    }

    fn desk_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::component::WindowExt as _;
        // The new pin is now visible. Leave the last rows free to click.
        window.remove_notification::<pins::PinAdded>(cx);
        self.local_selection_version += 1;
        self.research.breaks.open = false;
        self.research.questions = false;
        self.research.identity = None;
        self.research.resume.active = false;
        self.research.notebook.open(self.address);
        self.refresh_overview(cx);
        self.poll_research(cx);
        self.research.pins.reload(self.address);
        self.research.history.reload(self.address);
        self.tab_focus.focus(window, cx);
        cx.notify();
    }

    fn show_questions(&mut self, resume: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.research.questions = true;
        self.research.resume.active = false;
        if let Some(thread) = self.research.thread.clone().or_else(|| self.threads.first().map(|t| t.id.clone())) {
            self.research_thread(thread, window, cx);
            if resume {
                self.show_resume(window, cx);
            }
        } else {
            self.local_selection_version += 1;
        }
        self.load_threads(None, window, cx);
        self.poll_research(cx);
        cx.notify();
    }

    fn poll_research(&mut self, cx: &mut Context<Self>) {
        self.research.poll = Some(cx.spawn(async move |view, cx| loop {
            smol::Timer::after(Duration::from_secs(5)).await;
            if view
                .update(cx, |this, cx| {
                    if this.research.active && !this.research.breaks.open {
                        if this.research.questions {
                            this.refresh_research(cx);
                        } else if this.research.overview.connection != Connection::Unsupported {
                            this.refresh_overview(cx);
                        }
                        if !this.research.questions { this.poll_plan_jobs(cx); }
                    }
                })
                .is_err()
            {
                break;
            }
        }));
        cx.notify();
    }

    pub(super) fn created_research_thread(&mut self, thread: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.research.breaks.open {
            self.choose_break_chat(thread, window, cx);
        } else if self.research.questions {
            self.research_thread(thread, window, cx);
        } else if let Some(editor) = &mut self.research.notebook.editor {
            editor.chat = Some(thread);
            cx.notify();
        }
    }

    pub(super) fn research_thread(&mut self, thread: String, window: &mut Window, cx: &mut Context<Self>) {
        self.local_selection_version += 1;
        self.research.identity = None;
        self.research.thread = Some(thread.clone());
        let board = self
            .research
            .boards
            .entry(thread.clone())
            .or_insert_with(|| Board::new(self.address, &thread));
        board.preview = None;
        board.pinned = None;
        if board.connection == Connection::Ready {
            board.connection = Connection::Stale;
        }
        if board.editor.is_none() && board.local.draft.is_some() {
            self.research_editor(thread, false, window, cx);
        }
        self.refresh_research(cx);
    }

    pub(super) fn refresh_research(&mut self, cx: &mut Context<Self>) {
        if !self.research.questions {
            if self.research.active && self.research.pins.opening.is_none() {
                self.refresh_overview(cx);
                self.research.history.reload(self.address);
                self.research.pins.reload(self.address);
                cx.notify();
            }
            return;
        }
        let Some(thread) = self.research.thread.clone() else {
            return;
        };
        self.refresh_linked_questions(thread, cx);
    }

    pub(super) fn refresh_after_pin(&mut self, thread: String, cx: &mut Context<Self>) {
        // A list started before the save may omit the new question.
        if let Some(board) = self.research.boards.get_mut(&thread) {
            board.read = None;
        }
        self.refresh_linked_questions(thread, cx);
    }

    pub(super) fn refresh_linked_questions(&mut self, thread: String, cx: &mut Context<Self>) {
        let board = self.research.boards.entry(thread.clone()).or_insert_with(|| Board::new(self.address, &thread));
        if board.writing.is_some() || board.read.is_some() {
            cx.notify();
            return;
        }
        let address = self.address;
        let known = if board.status() == Connection::Ready {
            board
                .entries
                .iter()
                .map(|e| (e.question.question_id.clone(), e.history.cursor))
                .collect()
        } else {
            HashMap::new()
        };
        board.read = Some(cx.spawn(async move |view, cx| {
            let result = transport::read(address, &thread, known).await;
            let _ = view.update(cx, |this, cx| {
                let Some(board) = this.research.boards.get_mut(&thread) else {
                    return;
                };
                board.read = None;
                match result {
                    Ok(updates) => {
                        let active = this.selected.as_ref() == Some(&thread);
                        let mut linked = std::collections::HashSet::new();
                        // A question edit may remove all links. Invalidate both
                        // old and new rows, leaving ordinary chat alone.
                        if active {
                            linked.extend(board.source_posts());
                        }
                        board.install(updates);
                        if active {
                            linked.extend(board.source_posts());
                        }
                        if let Some(transcript) = this.transcript.as_ref().filter(|_| !linked.is_empty()) {
                            for (index, line) in transcript.lines.iter().enumerate() {
                                if linked.contains(&line.cursor) {
                                    this.scroll.remeasure_items(index..index + 1);
                                }
                            }
                        }
                    }
                    Err(status) => board.connection = status,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn edit_research(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.research.thread.clone() else {
            return;
        };
        let board = self.research.boards.get_mut(&thread).unwrap();
        if board.writing.is_some() || board.local.draft.is_some() {
            return;
        }
        let draft = if let Some(id) = id {
            let Some(entry) = board.entry(id) else { return };
            let q = &entry.question;
            Draft {
                id: id.to_owned(),
                revision: q.revision,
                text: q.content.text.clone(),
                points: q.content.open_points.join("\n"),
                sources: Some(q.content.sources.clone()),
                reviews: board.local.reviews.iter()
                    .filter(|r| r.question == id && q.content.sources.contains(&r.source))
                    .cloned().collect(),
            }
        } else {
            Draft {
                id: new_id(),
                revision: 0,
                text: String::new(),
                points: String::new(),
                sources: Some(vec![]),
                reviews: vec![],
            }
        };
        board.local.draft = Some(draft);
        board.error = None;
        board.preview = None;
        board.archived = false;
        board.pinned = None;
        self.research.resume.active = false;
        if let Some(id) = id {
            self.remember_question(&thread, id, None, None);
        }
        self.research_editor(thread, true, window, cx);
    }

    fn research_editor(&mut self, thread: String, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let board = self.research.boards.get_mut(&thread).unwrap();
        let draft = board.local.draft.as_ref().unwrap();
        let mut input = |value: &str, label, rows| {
            cx.new(|cx| {
                let mut state = TextareaState::new(window, cx)
                    .auto_grow(rows, 7)
                    .placeholder(self.locale.text(label));
                state.set_value(value.to_owned(), window, cx);
                state
            })
        };
        let text = input(&draft.text, "research-question", 2);
        let points = input(&draft.points, "research-optional", 1);
        let mut subscriptions = Vec::new();
        for (is_text, input) in [(true, &text), (false, &points)] {
            let thread = thread.clone();
            subscriptions.push(cx.subscribe(input, move |this, input, event, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let Some(board) = this.research.boards.get_mut(&thread) else {
                    return;
                };
                let Some(draft) = &mut board.local.draft else {
                    return;
                };
                let value = input.read(cx).value().to_string();
                let field = if is_text { &mut draft.text } else { &mut draft.points };
                if *field == value {
                    return;
                }
                *field = value;
                let id = draft.id.clone();
                board.persist();
                // Coalesce typing, including when a draft is restored after a restart.
                if this.research.resume.visits.first().is_none_or(|v|
                    v.thread != thread || v.question != id || chrono::Local::now().timestamp().saturating_sub(v.time) >= 60)
                {
                    this.remember_question(&thread, &id, None, None);
                }
                cx.notify();
            }));
        }
        if focus {
            text.read(cx).focus_handle(cx).focus(window, cx);
        }
        board.editor = Some(Editor {
            text,
            points,
            _subscriptions: subscriptions,
        });
        cx.notify();
    }

    fn save_research(&mut self, copy: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(board) = self.research.board_mut() else {
            return;
        };
        let Some(editor) = &board.editor else { return };
        if composing(&editor.text, window, cx) || composing(&editor.points, window, cx) {
            return;
        }
        let Some(mut draft) = board.local.draft.clone() else {
            return;
        };
        if draft.text.trim().is_empty() {
            return;
        }
        if copy {
            let new = new_id();
            for review in &mut draft.reviews {
                review.question = new.clone();
            }
            draft.id = new;
            draft.revision = 0;
            board.local.draft = Some(draft.clone());
            board.persist();
        }
        let mut content = if draft.revision == 0 {
            QuestionContent {
                text: String::new(),
                open_points: vec![],
                sources: vec![],
                reviewed_through: 0,
                archived: false,
            }
        } else {
            let Some(entry) = board
                .entry(&draft.id)
                .filter(|e| e.question.revision == draft.revision)
            else {
                return;
            };
            entry.question.content.clone()
        };
        if let Some(sources) = draft.sources {
            content.sources = sources;
        }
        content.text = draft.text;
        content.open_points = draft
            .points
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(str::to_owned)
            .collect();
        self.write_research(
            ResearchAction::Save {
                question_id: draft.id,
                expected_revision: draft.revision,
                content,
            },
            true,
            cx,
        );
    }

    fn mark_research(&mut self, question: &ResearchQuestion, review: bool, cx: &mut Context<Self>) {
        let mut content = question.content.clone();
        if !review {
            if let Some(board) = self.research.board_mut() {
                board.pinned = None;
            }
        }
        if review {
            content.reviewed_through = question.latest_cursor;
        } else {
            content.archived = !content.archived;
        }
        self.write_research(
            ResearchAction::Save {
                question_id: question.question_id.clone(),
                expected_revision: question.revision,
                content,
            },
            false,
            cx,
        );
    }

    fn preview_research(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(board) = self.research.board_mut() else {
            return;
        };
        let Some(entry) = board.entry(id) else { return };
        let post = board.local.pending.get(id).cloned().unwrap_or_else(|| Post {
            manuscript: false,
            id: new_id(),
            revision: entry.question.revision,
            text: entry.question.content.text.clone(),
            accepted: None,
        });
        if post.manuscript {
            return;
        }
        board.preview = Some((id.to_owned(), post));
        board.error = None;
        cx.notify();
    }

    fn send_research(&mut self, thread: &str, id: &str, frozen: &Post, cx: &mut Context<Self>) {
        if frozen.manuscript || !self.research.questions || !self.research.active || self.research.thread.as_deref() != Some(thread) {
            return;
        }
        let Some(board) = self.research.board_mut() else {
            return;
        };
        if !board.ready()
            || !board
                .preview
                .as_ref()
                .is_some_and(|(q, p)| q == id && p == frozen)
        {
            return;
        }
        if let Some(pending) = board.local.pending.get(id) {
            if pending != frozen {
                return;
            }
        } else if !board.entry(id).is_some_and(|e| {
            e.question.revision == frozen.revision
                && !e.question.content.archived
                && e.question.content.text == frozen.text
        }) {
            board.error = Some("research-conflict");
            board.preview = None;
            cx.notify();
            return;
        }
        if let Err(reason) = self.post_question(thread, id, frozen, None, cx) {
            self.research.board_mut().unwrap().error = Some(reason);
            cx.notify();
        }
    }

    // Both entry points share one per-question outbox. Never select the
    // destination in the UI or replace a working draft to send from a tab.
    pub(crate) fn post_question(
        &mut self,
        thread: &str,
        id: &str,
        post: &Post,
        document: Option<String>,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        let board = self.research.boards.entry(thread.into())
            .or_insert_with(|| Board::new(self.address, thread));
        if board.writing.is_some() {
            return Err("research-busy");
        }
        if post.manuscript != document.is_some() || post.accepted.is_some()
            || board.local.pending.get(id).is_some_and(|p| p != post)
        {
            return Err("research-conflict");
        }
        let previous = board.local.pending.insert(id.into(), post.clone());
        if !board.persist() {
            if previous.is_none() {
                board.local.pending.remove(id);
            }
            return Err("research-disk");
        }
        if board.preview.as_ref().is_some_and(|(key, _)| key == id) {
            board.preview = None;
        }
        self.dispatch_research(thread.into(), post.action(id), false, document, cx);
        Ok(())
    }

    fn write_research(&mut self, action: ResearchAction, editing: bool, cx: &mut Context<Self>) {
        let Some(thread) = self.research.thread.clone() else {
            return;
        };
        if !self.research.boards[&thread].ready() {
            return;
        }
        self.dispatch_research(thread, action, editing, None, cx);
    }

    fn dispatch_research(&mut self, thread: String, action: ResearchAction, editing: bool,
        document: Option<String>, cx: &mut Context<Self>) {
        let board = self.research.boards.get_mut(&thread).unwrap();
        let (id, save) = match &action {
            ResearchAction::Save {
                question_id,
                expected_revision,
                content,
            } => {
                let request = Request::ResearchDesk {
                    thread_id: thread.clone(),
                    action: action.clone(),
                };
                if serde_json::to_vec(&request).map_or(true, |v| v.len() + 1 > MAX_SAVE_BYTES) {
                    board.error = Some("research-size");
                    cx.notify();
                    return;
                }
                (
                    question_id.clone(),
                    Some((*expected_revision + 1, content.clone())),
                )
            }
            ResearchAction::Post { question_id, .. } => (question_id.clone(), None),
            _ => return,
        };
        board.read = None;
        board.writing = Some(id.clone());
        board.error = None;
        if editing || save.is_none() {
            self.remember_question(&thread, &id, None, document.clone());
        }
        let address = self.address;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = transport::write(address, &thread, action).await;
            let _ = view.update(cx, |this, cx| {
                if this.address != address {
                    return;
                }
                let Some(board) = this.research.boards.get_mut(&thread) else {
                    return;
                };
                board.writing = None;
                match result {
                    Ok(Response::ResearchQuestionSaved {
                        thread_id,
                        question_id,
                        revision,
                    }) if thread_id == thread
                        && id == question_id
                        && save.as_ref().is_some_and(|(r, _)| *r == revision) =>
                    {
                        let content = save.unwrap().1;
                        if editing {
                            board.editor = None;
                            if let Some(draft) = board.local.draft.take() {
                                board.local.reviews.retain(|r| r.question != id);
                                board.local.reviews.extend(draft.reviews);
                            }
                            board.persist();
                            board.expanded = Some(id.clone());
                        }
                        if let Some(entry) = board.entries.iter_mut().find(|e| e.question.question_id == id) {
                            entry.question.content = content;
                            entry.question.revision = revision;
                        } else {
                            board.entries.insert(
                                0,
                                Entry {
                                    question: ResearchQuestion {
                                        question_id: id.clone(),
                                        revision,
                                        content,
                                        latest_cursor: 0,
                                    },
                                    history: Default::default(),
                                },
                            );
                        }
                    }
                    Ok(Response::Accepted { thread_id, cursor })
                        if save.is_none() && thread_id == thread && cursor > 0 =>
                    {
                        if let Some(post) = board.local.pending.get_mut(&id) {
                            post.accepted = Some(cursor);
                        }
                        board.persist();
                    }
                    Ok(Response::Error { code, .. })
                        if matches!(
                            code.as_str(),
                            "busy" | "conflict" | "not_found" | "invalid_request"
                        ) =>
                    {
                        if save.is_none() {
                            board.local.pending.remove(&id);
                            board.persist();
                        }
                        board.error = Some(match code.as_str() {
                            "busy" => "research-busy",
                            "conflict" => "research-conflict",
                            _ => "research-rejected",
                        });
                    }
                    other => {
                        board.connection = other.err().unwrap_or(Connection::Unknown);
                        if save.is_some() {
                            board.error = Some("research-save-unknown");
                        }
                    }
                }
                if let Some(document) = document {
                    let error = board.error.or(board.disk_error.then_some("research-disk"));
                    this.finish_manuscript_post(&document, &thread, &id, error, cx);
                    this.refresh_after_pin(thread, cx);
                } else if this.research.thread.as_ref() == Some(&thread) {
                    this.refresh_research(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Client {
    pub(super) fn open_linked_question(&mut self, thread: &str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs_available() || window.has_marked_text(cx) { return; }
        self.research.breaks.open = false;
        self.research.resume.active = false;
        self.remember_question(thread, id, None, None);
        self.research.thread = Some(thread.to_owned());
        self.open_research(false, window, cx);
        if !self.research.questions {
            self.show_questions(false, window, cx);
        }
        if let Some(board) = self.research.board_mut() {
            board.expanded = Some(id.to_owned());
            board.pinned = Some(id.to_owned());
            board.archived = board.entry(id).is_some_and(|e| e.question.content.archived);
        }
    }

    pub(super) fn locate_research_post(&mut self) {
        let Some((thread, cursor, _)) = &self.research.jump else {
            return;
        };
        if self.selected.as_ref() != Some(thread) {
            return;
        }
        if let Some(item_ix) = self
            .transcript
            .as_ref()
            .and_then(|t| t.lines.iter().position(|line| line.cursor == *cursor))
        {
            self.scroll.scroll_to(gpui_kit::ListOffset {
                item_ix,
                offset_in_item: gpui_kit::px(0.),
            });
            self.research.jump = None;
        }
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Desk {
    pub(crate) fn polling_steps(&self) -> bool {
        self.plan.as_ref().is_some_and(|s| s.polling)
    }

    pub(crate) fn book_pages(&self) -> Vec<(usize, u32)> {
        let Some(plan::Page::Draft(_, hits)) = self.plan.as_ref().map(|s| &s.page) else {
            return vec![];
        };
        hits.iter().filter_map(|p| Some((p.source, p.pdf.as_ref()?.page.get()))).collect()
    }

    pub(crate) fn draft_hit(&self, source: usize, line: usize) -> Option<usize> {
        let plan::Page::Draft(_, hits) = &self.plan.as_ref()?.page else { return None };
        hits.iter().position(|p| p.source == source && p.line == line)
    }

    pub(crate) fn plan_input(&self, index: usize) -> Option<Entity<TextareaState>> {
        self.plan.as_ref()?.inputs.get(index).cloned()
    }

    pub(crate) fn plan_preview(&self) -> Option<serde_json::Value> {
        let session = self.plan.as_ref()?;
        let plan::Page::Dispatch(batch) = &session.page else { return None };
        let [(_, attempt)] = batch.as_slice() else { return None };
        Some(serde_json::json!({"role":attempt.dispatch.destination.role, "brief":attempt.brief()?}))
    }

    pub(crate) fn plan_snapshot(&self) -> Option<serde_json::Value> {
        let session = self.plan.as_ref()?;
        (!session.busy).then(|| serde_json::to_value(&session.plan).unwrap())
    }

    pub(crate) fn note_input(&self) -> Option<Entity<TextareaState>> {
        Some(self.notebook.editor.as_ref()?.input.clone())
    }

    pub(crate) fn note_target(&self) -> Option<&str> {
        self.notebook.editor.as_ref()?.chat.as_deref()
    }

    pub(crate) fn overview_rows(&self) -> &[fuzukue_server_protocol::research_desk::OverviewRow] {
        &self.overview.rows
    }

    pub(crate) fn shown_evidence(&self, thread: &str, id: &str) -> Option<(u64, &str)> {
        if self.thread.as_deref() != Some(thread) || self.board()?.expanded.as_deref() != Some(id) {
            return None;
        }
        let report = self.board()?.entry(id)?.history.posts.first_key_value()?.1.outcomes.first()?;
        Some((report.cursor, &report.evidence.first()?.id))
    }

    pub(crate) fn overview_ready(&self) -> bool {
        self.overview.read.is_none() && self.overview.status()==Connection::Ready
    }

    pub fn recent(&self) -> &[recent::Entry] {
        &self.history.items
    }

    pub fn layout_snapshot(&self) -> serde_json::Value {
        serde_json::to_value(&self.pins.layout).unwrap()
    }

    pub fn resources(&self) -> &[Resource] {
        &self.pins.items
    }

    pub fn disconnected_with_post(&self, id: &str) -> bool {
        self.boards.values().any(|b| {
            b.connection == Connection::Disconnected && b.read.is_none()
                && b.local.pending.contains_key(id) && b.writing.is_none()
        })
    }

    pub fn ready(&self) -> bool {
        self.board()
            .is_some_and(|b| b.ready() && b.read.is_none() && b.local.pending.is_empty())
    }
    pub fn inputs(&self) -> Option<[Entity<TextareaState>; 2]> {
        let e = self.board()?.editor.as_ref()?;
        Some([e.text.clone(), e.points.clone()])
    }
    pub fn question(&self, text: &str) -> Option<&ResearchQuestion> {
        self.board()?
            .entries
            .iter()
            .map(|e| &e.question)
            .find(|q| q.content.text == text)
    }
    pub fn snapshot(&self, id: &str) -> Option<(&'static str, String, u64, Vec<(u64, String)>)> {
        let entry = self.board()?.entry(id)?;
        let (key, h) = entry.history.posts.last_key_value()?;
        Some((
            entry.state().label(),
            h.brief().to_owned(),
            *key,
            h.results.clone(),
        ))
    }
}

impl Client {
    fn show_question_archive(&mut self, archived: bool, cx: &mut Context<Self>) {
        self.research.resume.active = false;
        if let Some(board) = self.research.board_mut() {
            board.pinned = None;
            board.archived = archived;
            board.preview = None;
            board.expanded = None;
        }
        cx.notify();
    }

    pub(super) fn desk_research(
        &mut self,
        action: fuzukue_server_protocol::ui::Action,
        source: &fuzukue_server_protocol::EditorTab,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::{Action::*, Status};
        let fuzukue_server_protocol::EditorTabTarget::Conversation { thread_id } = &source.target
        else {
            return Status::Stale;
        };
        if self.research.notebook.editor.is_some() || self.research.plan.is_some() {
            return Status::Busy;
        }
        self.open_research(true, w, cx);
        match action {
            ResearchCurrent | ResearchArchive | ResearchQuestions | ResearchResume => {
                self.research.thread = Some(thread_id.clone());
                self.show_questions(action == ResearchResume, w, cx);
                if matches!(action, ResearchCurrent | ResearchArchive) {
                    self.show_question_archive(action == ResearchArchive, cx);
                }
            }
            ResearchBreak => self.open_break(Some(thread_id.clone()), None, w, cx),
            ResearchNote => {
                self.edit_note(None, w, cx);
                return Status::Confirmation;
            }
            _ => return Status::Unavailable,
        }
        Status::Applied
    }
}

mod desk_actions;
