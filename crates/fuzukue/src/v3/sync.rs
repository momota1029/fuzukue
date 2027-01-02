use super::*;
use anyhow::ensure;
use fuzukue_v3::{wire::Remote, Snapshot};
use gpui_kit::{component::WindowExt as _, Focusable as _};

pub struct AppReply {
    result: Result<(Frame, String)>,
    // Only fields that were clean or submitted may be replaced on success.
    replaceable: HashMap<String, String>,
}

pub(super) fn rebase(e: &Input, value: &str, w: &mut Window, cx: &mut Cx) {
    let state = e.read(cx);
    if state.text() == value {
        return;
    }
    let selection = merge::relocate(&state.text().to_string(), value, state.selected_range());
    let reversed = state.is_selection_reversed();
    let offset = state.scroll_offset();
    e.update(cx, |state, cx| {
        // The previous undo chain targets a different remote revision.
        state.set_value(value.to_owned(), w, cx);
        state.set_selected_range_with_direction(selection, reversed, cx);
        state.set_scroll_offset(offset, cx);
    });
}

#[derive(Clone)]
pub enum Operation {
    Stop(String),
    ManageInbox(String, Vec<String>, fuzukue_v3::InboxAction),
    BindProject {
        previous: String,
        project: String,
    },
    Ask {
        read_workers: Option<u8>,
        agents: Option<fuzukue_v3::AgentRun>,
        permission: Option<fuzukue_v3::PermissionMode>,
        commands: Option<fuzukue_v3::CommandContext>,
        skills: fuzukue_v3::skills::Skills,
        development: Option<Vec<String>>,
        desktop: Option<roots::Chat>,
        open_apps: std::collections::BTreeMap<String, String>,
        notebook: String,
        tabs: Vec<fuzukue_v3::TabTools>,
        project: String,
        references: Vec<String>,
        attachments: Vec<fuzukue_v3::Upload>,
        message: String,
        app: Option<String>,
        selected: Vec<fuzukue_v3::Selection>,
        id: String,
    },
    CreateThread,
    CreateResearch,
    Develop {
        key: String,
        previous: Option<Vec<String>>,
        workspaces: Vec<String>,
    },
    UndoRecord(String),
    SetNotebook {
        previous: String,
        notebook: String,
    },
    Archive(String, bool),
    CloseThread(String, Option<u16>),
    RenameThread {
        previous: String,
        title: String,
    },
    Previous,
    Proposal(String),
    CreateDraft {
        slides: bool,
        source: String,
        app: String,
    },
    SlidesFromReading(Vec<(String, String)>),
    Save(String),
}
impl Operation {
    fn request(&self, file: &str, app_id: &str, k: &Known, journal: bool) -> Request {
        let file = file.to_string();
        match self {
            Self::ManageInbox(base, names, action) => Request::ManageInbox {
                file,
                app_id: app_id.into(),
                base: base.clone(),
                names: names.clone(),
                action: *action,
            },
            Self::Stop(id) => Request::CancelTurn {
                file,
                app_id: app_id.into(),
                id: id.clone(),
            },
            Self::BindProject { previous, project } => Request::BindProject {
                file,
                previous: previous.clone(),
                project: project.clone(),
            },
            Self::Ask {
                read_workers,
                agents,
                permission,
                commands,
                skills,
                development,
                desktop: _,
                open_apps,
                notebook,
                tabs,
                project,
                references,
                message,
                app,
                id,
                selected,
                attachments,
            } => Request::Ask {
                read_workers: *read_workers,
                agents: agents.clone(),
                permission: *permission,
                skills: skills.clone(),
                commands: commands.clone(),
                development: development.clone().filter(|roots| {
                    commands.is_none()
                        && permission.is_some_and(|p| p.commands())
                        && !roots.is_empty()
                }),
                desktop: None,
                open_apps: open_apps.clone(),
                notebook: notebook.clone(),
                project: project.clone(),
                tabs: tabs.clone(),
                references: references.clone(),
                attachments: attachments.clone(),
                scope: (!is_dialogue(&file)).then(|| fuzukue_v3::Scope {
                    app_id: app_id.to_string(),
                    journal: journal && app_id == "research",
                    known: k.clone(),
                    selected: selected.clone(),
                }),
                file,
                message: message.clone(),
                app: app.clone(),
                id: id.clone(),
            },
            Self::CreateThread => Request::CreateThread,
            Self::UndoRecord(id) => Request::UndoRecord {
                file,
                id: id.clone(),
            },
            Self::Develop {
                key,
                previous,
                workspaces,
            } => Request::Develop {
                key: key.clone(),
                file,
                previous: previous.clone(),
                workspaces: workspaces.clone(),
            },
            Self::CreateResearch => Request::CreateResearch,
            Self::SetNotebook { previous, notebook } => Request::SetNotebook {
                file,
                previous: previous.clone(),
                notebook: notebook.clone(),
            },
            Self::Archive(key, archived) => Request::ArchiveThread {
                file: key.clone(),
                archived: *archived,
            },
            Self::CloseThread(key, after_minutes) => Request::CloseThread {
                file: key.clone(),
                after_minutes: *after_minutes,
            },
            Self::RenameThread { previous, title } => Request::RenameThread {
                file,
                previous: previous.clone(),
                title: title.clone(),
            },
            Self::SlidesFromReading(_) => Request::CreateDraft {
                app_id: "studio".into(),
                slides: true,
                source: include_str!("slides.yu").into(),
            },
            Self::CreateDraft {
                slides,
                source,
                app,
            } => Request::CreateDraft {
                app_id: app.clone(),
                slides: *slides,
                source: source.clone(),
            },
            Self::Save(source) => Request::Save {
                file,
                base: k.source.clone(),
                source: source.clone(),
            },
            Self::Previous => Request::Sync {
                file,
                app_id: String::new(),
                known: Known {
                    chat: String::new(),
                    ..k.clone()
                },
            },
            Self::Proposal(id) => Request::Proposal {
                app_id: app_id.into(),
                file,
                id: id.clone(),
            },
        }
    }
}
enum Response {
    List(
        Option<tabs::Session>,
        Option<u8>,
        bool,
        bool,
        bool,
        Option<bool>,
        bool,
        bool,
        bool,
        bool,
        Option<Vec<String>>,
        Vec<String>,
        std::collections::BTreeMap<String, String>,
        Vec<String>,
        bool,
        Vec<Thread>,
        bool,
    ),
    Update(Snapshot),
    Operation(Operation, Reply),
}
fn exchange(
    remote: &mut Remote,
    file: &str,
    app: &str,
    known: Known,
    op: Option<Operation>,
    list: bool,
    journal: bool,
    profile: Option<PathBuf>,
) -> Result<Response> {
    if let Some(op) = op {
        let request = op.request(file, app, &known, journal);
        let reply = if let Operation::Ask {
            desktop: Some(chat),
            ..
        } = &op
        {
            chat.ask(request)?
        } else {
            remote.call(request)?
        };
        return Ok(Response::Operation(op, reply));
    }
    if list {
        if let Reply::Files {
            max_workers,
            supports_read_workers,
            agents,
            office,
            chat_permissions,
            dialogue_commands,
            app_skills,
            thread_settings,
            thread_archive,
            desktop_projects,
            workspaces,
            journal,
            files,
            manage_workspaces: _,
            draft_apps,
            drafts,
            demo,
            threads,
        } = remote.call(Request::List)?
        {
            let session = profile.and_then(|profile| {
                tabs::Session::load(profile, remote, files, &drafts)
                    .map_err(|e| eprintln!("loading tabs: {e:#}"))
                    .ok()
            });
            return Ok(Response::List(
                session,
                max_workers,
                supports_read_workers,
                agents,
                office,
                chat_permissions,
                dialogue_commands,
                app_skills,
                thread_settings,
                thread_archive,
                desktop_projects,
                workspaces,
                draft_apps,
                drafts,
                demo,
                threads,
                journal,
            ));
        }
    } else if let Reply::Snapshot(s) = remote.poll_chat(file.into(), app.into(), known)? {
        return Ok(Response::Update(*s));
    }
    bail!("unexpected reply")
}

impl Desk {
    pub fn tick(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.foreground && !is_dialogue(&self.file) && !self.file.is_empty() {
            self.refresh_comments(w, cx)
        }
        if self.live.waiting.is_some() {
            if !self.foreground
                || !self.online
                || !self.conflicts.is_empty()
                || !self.app_error.is_empty()
            {
                self.live.waiting = None;
            } else if !self.busy()
                && self.vm.is_some()
                && self.app_event.is_none()
                && self.app_dirty(cx).is_none()
                && !w.has_marked_text(cx)
                && !self.paper.read(cx).composing()
            {
                if let Some((file, app)) = self.live.waiting.take() {
                    self.switch(file, app, w, cx);
                }
            }
        }
        self.poll_office(w, cx);
        let roots_version = roots::version();
        let roots_changed = self.tabs.roots_version != roots_version;
        if roots_changed && !self.sync_busy && self.online {
            self.last_list = Instant::now() - Duration::from_secs(5);
            self.next_sync = Instant::now();
        }
        let list_interval = if self.threads.iter().any(|t| t.running) {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(4)
        };
        // Finish background writes on their original connection. While a
        // hidden server has active threads, refresh just its list for the rail.
        if !self.foreground
            && self.tabs.initialized
            && !roots_changed
            && !self.busy()
            && !self.dirty(cx)
            && self.app_event.is_none()
            && self.app_dirty(cx).is_none()
            && (self.last_list.elapsed() <= list_interval
                || !self
                    .threads
                    .iter()
                    .any(|thread| thread.running || thread.archive_at != 0))
        {
            return;
        }
        let marked = self.paper.read(cx).composing() || (self.foreground && w.has_marked_text(cx));
        if !marked
            && self.foreground
            && !self.checking_apps
            && self.last_app_check.elapsed() >= Duration::from_millis(750)
            && self.can_read_apps(cx)
        {
            self.poll_local_apps(w, cx);
        }
        if !marked && self.foreground {
            if self.paper.read(cx).editing_spelling(self.page) {
                self.paper
                    .update(cx, |p, cx| p.close_unfocused_spelling(w, cx));
            }
            self.language_tick(cx);
            self.tex_tick(w, cx);
        }
        if self.tabs.close_after_save.is_some_and(|edit| {
            edit != self.editing || marked || !self.online || !self.conflicts.is_empty()
        }) {
            self.tabs.close_after_save = None;
        }
        let naming_article = self.poll_article_save(marked, w, cx);
        let settled = !marked
            && (self.tabs.close_after_save.is_some()
                || naming_article
                || self.source_jump.is_some_and(|j| j.explicit)
                || self.editing.elapsed() > Duration::from_millis(190));
        if !marked {
            if let Some(reply) = self.app_reply.take() {
                self.apply_app(reply, w, cx)
            }
        }
        if self
            .retry_preview
            .is_some_and(|when| Instant::now() >= when)
            && self.online
        {
            self.invalidate()
        }
        if !self.known.source.is_empty() && !is_dialogue(&self.file) {
            if !marked
                && self.foreground
                && self.article.is_none()
                && self.panes.paper()
                && !self.redraw
                && self.pages > 0
                && self.render.is_some()
            {
                if let Some(ticket) = self.paper.update(cx, |p, _| p.take_placement()) {
                    let id = self.draw_id;
                    let mut renderer = self.render.take().unwrap();
                    renderer.canvas.tone = paper::Tone::current(cx);
                    cx.spawn_in(w, async move |view, cx| {
                        let (renderer, r) = smol::unblock(move || {
                            let result = renderer.place(ticket);
                            (renderer, result)
                        })
                        .await;
                        let _ = view.update_in(cx, |this, w, cx| {
                            this.render = Some(renderer);
                            if this.draw_id == id {
                                this.paper.update(cx, |p, cx| p.preview(ticket, r, w, cx));
                            }
                        });
                    })
                    .detach();
                } else if self.layout_error.is_none() {
                    self.draw_nearby(w, cx);
                }
            }
            if !marked
                && self.foreground
                && self.article.is_none()
                && self.panes.paper()
                && self.redraw
                && self.render.is_some()
                && (!self.remote || !self.dirty(cx))
                && (self.pages == 0 || self.editing.elapsed() > Duration::from_millis(80))
            {
                self.preview(w, cx);
            }
            if !marked
                && self.vm.is_some()
                && self.app_reply.is_none()
                && (self.resume
                    || self.app_event.is_some()
                    || (settled && self.app_error.is_empty() && self.app_dirty(cx).is_some()))
            {
                self.run_app(w, cx);
            }
        }
        if self.sync_busy
            || self.tex.writing
            || !self.conflicts.is_empty()
            || (self.exporting && is_draft(&self.file))
        {
            return;
        }
        let save = settled && self.dirty(cx) && self.online && self.unconfirmed.is_none();
        if matches!(self.pending, Some(Operation::Ask { .. }))
            && !save
            && self.unconfirmed.is_none()
        {
            if !self.online || (!self.app_error.is_empty() && self.app_dirty(cx).is_some()) {
                self.status = tr!("v3-send-held").into();
                self.pending = None;
                cx.notify();
                return;
            }
            if self.dirty(cx)
                || self.vm.is_none()
                || self.app_dirty(cx).is_some()
                || self.app_event.is_some()
                || self.app_reply.is_some()
            {
                return;
            }
        }
        if !save && self.pending.is_none() && Instant::now() < self.next_sync {
            return;
        }
        let Some(mut remote) = self.handle.take() else {
            return;
        };
        let file = self.file.clone();
        let app = self.apps[self.active].key.clone();
        let known = self.known.clone();
        let list = self.unconfirmed.is_none()
            && (self.file.is_empty() || self.last_list.elapsed() > list_interval);
        let op = if save {
            let source = text(&self.source, cx);
            self.unconfirmed = Some(source.clone());
            Some(Operation::Save(source))
        } else if self.unconfirmed.is_some() {
            None
        } else {
            self.pending.take()
        };
        let profile = (!self.tabs.initialized && list).then(|| self.config.profile.clone());
        let journal = self.journal;
        self.sending = op.is_some();
        self.sync_busy = true;
        cx.spawn_in(w, async move |view, cx| {
            let (remote, r, file, app, known) = smol::unblock(move || {
                let r = exchange(
                    &mut remote,
                    &file,
                    &app,
                    known.clone(),
                    op,
                    list,
                    journal,
                    profile,
                );
                (remote, r, file, app, known)
            })
            .await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.sync_busy = false;
                this.sending = false;
                this.handle = Some(remote);
                if file != this.file || app != this.apps[this.active].key {
                    return;
                }
                let active = this.chat.last().is_some_and(|t| t.phase.active());
                this.next_sync = Instant::now()
                    + Duration::from_millis(if active {
                        120
                    } else if file.is_empty() {
                        1300
                    } else {
                        700
                    });
                match r {
                    Err(e) => {
                        if matches!(this.pending, Some(Operation::Ask { .. })) {
                            this.pending = None;
                        }
                        this.online = false;
                        this.status = format!("{e:#}");
                        this.next_sync = Instant::now() + Duration::from_secs(2);
                        cx.notify();
                    }
                    Ok(result) => {
                        if !this.online {
                            this.online = true;
                            this.status.clear();
                            cx.notify();
                        }
                        match result {
                            Response::List(
                                session,
                                max_workers,
                                supports_read_workers,
                                agents,
                                office,
                                chat_permissions,
                                dialogue_commands,
                                app_skills,
                                thread_settings,
                                thread_archive,
                                desktop_projects,
                                workspaces,
                                draft_apps,
                                drafts,
                                demo,
                                threads,
                                journal,
                            ) => {
                                this.tabs.roots_version = roots_version;
                                this.last_list = Instant::now();
                                this.demo = demo;
                                if let Some(models) = &this.models {
                                    models.update(cx, |panel, cx| panel.set_demo(demo, cx));
                                }
                                this.journal = journal;
                                this.tabs.app_skills = app_skills;
                                this.tabs.agents = agents && !demo;
                                this.tabs.max_workers =
                                    max_workers.map(|n| n.min(fuzukue_v3::MAX_WORKERS));
                                this.tabs.supports_read_workers = supports_read_workers;
                                this.office.enabled =
                                    office && roots::key(&this.config.endpoint).is_some();
                                this.tabs.chat_permissions = chat_permissions;
                                this.tabs.dialogue_commands = dialogue_commands;
                                this.tabs.thread_settings = thread_settings;
                                this.tabs.thread_archive = thread_archive;
                                this.tabs.desktop_projects = desktop_projects
                                    .filter(|_| roots::key(&this.config.endpoint).is_some());
                                this.tabs.workspaces = workspaces;
                                if thread_settings
                                    && !matches!(
                                        this.pending,
                                        Some(Operation::Archive(..) | Operation::CloseThread(..))
                                    )
                                {
                                    this.tabs.sync_archives(&threads);
                                }
                                this.threads = threads;
                                if let Some(session) = session {
                                    this.restore_tabs(session, w, cx);
                                }
                                let app = this.tab_app().to_owned();
                                this.tabs.refresh(&app, &file, drafts, draft_apps);
                                if !this.file.is_empty() {
                                    this.next_sync = Instant::now()
                                }
                                cx.notify()
                            }
                            Response::Update(s) => {
                                if this.paper.read(cx).composing()
                                    || w.has_marked_text(cx)
                                    || this.known != known
                                {
                                    return;
                                }
                                // A disconnected save may have reached the server. Keep
                                // any subsequent keystrokes (including Undo back to
                                // the old base) when that revision comes back.
                                if let Some(sent) = this.unconfirmed.take() {
                                    if s.source.as_ref() == Some(&sent) {
                                        this.known.source = s.known.source.clone();
                                        this.set_base(sent);
                                        this.saved_cursor(w, cx);
                                        if this.remote {
                                            this.invalidate()
                                        }
                                    }
                                    cx.notify();
                                }
                                this.apply(s, w, cx);
                                this.finish_automatic_turn(w, cx);
                            }
                            Response::Operation(op, result) => {
                                match (op, result) {
                                    (Operation::Previous, Reply::Snapshot(previous))
                                        if this.chatting =>
                                    {
                                        this.archive = Some((
                                            previous.chat.unwrap_or_default(),
                                            previous.inbox.unwrap_or_default(),
                                        ));
                                        this.uploads.close_preview();
                                        this.inbox = "@files".into();
                                        this.reveal_inbox(cx);
                                        w.blur(cx);
                                    }
                                    (Operation::ManageInbox(..), Reply::Accepted) => {
                                        this.uploads.organizer.selected.clear();
                                        this.uploads.organizer.review = None;
                                        this.next_sync = Instant::now();
                                        cx.notify();
                                    }
                                    (Operation::UndoRecord(_), Reply::Accepted) => {}
                                    (
                                        create @ (Operation::CreateThread
                                        | Operation::CreateResearch),
                                        Reply::Thread { thread },
                                    ) => {
                                        let index = if !thread.app().is_empty() {
                                            this.apps
                                                .iter()
                                                .position(|a| a.key == thread.app())
                                                .unwrap_or(this.active)
                                        } else {
                                            0
                                        };
                                        this.threads.retain(|t| t.key != thread.key);
                                        this.threads.insert(0, thread.clone());
                                        this.tabs.sync_archives(&this.threads);
                                        if matches!(create, Operation::CreateThread) {
                                            this.inherit_dialogue_permission(&thread.key);
                                        }
                                        this.switch(thread.key, index, w, cx);
                                        if this.foreground && is_dialogue(&this.file) {
                                            w.focus(&this.prompt.read(cx).focus_handle(cx), cx)
                                        }
                                    }
                                    (
                                        Operation::Archive(..) | Operation::CloseThread(..),
                                        Reply::Thread { mut thread },
                                    ) => {
                                        if let Some(t) =
                                            this.threads.iter_mut().find(|t| t.key == thread.key)
                                        {
                                            // Only a list response carries the live running flag.
                                            thread.running = t.running;
                                            *t = thread;
                                        }
                                        this.tabs.sync_archives(&this.threads);
                                    }
                                    (
                                        Operation::RenameThread { .. }
                                        | Operation::Develop { .. }
                                        | Operation::SetNotebook { .. }
                                        | Operation::BindProject { .. },
                                        Reply::Thread { thread },
                                    ) => {
                                        if let Some(t) =
                                            this.threads.iter_mut().find(|t| t.key == thread.key)
                                        {
                                            *t = thread;
                                        }
                                        this.rename = None;
                                        if this.foreground {
                                            w.blur(cx);
                                        }
                                    }
                                    (Operation::Save(src), Reply::Saved { revision }) => {
                                        this.unconfirmed = None;
                                        this.known.source = revision;
                                        this.set_base(src);
                                        this.status.clear();
                                        this.saved_cursor(w, cx);
                                        if this.tabs.close_after_save.take() == Some(this.editing)
                                            && !this.dirty(cx)
                                            && !this.special()
                                            && !this.chatting
                                        {
                                            this.close_tab(&file, w, cx);
                                            if this.file != file {
                                                return;
                                            }
                                        }
                                        if this.remote {
                                            this.invalidate()
                                        }
                                    }
                                    (Operation::Save(_), Reply::Conflict) => {
                                        this.unconfirmed = None;
                                        this.online = false;
                                        this.status = tr!("v3-receiving").into();
                                    }
                                    (
                                        Operation::Ask {
                                            id,
                                            permission,
                                            message,
                                            attachments,
                                            ..
                                        },
                                        Reply::Accepted,
                                    ) => {
                                        let key = this.room_key();
                                        if permission.is_some_and(|p| p.automatic()) {
                                            this.automatic_turns.insert(id.clone());
                                        }
                                        let direct = this.comments.accepted(&id, &id);
                                        this.sent_turn = Some(id);
                                        this.supplements.remove(&key);
                                        this.uploads.accept(&key, &attachments);
                                        if !attachments.is_empty() {
                                            this.uploads.close_preview();
                                            this.inbox = "@files".into();
                                        }
                                        if is_dialogue(&this.file) {
                                            if let Some(thread) =
                                                this.threads.iter_mut().find(|t| t.key == this.file)
                                            {
                                                thread.running = true;
                                            }
                                            this.last_list =
                                                Instant::now() - Duration::from_secs(5);
                                        }
                                        if !direct {
                                            this.clear_targeted(&message, w, cx)
                                        }
                                    }
                                    (Operation::Stop(_), Reply::Accepted) => {
                                        this.status.clear();
                                    }
                                    (Operation::Proposal(id), Reply::SkillProposal { source }) => {
                                        let Some(turn) = this.chat.iter().find(|t| t.id == id)
                                        else {
                                            return;
                                        };
                                        let Some(key) = turn.skill_edit else {
                                            return;
                                        };
                                        let Some(base) = turn.skill_bases.get(&key) else {
                                            return;
                                        };
                                        let original = app_skills::effective(
                                            &this.config.profile,
                                            key,
                                            this.apps[0].origin.as_ref(),
                                        );
                                        let diff = original
                                            .ok()
                                            .flatten()
                                            .filter(|s| stamp(s) == *base)
                                            .map(|s| {
                                                submission::Change::new(base, s, source.clone())
                                            });
                                        this.review = Some(Review {
                                            checkout: local_apps::selected(&this.config.profile),
                                            skill: Some((key, base.clone())),
                                            manuscript: None,
                                            id,
                                            source: input(w, cx, &source),
                                            full: diff.is_none(),
                                            diff,
                                        });
                                    }
                                    (Operation::Proposal(id), Reply::Proposal { source }) => {
                                        let Some(turn) = this.chat.iter().find(|t| t.id == id)
                                        else {
                                            return;
                                        };
                                        let manuscript =
                                            turn.document_edit.then(|| turn.manuscript.clone());
                                        let (original, digest) = if turn.document_edit {
                                            (text(&this.source, cx), &turn.manuscript)
                                        } else if is_dialogue(&this.file) && !this.research_thread()
                                        {
                                            (this.apps[0].source.clone(), &turn.base)
                                        } else {
                                            (this.apps[this.active].source.clone(), &turn.base)
                                        };
                                        let diff = (stamp(&original) == *digest).then(|| {
                                            submission::Change::new(
                                                digest,
                                                original,
                                                source.clone(),
                                            )
                                        });
                                        this.review = Some(Review {
                                            checkout: local_apps::selected(&this.config.profile),
                                            skill: None,
                                            manuscript,
                                            id,
                                            source: input(w, cx, &source),
                                            full: diff.is_none(),
                                            diff,
                                        });
                                    }
                                    (
                                        Operation::SlidesFromReading(items),
                                        Reply::Draft { file },
                                    ) => {
                                        this.tabs.draft("studio", &file);
                                        this.switch(file.clone(), 0, w, cx);
                                        if this.file == file {
                                            this.inbox = "materials".into();
                                            if let Err(err) = this
                                                .materials
                                                .update(cx, |m, cx| m.receive(items, cx))
                                            {
                                                this.status = err.to_string();
                                            } else {
                                                this.compose_request(
                                                    tr!("v3-slides-request"),
                                                    w,
                                                    cx,
                                                );
                                            }
                                        }
                                    }
                                    (Operation::CreateDraft { app, .. }, Reply::Draft { file }) => {
                                        this.tabs.draft(&app, &file);
                                        let index = this
                                            .apps
                                            .iter()
                                            .position(|a| a.key == app)
                                            .unwrap_or(0);
                                        this.switch(file, index, w, cx);
                                    }
                                    _ => this.status = tr!("v3-action-failed").into(),
                                }
                                this.next_sync = Instant::now();
                                cx.notify()
                            }
                        }
                    }
                }
            });
        })
        .detach()
    }
    fn apply(&mut self, mut s: Snapshot, w: &mut Window, cx: &mut Cx) {
        self.previous = s.previous;
        if self.tex.paired != s.tex {
            self.tex = view::TexState::default();
            self.tex.paired = s.tex;
            cx.notify();
        }
        if self.previous.is_none() && !is_dialogue(&self.file) {
            s.chat = s.chat.map(|_| vec![]);
            s.inbox = None;
            s.inbox_settings = None;
        }
        if self.known == s.known {
            if self.inbox == "@files" {
                let o = &mut self.uploads.organizer;
                let minute = o.display_time() / 60_000;
                if o.display_minute != minute {
                    o.display_minute = minute;
                    cx.notify();
                }
            }
            return;
        }
        if let Some(source) = s.source.filter(|_| self.known.source != s.known.source) {
            if !self.dirty(cx) {
                // A server receipt links exactly these two revisions. Keep
                // that single append in the editor's normal undo history.
                let appended = s.chat.as_ref().is_some_and(|chat| {
                    chat.iter().any(|t| {
                        t.manuscript == self.known.source
                            && t.journal.as_ref().is_some_and(|entry| {
                                entry.revision == s.known.source && entry.offset == self.base.len()
                            })
                    })
                });
                if appended && source.starts_with(&self.base) && text(&self.source, cx) == self.base
                {
                    let end = self.base.len();
                    self.source.update(cx, |e, cx| {
                        e.replace_range_atomically(end..end, &source[end..], w, cx);
                    });
                } else {
                    rebase(&self.source, &source, w, cx);
                }
            } else {
                let local = text(&self.source, cx);
                let parts = merge::chunks(&self.base, &local, &source);
                if parts
                    .iter()
                    .any(|c| matches!(c, merge::Merge::Conflict { .. }))
                {
                    self.conflicts = parts;
                } else {
                    let merged = parts
                        .iter()
                        .filter_map(|p| match p {
                            merge::Merge::Clean(s) => Some(s.as_str()),
                            _ => None,
                        })
                        .collect::<String>();
                    rebase(&self.source, &merged, w, cx);
                }
            }
            let opening = self.known.source.is_empty();
            self.set_base(source);
            self.known.source = s.known.source;
            self.sync_article(opening, w, cx);
            self.invalidate()
        }
        if let Some(i) = s.inputs {
            self.materials.update(cx, |m, cx| m.sync(&i, w, cx));
            self.inputs = i;
            self.known.inputs = s.known.inputs;
            self.invalidate()
        }
        // Older servers omit inbox even on a complete chat update. Never send
        // a message that an older server might accept without its files.
        if s.chat.is_some() {
            self.uploads.supported = s.inbox.is_some();
            let items = s.inbox.unwrap_or_default();
            if self.uploads.items != items && self.archive.is_none() {
                self.uploads.close_preview();
            }
            let o = &mut self.uploads.organizer;
            if self.known.chat != s.known.chat {
                o.selected.clear();
                o.review = None;
            }
            o.settings = s.inbox_settings;
            o.display_minute = o.display_time() / 60_000;
            self.uploads.items = items;
        }
        if let Some(chat) = s.chat {
            if s.earlier > self.chat.len() {
                // A tab changed while the response was in flight. Refetch
                // with a cold cursor instead of dropping any older text.
                self.known.chat.clear();
                self.known.history.clear();
                return;
            }
            self.chat.truncate(s.earlier);
            self.chat.extend(chat);
            if let Some(thread) = self.threads.iter_mut().find(|t| t.key == self.file) {
                let running = self.chat.last().is_some_and(|turn| turn.phase.active());
                if thread.running && !running {
                    // Fetch the server time promptly, even for very short turns.
                    self.last_list = Instant::now() - Duration::from_secs(5);
                }
                thread.running = running;
            }
            self.confirm_supplement(w, cx);
            self.known.chat = s.known.chat;
            self.known.history = s.known.history;
        }
        if let Some(app) = s.app {
            if self.vm.is_some()
                && self.app_reply.is_none()
                && self.app_dirty(cx).is_none()
                && self.app_event.is_none()
            {
                self.app_state = app;
                self.known.app = s.known.app;
                self.resume = true;
            }
        }
        cx.notify();
    }
    pub fn resolve(&mut self, remote: bool, w: &mut Window, cx: &mut Cx) {
        if let Some(chunk) = self
            .conflicts
            .iter_mut()
            .find(|c| matches!(c, merge::Merge::Conflict { .. }))
        {
            if let merge::Merge::Conflict {
                local,
                remote: other,
            } = chunk
            {
                *chunk = merge::Merge::Clean(if remote { other } else { local }.clone())
            }
        }
        if self
            .conflicts
            .iter()
            .all(|c| matches!(c, merge::Merge::Clean(_)))
        {
            let result = self
                .conflicts
                .drain(..)
                .filter_map(|c| match c {
                    merge::Merge::Clean(s) => Some(s),
                    _ => None,
                })
                .collect::<String>();
            rebase(&self.source, &result, w, cx);
            self.sync_article(false, w, cx);
            self.invalidate()
        }
        cx.notify()
    }
    pub(super) fn go_page(&mut self, i: usize, w: &mut Window, cx: &mut Cx) {
        self.source_jump = None;
        self.page = i;
        if !self.paper.update(cx, |p, cx| p.jump(i, w, cx)) {
            self.invalidate()
        }
    }

    pub(super) fn draw_nearby(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.source_jump.is_some() {
            self.locate_cursor(w, cx);
            return;
        }
        enum Update {
            Resize(paper::Raster),
            Neighbour(paper::Page),
        }
        let Some((revision, index, width, resize)) = self.paper.read(cx).page_job() else {
            self.load_peek(w, cx);
            self.load_reference_page(w, cx);
            return;
        };
        let Some(mut renderer) = self.render.take() else {
            return;
        };
        renderer.canvas.tone = paper::Tone::current(cx);
        let id = self.draw_id;
        let sheet = self.sheet;
        cx.spawn_in(w, async move |view, cx| {
            let (renderer, result) = smol::unblock(move || {
                let result = if resize && renderer.canvas.base(index) == Some(revision) {
                    renderer
                        .canvas
                        .resize(index, width, sheet)
                        .map(Update::Resize)
                } else {
                    renderer
                        .adjacent(revision, index, width)
                        .map(Update::Neighbour)
                };
                (renderer, result)
            })
            .await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.render = Some(renderer);
                if id != this.draw_id || this.redraw {
                    return;
                }
                if result.is_err() && this.render.as_ref().is_some_and(|r| !r.has_preview()) {
                    this.invalidate();
                    return;
                }
                let ok = result.is_ok();
                this.paper.update(cx, |p, cx| match result {
                    Ok(Update::Resize(image)) if this.page == index => {
                        p.replace_image(image, w, cx)
                    }
                    Ok(Update::Resize(_)) => (),
                    Ok(Update::Neighbour(page)) => p.remember(page, w, cx),
                    Err(_) => p.page_failed(index),
                });
                if ok
                    && this.foreground
                    && this.panes.paper()
                    && !this.paper.read(cx).composing()
                    && !w.has_marked_text(cx)
                {
                    this.draw_nearby(w, cx);
                }
            });
        })
        .detach();
    }

    fn preview(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(mut renderer) = self.render.take() else {
            return;
        };
        let request = engine::Draw {
            width_px: self.paper.read(cx).width_px(),
            tone: paper::Tone::current(cx),
            file: self.file.clone(),
            source: text(&self.source, cx),
            page: self.page,
            remote: self.remote,
            revision: self.known.source.clone(),
            inputs: if self.remote {
                Files::new()
            } else {
                self.inputs.clone()
            },
        };
        let id = self.draw_id;
        let requested_page = request.page;
        let editing = self.paper.read(cx).editing_point(w, cx);
        self.redraw = false;
        cx.spawn_in(w, async move |view, cx| {
            let (renderer, result, destination) = smol::unblock(move || {
                let r = renderer.draw(&request);
                // Replacing a selection across a page break may leave the
                // caret on a completely different sheet. No extra request
                // is needed when the new map already contains the caret.
                let destination = editing.and_then(|(head, _)| {
                    let page = r.as_ref().ok()?;
                    if !page.needs_location(head) {
                        return None;
                    }
                    let site = renderer.locate(head).ok()??;
                    (site.valid(page.count) && site.page != page.index).then_some(site.page)
                });
                (renderer, r, destination)
            })
            .await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.render = Some(renderer);
                if id != this.draw_id {
                    return;
                }
                match result {
                    Ok(page) => {
                        // A cached jump does not change the document's draw
                        // id. An earlier typesetting request (e.g. from Undo)
                        // must not reset the chosen sheet or consume its focus.
                        if this.page != requested_page && this.page != page.index {
                            this.invalidate();
                            return;
                        }
                        let repair = this.layout_error.is_some() && !this.paper.read(cx).mapped(cx);
                        let start = ((this.pages == 0 && w.focused(cx).is_none())
                            || (repair && this.source.read(cx).focus_handle(cx).is_focused(w)))
                            && this.foreground
                            && !this.panes.code()
                            && !this.dialogue()
                            && !this.special()
                            && !w.has_active_dialog(cx)
                            && !w.has_marked_text(cx);
                        this.layout_error = None;
                        this.page = page.index;
                        this.pages = page.count;
                        this.sheet = (page.width_pt, page.height_pt);
                        let follow = this.foreground
                            && this.panes.paper()
                            && editing.is_some()
                            && this.paper.read(cx).editing_point(w, cx) == editing;
                        let index = this.render.as_ref().unwrap().index.clone();
                        this.paper.update(cx, |p, cx| {
                            p.show_edition(page, &index.revision, w, cx);
                            if start {
                                p.focus_paper(w, cx);
                            } else if follow {
                                p.follow_edit();
                            }
                        });
                        this.install_navigation(index, w, cx);
                        if let Some(index) = destination.filter(|_| follow) {
                            this.go_page(index, w, cx);
                        }
                        if this.foreground && this.panes.paper() && this.source_jump.is_some() {
                            this.locate_cursor(w, cx);
                        }
                    }
                    Err(e) => {
                        if e.downcast_ref::<std::io::Error>().is_some() {
                            this.retry_preview = Some(Instant::now() + Duration::from_secs(2));
                        }
                        this.layout_error =
                            Some(view::PaperError::new(format!("{e:#}"), &this.file, id));
                    }
                }
                cx.notify();
            });
        })
        .detach()
    }

    fn app_editors(&self) -> Vec<(&str, &str)> {
        let mut nodes = self.frame.screen.iter().collect::<Vec<_>>();
        let mut values = vec![];
        while let Some(node) = nodes.pop() {
            if let Node::Editor {
                id,
                value,
                action: Some(_),
            } = node
            {
                values.push((id.as_str(), value.as_str()))
            }
            nodes.extend(node.children());
        }
        values
    }
    pub fn changed_fields(&self, cx: &Cx) -> Vec<(String, String)> {
        self.app_editors()
            .into_iter()
            .filter_map(|(id, v)| {
                let input = self.app_inputs.get(id)?;
                (input.read(cx).text() != v).then(|| (id.into(), text(input, cx)))
            })
            .collect()
    }
    pub fn app_dirty(&self, cx: &Cx) -> Option<(String, String)> {
        self.app_editors().into_iter().find_map(|(id, v)| {
            let input = self.app_inputs.get(id)?;
            (input.read(cx).text() != v).then(|| (id.into(), text(input, cx)))
        })
    }
    fn run_app(&mut self, w: &mut Window, cx: &mut Cx) {
        let changed = self.changed_fields(cx);
        let mut submitted = None;
        let (req, change) = if self.resume {
            self.resume = false;
            (
                engine::resume(&self.apps[self.active].source, &self.app_state),
                false,
            )
        } else if let Some((id, value)) = changed.first() {
            submitted = Some(id);
            (
                json!({"op":"edit","revision":self.frame.revision,"id":id,"value":value}),
                true,
            )
        } else if let Some(mut r) = self.app_event.take() {
            r["revision"] = json!(self.frame.revision);
            (r, true)
        } else {
            return;
        };
        let mut vm = self.vm.take().unwrap();
        let mut remote = self.config.endpoint.connection();
        let (file, base, app_id) = (
            self.file.clone(),
            self.known.app.clone(),
            self.apps[self.active].key.clone(),
        );
        let replaceable = self
            .app_inputs
            .iter()
            .filter(|(k, _)| submitted == Some(*k) || !changed.iter().any(|(id, _)| id == *k))
            .map(|(k, v)| (k.clone(), text(v, cx)))
            .collect();
        cx.spawn_in(w, async move |view, cx| {
            let (vm, result) = smol::unblock(move || {
                let run = (|| -> Result<_> {
                    let frame = vm.run(req)?;
                    let mut rev = base.clone();
                    if change {
                        let r = remote.call(Request::State {
                            file,
                            base,
                            app_id,
                            state: frame.state.clone(),
                        })?;
                        ensure!(!matches!(r, Reply::Conflict), tr!("v3-note-conflict"));
                        let Reply::Saved { revision } = r else {
                            bail!(tr!("v3-save-failed"))
                        };
                        rev = revision;
                    }
                    Ok((frame, rev))
                })();
                (vm, run)
            })
            .await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.vm = Some(vm);
                let reply = AppReply {
                    result,
                    replaceable,
                };
                if this.paper.read(cx).composing() || w.has_marked_text(cx) {
                    this.app_reply = Some(reply)
                } else {
                    this.apply_app(reply, w, cx)
                }
            });
        })
        .detach()
    }
    fn apply_app(&mut self, reply: AppReply, w: &mut Window, cx: &mut Cx) {
        match reply.result {
            Ok((frame, rev)) => {
                self.known.app = rev;
                self.app_error.clear();
                self.app_state = frame.state.clone();
                self.frame = frame;
                self.remember_tools();
                let values = self
                    .app_editors()
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    .collect::<Vec<_>>();
                for (id, value) in values {
                    if let Some(e) = self.app_inputs.get(&id) {
                        if reply.replaceable.get(&id) == Some(&text(e, cx)) {
                            rebase(e, &value, w, cx);
                        }
                    } else {
                        let e = input(w, cx, &value);
                        cx.subscribe(&e, |this, _, ev: &InputEvent, cx| {
                            if matches!(ev, InputEvent::Change) {
                                this.editing = Instant::now();
                                cx.notify();
                            }
                        })
                        .detach();
                        self.app_inputs.insert(id, e);
                    }
                }
            }
            Err(e) => {
                self.app_event = None;
                self.app_error = format!("{e:#}");
            }
        }
        cx.notify();
    }
}
