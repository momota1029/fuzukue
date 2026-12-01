use std::collections::{BTreeMap, HashMap, HashSet};

use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::{
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        scroll::ScrollableElement as _,
        v_flex, ActiveTheme as _, Sizable as _,
    },
    div,
    prelude::*,
    px, AnyElement, Context, Entity, FocusHandle, Focusable as _, KeyDownEvent,
    ScrollHandle, SharedString, Window,
};
use fuzukue_proto::{ClientMsg, SidebarThreadActivity, ThreadView, WorkspaceDirectory, WorkspaceEntry, WorkspaceInfo, WorkspaceKind};

use crate::{chat::{WorkspaceChatPreview, WorkspaceTranscriptPosition}, composing, icons::Symbol, Workbench};

const WORKSPACE_CHAT_PREVIEW_LIMIT: usize = 6;

#[derive(Default)]
pub(super) struct SidebarListing {
    pub threads: Vec<ThreadView>,
    pub loaded: bool,
    pub activity: BTreeMap<String, SidebarThreadActivity>,
    pub error: Option<String>,
}

struct WorkspaceNavigation {
    workspace: String,
    manuscript: Option<String>,
    thread: Option<String>,
    open: Box<dyn FnOnce(&mut Workbench, &mut Window, &mut Context<Workbench>)>,
}

#[derive(Default)]
pub(super) struct SavedWorkspace {
    pub sidebar: crate::sidebar::WorkspaceItems,
    pub materials: crate::materials::Materials,
    pub tabs: Vec<fuzukue_proto::TabView>,
    pub files: crate::file_browser::Files,
    pub source: crate::source::SourcePane,
    pub source_cards: crate::source_cards::SourceCards,
    editing: Option<crate::source::card::CardFileEditor>,
    card_editor: Option<crate::paper_edit::CardEditor>,
    question_drafts: HashMap<String, Entity<crate::chat_question::QuestionCard>>,
    positions: HashMap<String, WorkspaceTranscriptPosition>,
    chat_preview: Option<WorkspaceChatPreview>,
    git_branch: Option<String>,
}

#[derive(Default)]
pub(super) struct WorkspaceState {
    pub active: Option<String>,
    pub entries: Vec<WorkspaceInfo>,
    pub(super) closed: HashSet<String>,
    pub pending: bool,
    switching_to: Option<String>,
    chat_preview: Option<WorkspaceChatPreview>,
    pending_draft_inbox: Option<String>,
    pending_navigation: Option<WorkspaceNavigation>,
    pub(super) switch_timing: Option<crate::switch_timing::Switch>,
    git_after_manuscript: bool,
    pub(super) pending_thread: Option<(String, String)>,
    pub sidebar_listings: HashMap<String, SidebarListing>,
    pub saved: HashMap<String, SavedWorkspace>,
    last_thread: HashMap<String, String>,
    replay_positions: HashMap<String, WorkspaceTranscriptPosition>,
    browser: Option<Browser>,
    next_request: u64,
    error: Option<SharedString>,
}

struct Browser {
    input: Entity<InputState>,
    focus: FocusHandle,
    previous_focus: Option<FocusHandle>,
    scroll: ScrollHandle,
    directory: Option<WorkspaceDirectory>,
    loading: Option<u64>,
    hidden: bool,
    selected: Option<usize>,
    create: Option<CreateForm>,
}

struct CreateForm {
    name: Entity<InputState>,
    kind: WorkspaceKind,
    pending: Option<u64>,
}

const KINDS: [(WorkspaceKind, &str); 4] = [
    (WorkspaceKind::Research, "workspace-research"),
    (WorkspaceKind::Software, "workspace-software"),
    (WorkspaceKind::Paper, "workspace-paper"),
    (WorkspaceKind::Empty, "workspace-empty"),
];

fn child_path(parent: &str, name: &str) -> String {
    format!("{parent}/{name}/")
}

fn newly_selected(previous: Option<usize>, next: usize) -> Option<usize> {
    (previous != Some(next)).then_some(next)
}

impl WorkspaceState {
    pub(super) fn replace_entries(&mut self, mut entries: Vec<WorkspaceInfo>) {
        let ranks: std::collections::HashMap<_, _> = self.entries.iter().enumerate()
            .map(|(index, entry)| (entry.id.as_str(), index)).collect();
        // Reconnects to older servers may change their sort order on every selection.
        entries.sort_by_key(|entry| ranks.get(entry.id.as_str()).copied().unwrap_or(usize::MAX));
        self.entries = entries;
    }

    pub(super) fn current(&self) -> Option<&WorkspaceInfo> {
        self.entries
            .iter()
            .find(|entry| Some(&entry.id) == self.active.as_ref())
    }
}

impl Workbench {
    pub(super) fn workspace_selected(
        &mut self,
        id: String,
        replay: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !replay || self.workspaces.active.as_ref() != Some(&id) {
            self.workspaces.closed.remove(&id);
        }
        let changed = self.workspaces.active.as_ref().is_some_and(|previous| previous != &id);
        // An explicit switch can also require a full server replay.
        let revisit = self.workspaces.switching_to.as_ref() == Some(&id) && changed;
        let cached_manuscript = self.workspaces.saved.get(&id).filter(|_| revisit)
            .and_then(|saved| self.cached_workspace_manuscript(&id, saved)
                .filter(|root| saved.source_cards.has_ready_book(root)))
            .map(str::to_owned);
        let preview_thread = revisit.then(|| self.pending_workspace_composer()
            .map(|(_, thread)| thread.to_owned())).flatten();
        let keep_composer = preview_thread.as_ref().is_some_and(|thread| {
            self.composer_shows(&id, thread, self.connection_epoch + 1)
        });
        if changed || replay {
            self.record_composer_text(cx);
            self.flush_composer_drafts();
            if let Some(previous) = self.workspaces.active.clone() {
                if changed {
                    self.remember_focused_workspace_expansion(&previous);
                }
                if self.threads_loaded {
                    let activity = self.threads.iter().map(|thread| {
                        let (running, waiting) = self.sidebar_thread_status(None, &thread.id, cx);
                        (thread.id.clone(), SidebarThreadActivity {
                            running,
                            waiting,
                            needs_input: self.thread_needs_input(&thread.id, cx),
                            has_plan: self.thread_info.plans.contains_key(&thread.id),
                            background_wait_only: self.sidebar_background_wait_only(None, &thread.id, cx),
                        })
                    }).collect();
                    self.workspaces.sidebar_listings.insert(previous.clone(), SidebarListing {
                        threads: self.threads.clone(), loaded: true, activity, error: None,
                    });
                }
                self.suspend_workspace(previous, cx);
            }
        }
        self.workspaces.switching_to = None;
        self.workspaces.chat_preview = None;
        self.load_sidebar_preferences();
        let previous = self.workspaces.active.replace(id.clone());
        let first = previous.is_none();
        self.http.select_workspace(Some(id.clone()));
        self.out.select_workspace(Some(id.clone()));
        if let Some(previous) = previous.filter(|previous| replay || previous != &id) {
            self.workspaces
                .last_thread
                .insert(previous, self.active.clone());
            self.clear_workspace(keep_composer, window, cx);
            self.connection_epoch += 1;
            self.restore_workspace(&id, revisit, window, cx);
            let clicked = self.workspaces.pending_thread.as_ref()
                .filter(|(workspace, _)| workspace == &id)
                .map(|(_, session)| session);
            let last = self.workspaces.last_thread.get(&id)
                .filter(|thread| !self.thread_row_closed(None, thread));
            if let Some(thread) = clicked.or(preview_thread.as_ref()).or(last).cloned() {
                self.switch_session(thread, cx);
            }
        }
        self.load_workspace_materials(&id);
        let manuscript = if self.protocol >= fuzukue_proto::SOURCE_CARDS_BOOKMARK_PROTOCOL && (first || changed || replay) {
            self.pending_workspace_manuscript(&id).or_else(|| {
                if self.workspaces.pending_navigation.is_none() && self.workspaces.pending_thread.is_none() {
                    self.pending_restored_manuscript()
                } else {
                    None
                }
            }).map(str::to_owned)
        } else {
            None
        };
        // The acknowledged workspace now scopes this read-only request.
        if let Some(path) = &manuscript {
            self.resolve_tex_source(path.clone(), None);
            self.show_early_manuscript(path, window, cx);
        }
        self.workspaces.pending = false;
        if let Some(timing) = &self.workspaces.switch_timing {
            timing.mark("workspace_selected_applied");
        }
        if let Some(root) = &cached_manuscript {
            self.revalidate_workspace_manuscript(root, cx);
        }
        self.subscribe_workspace_sidebars();
        self.close_workspace_browser(window, cx);
        self.workspaces.error = None;
        // Request full Git status on demand for a cached book. Its reply can
        // occupy the switch connection long after the manuscript is ready.
        self.workspaces.git_after_manuscript = manuscript.is_some() && cached_manuscript.is_none();
        if self.workspaces.git_after_manuscript {
            // Git status can send a large frame on the same connection as the book.
            // Refresh after the first body, with a fallback for raw source and errors.
            let epoch = self.connection_epoch;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                let _ = this.update(cx, |this, _| {
                    if this.connection_epoch == epoch {
                        this.finish_manuscript_git_refresh();
                    }
                });
            }).detach();
        } else if cached_manuscript.is_none() {
            self.refresh_workspace_git();
        }
        self.resume_workspace_link(&id, cx);
        if let Some((_, target)) = self
            .workshop
            .pending_navigation
            .take()
            .filter(|(workspace, _)| workspace == &id)
        {
            self.open_workshop_target(target, cx);
        }
        if self.workspaces.pending_draft_inbox.take().as_ref() == Some(&id) {
            self.show_workspace_request_inbox(cx);
        }
        if first && self.auto_prompt.is_some() {
            let _ = self.out.send(ClientMsg::NewThread);
        }
    }

    pub(super) fn workspace_git_changed(&mut self) {
        if !self.workspaces.git_after_manuscript {
            self.refresh_workspace_git();
        }
    }

    pub(super) fn finish_manuscript_git_refresh(&mut self) {
        if std::mem::take(&mut self.workspaces.git_after_manuscript) {
            self.refresh_workspace_git();
        }
    }

    fn suspend_workspace(&mut self, id: String, cx: &mut Context<Self>) {
        self.flush_materials(cx);
        self.close_sidebar_menu(cx);
        let mut positions = std::mem::take(&mut self.workspaces.replay_positions);
        for id in &self.recent_transcripts {
            if let Some(position) = self.chats.get_mut(id).and_then(|chat| chat.take_workspace_transcript_position()) {
                positions.insert(id.clone(), position);
            }
        }
        self.park_pdf();
        for pdf in &mut self.cached_pdfs {
            if pdf.workspace.as_ref() == Some(&id) {
                pdf.refresh = true;
            }
        }
        let source = self.suspend_source(cx);
        self.clear_early_manuscript();
        self.source_cards.suspend();
        let saved = SavedWorkspace {
            sidebar: self.take_workspace_items(),
            materials: std::mem::take(&mut self.materials),
            tabs: self.tabs.clone(),
            files: self.files.take_workspace_items(),
            source,
            source_cards: std::mem::take(&mut self.source_cards),
            editing: self.editing.take(),
            card_editor: self.card_editor.take(),
            question_drafts: std::mem::take(&mut self.question_drafts),
            positions,
            chat_preview: self.chats.get(&self.active).and_then(|chat| chat.workspace_preview(&self.active)),
            git_branch: self.thread_info.git.branch_indicator(),
        };
        self.workspaces.saved.insert(id, saved);
        let mut previews = self.workspaces.saved.values_mut().filter_map(|saved| {
            let cached_at = saved.chat_preview.as_ref()?.cached_at;
            Some((cached_at, &mut saved.chat_preview))
        }).collect::<Vec<_>>();
        if previews.len() > WORKSPACE_CHAT_PREVIEW_LIMIT {
            previews.sort_unstable_by_key(|(cached_at, _)| *cached_at);
            if let Some((_, oldest)) = previews.first_mut() {
                **oldest = None;
            }
        }
    }

    fn restore_workspace(&mut self, id: &str, revisit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut saved) = self.workspaces.saved.remove(id) {
            if revisit && self.cached_workspace_chat(id, &saved).is_some() {
                self.workspaces.chat_preview = saved.chat_preview.take();
            }
            self.thread_info.git.cached_branch = saved.git_branch;
            self.restore_workspace_items(saved.sidebar);
            self.restore_workspace_materials(saved.materials);
            self.tabs = saved.tabs;
            self.files.restore_workspace_items(saved.files);
            self.restore_source(saved.source, window, cx);
            self.source_cards = saved.source_cards;
            let show_cached = self.workspaces.pending_navigation.is_none()
                || (self.protocol >= fuzukue_proto::SOURCE_CARDS_BOOKMARK_PROTOCOL
                    && self.pending_workspace_manuscript(id).is_some_and(|path| self.source.active_path() == Some(path)));
            if self.workspaces.pending_thread.is_none() && show_cached {
                self.restore_cached_manuscript();
            }
            self.editing = saved.editing;
            self.card_editor = saved.card_editor;
            self.question_drafts = saved.question_drafts;
            self.workspaces.replay_positions = saved.positions;
        }
    }

    fn cached_workspace_chat<'a>(&self, id: &str, saved: &'a SavedWorkspace) -> Option<&'a WorkspaceChatPreview> {
        let preview = saved.chat_preview.as_ref()?;
        if self.thread_row_closed(Some(id), &preview.session) { return None; }
        let selected = match &self.workspaces.pending_thread {
            Some((workspace, session)) => workspace == id && session == &preview.session,
            None => self.workspaces.pending_navigation.is_none() && saved.materials.conversation_selected(),
        };
        selected.then_some(preview)
    }

    pub(super) fn pending_workspace_chat(&self) -> Option<(&str, &WorkspaceChatPreview)> {
        let id = self.workspaces.switching_to.as_deref()?;
        Some((id, self.cached_workspace_chat(id, self.workspaces.saved.get(id)?)?))
    }

    pub(super) fn pending_workspace_composer(&self) -> Option<(&str, &str)> {
        let id = self.workspaces.switching_to.as_deref()?;
        let saved = self.workspaces.saved.get(id)?;
        if let Some(preview) = self.cached_workspace_chat(id, saved) {
            return Some((id, &preview.session));
        }
        let root = self.cached_workspace_manuscript(id, saved)?;
        if !saved.source_cards.has_visible_preview(root) {
            return None;
        }
        let thread = self.workspaces.pending_navigation.as_ref()
            .filter(|navigation| navigation.workspace == id)
            .and_then(|navigation| navigation.thread.as_ref())
            .or_else(|| self.workspaces.last_thread.get(id))
            .filter(|thread| !thread.is_empty() && !self.thread_row_closed(Some(id), thread))?;
        Some((id, thread))
    }

    pub(super) fn workspace_chat_preview(&self) -> Option<&WorkspaceChatPreview> {
        if self.workspaces.switching_to.is_some() {
            return self.pending_workspace_chat().map(|(_, preview)| preview);
        }
        self.workspaces.chat_preview.as_ref()
    }

    pub(super) fn workspace_composer_held(&self) -> bool {
        self.workspaces.switching_to.is_some() || self.workspaces.chat_preview.is_some()
    }

    fn cached_workspace_manuscript<'a>(&self, id: &str, saved: &'a SavedWorkspace) -> Option<&'a str> {
        if self.workspaces.pending_thread.is_some() {
            return None;
        }
        let path = match &self.workspaces.pending_navigation {
            Some(_) => self.pending_workspace_manuscript(id)?,
            None => saved.materials.revisited_manuscript()?,
        };
        let root = &saved.source.tex.document(path)?.root;
        (saved.materials.manuscript_cards_selected(root)
            && !self.shared_material_closed(Some(id), &crate::materials::Material::tex(path), &saved.tabs))
            .then_some(root)
    }

    pub(super) fn render_workspace_manuscript_revisit(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some(id) = self.workspaces.switching_to.as_deref() {
            let saved = self.workspaces.saved.get(id)?;
            let root = self.cached_workspace_manuscript(id, saved)?;
            return self.render_workspace_manuscript_preview(&saved.source_cards, root, cx);
        } else if self.receiving_backlog && !self.source_cards_visible() {
            // The saved book has been moved into the selected workspace. The
            // ordinary navigation will activate the material after thread sync.
            let path = self.pending_workspace_manuscript(self.workspaces.active.as_deref()?)?;
            let root = &self.source.tex.document(path)?.root;
            if self.manuscript_cards_selected(root) {
                return self.render_workspace_manuscript_preview(&self.source_cards, root, cx);
            }
        }
        None
    }

    pub(super) fn navigate_workspace(
        &mut self, id: Option<String>, action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.navigate_workspace_with_manuscript(id, None, None, action, window, cx);
    }

    pub(super) fn navigate_workspace_with_manuscript(
        &mut self, id: Option<String>, manuscript: Option<String>, thread: Option<String>,
        action: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        if let Some(id) = id.filter(|id| Some(id) != self.workspaces.active.as_ref()) {
            if !self.workspaces.pending {
                self.switch_workspace(id.clone(), cx);
                if self.workspaces.pending {
                    self.workspaces.pending_navigation = Some(WorkspaceNavigation {
                        workspace: id, manuscript, thread, open: Box::new(action),
                    });
                }
            }
        } else {
            action(self, window, cx);
        }
    }

    fn pending_workspace_manuscript(&self, id: &str) -> Option<&str> {
        let navigation = self.workspaces.pending_navigation.as_ref()?;
        (navigation.workspace == id).then_some(navigation.manuscript.as_deref()).flatten()
    }

    pub(super) fn select_workspace_thread(
        &mut self, workspace: Option<String>, session: String, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(workspace) = workspace.or_else(|| self.workspaces.active.clone()) else {
            self.select_sidebar_thread(session, window, cx);
            return;
        };
        self.record_composer_text(cx);
        self.workspaces.pending_navigation = None;
        self.workspaces.pending_thread = Some((workspace, session));
        self.finish_workspace_thread_selection(window, cx);
        cx.notify();
    }

    fn finish_workspace_thread_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspaces.pending {
            return;
        }
        let Some((workspace, session)) = self.workspaces.pending_thread.clone() else { return };
        if self.workspaces.active.as_ref() != Some(&workspace) {
            // Finish the in-flight switch before sending the latest request.
            if self.workspaces.closed.contains(&workspace) {
                self.workspaces.pending_thread = None;
            } else {
                self.switch_workspace(workspace, cx);
                if !self.workspaces.pending {
                    self.workspaces.pending_thread = None;
                }
            }
        } else if !self.receiving_backlog && self.threads_loaded {
            self.workspaces.pending_thread = None;
            if self.threads.iter().any(|thread| thread.id == session) {
                self.select_sidebar_thread(session, window, cx);
            }
        }
    }

    pub(super) fn finish_workspace_navigation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_workspace_thread_selection(window, cx);
        if !self.receiving_backlog && self.workspaces.chat_preview.as_ref().is_some_and(|preview| {
            self.active != preview.session || self.right != crate::RightPane::None
                || !self.threads.iter().any(|thread| thread.id == preview.session)
                || !self.chats.get(&self.active).is_some_and(|chat| chat.workspace_preview_refreshing())
        }) {
            self.workspaces.chat_preview = None;
        }
        if !self.receiving_backlog && self.threads_loaded && self.workspaces.pending_navigation.as_ref()
            .is_some_and(|navigation| Some(&navigation.workspace) == self.workspaces.active.as_ref())
        {
            let navigation = self.workspaces.pending_navigation.take().unwrap();
            if let Some(timing) = &self.workspaces.switch_timing {
                timing.mark("workspace_navigation_ready");
            }
            (navigation.open)(self, window, cx);
        }
    }

    pub(super) fn restore_replay_positions(&mut self) {
        let ids: Vec<_> = self.workspaces.replay_positions.keys()
            .filter(|id| self.chats.contains_key(*id)).cloned().collect();
        for id in ids {
            self.restore_workspace_thread_position(&id);
        }
    }

    pub(super) fn restore_workspace_thread_position(&mut self, id: &str) {
        if !self.receiving_backlog {
            if let Some(position) = self.workspaces.replay_positions.remove(id) {
                self.chats.get_mut(id).unwrap().restore_workspace_transcript_position(position, self.transcripts.scoped);
            }
        }
    }

    pub(super) fn workspace_error(&mut self, message: String) {
        if let Some(timing) = self.workspaces.switch_timing.take() {
            timing.mark("workspace_switch_failed");
        }
        self.pending_workspace_link = None;
        self.workshop.pending_navigation = None;
        self.workspaces.pending_draft_inbox = None;
        self.workspaces.pending_navigation = None;
        if self.workspaces.pending_thread.as_ref()
            .is_some_and(|(workspace, _)| self.workspaces.active.as_ref() != Some(workspace))
        {
            self.workspaces.pending_thread = None;
        }
        self.workspaces.pending = false;
        self.workspaces.switching_to = None;
        self.workspaces.chat_preview = None;
        self.workspaces.error = Some(message.into());
    }

    pub(super) fn switch_workspace_slot(&mut self, index: usize, cx: &mut Context<Self>) {
        // The server lists workspaces by recency, which changes after every switch.
        let mut entries: Vec<_> = self.workspaces.entries.iter().collect();
        entries.sort_unstable_by(|a, b| (&a.title, &a.id).cmp(&(&b.title, &b.id)));
        if let Some(entry) = entries.get(index) {
            self.switch_workspace(entry.id.clone(), cx);
        }
    }

    pub(super) fn switch_workspace(&mut self, id: String, cx: &mut Context<Self>) {
        if self.workspaces.active.as_ref() != Some(&id) && !self.workspaces.pending {
            self.record_composer_text(cx);
            self.request_workspace(ClientMsg::SwitchWorkspace { id: id.clone() }, cx);
            if self.workspaces.pending && matches!(self.status, crate::ConnectionStatus::Connected) {
                self.workspaces.switching_to = Some(id);
            }
        }
    }

    pub(super) fn open_other_workspace_request_inbox(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.workspaces.pending {
            self.switch_workspace(id.clone(), cx);
            if self.workspaces.pending {
                self.workspaces.pending_draft_inbox = Some(id);
            }
        }
    }

    fn request_workspace(&mut self, message: ClientMsg, cx: &mut Context<Self>) {
        if self.source.save_in_progress() || self.translation_save_request.is_some()
            || self.editing.as_ref().is_some_and(|editor| editor.save_in_progress())
            || self.card_editor.as_ref().is_some_and(|editor| editor.save_in_progress())
        {
            self.workspace_error(tr!("workspace-finish-edits-before-switching").into());
            cx.notify();
            return;
        }
        self.workspaces.chat_preview = None;
        self.workspaces.switch_timing = crate::switch_timing::Switch::start();
        self.workspaces.pending = match message {
            ClientMsg::SwitchWorkspace { id } if matches!(self.status, crate::ConnectionStatus::Reconnecting(_)) => {
                self.connection.reconnect_to_workspace(id)
            }
            message => self.out.send(message).is_ok(),
        };
        self.workspaces.error =
            (!self.workspaces.pending).then(|| tr!("workspace-cannot-send-request-to-server").into());
        cx.notify();
    }

    fn request_open_workspace(&mut self, path: String, cx: &mut Context<Self>) {
        if !path.trim().is_empty() && !self.workspaces.pending {
            self.request_workspace(ClientMsg::OpenWorkspace { path }, cx);
        }
    }

    pub(super) fn active_workspace_closed(&self) -> bool {
        self.workspaces.active.as_ref().is_some_and(|id| self.workspaces.closed.contains(id))
    }

    pub(super) fn workspace_navigation_error(&self) -> Option<SharedString> {
        self.workspaces.error.clone()
    }

    pub(super) fn workspace_new_thread_button(
        &self, workspace: Option<&str>, cx: &Context<Self>,
    ) -> impl IntoElement {
        let id = workspace.map_or_else(|| "new-thread".to_owned(), |id| format!("workspace-new-thread-{id}"));
        let workspace = workspace.map(str::to_owned);
        crate::sidebar::tree_row_button(id, Symbol::Plus, tr!("menu-new-thread"), cx)
            .disabled(self.workspaces.pending)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.navigate_workspace(workspace.clone(), |this, _, cx| {
                    this.sidebar.mobile_open = false;
                    let _ = this.out.send(ClientMsg::NewThread);
                    cx.notify();
                }, window, cx);
            }))
    }


}

pub(super) fn workspace_path_hint(entry: &WorkspaceInfo) -> Option<&str> {
    entry.path.rsplit('/').next().filter(|tail| *tail != entry.title)
}

impl Workbench {
    pub(super) fn open_workspace_browser(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.protocol < 11 || self.workspaces.pending || self.workspaces.browser.is_some() {
            return;
        }
        self.close_palette(window, cx);
        let input = cx.new(|cx| InputState::new(window, cx).default_value(path.to_owned()));
        cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } if !composing(&input, window, cx) => {
                    let path = input.read(cx).value().to_string();
                    if this.protocol >= 15 {
                        this.browse_workspace(path, window, cx);
                    } else {
                        this.request_open_workspace(path, cx);
                    }
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();
        let focus = cx.focus_handle();
        let previous_focus = window.focused(cx);
        focus.focus(window, cx);
        self.workspaces.browser = Some(Browser {
            input,
            focus,
            previous_focus,
            scroll: ScrollHandle::new(),
            directory: None,
            loading: None,
            hidden: false,
            selected: None,
            create: None,
        });
        self.workspaces.error = None;
        if self.protocol >= 15 {
            self.browse_workspace(path.to_owned(), window, cx);
        } else if let Some(browser) = &self.workspaces.browser {
            browser.input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_workspace_browser(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(browser) = self.workspaces.browser.take() else {
            return false;
        };
        if let Some(previous) = browser.previous_focus {
            previous.focus(window, cx);
        }
        self.workspaces.error = None;
        cx.notify();
        true
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn browsed_workspace_path(&self) -> Option<&str> {
        self.workspaces
            .browser
            .as_ref()?
            .directory
            .as_ref()
            .map(|d| d.path.as_str())
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn shot_workspace_path_input(&self) -> Option<&Entity<InputState>> {
        self.workspaces.browser.as_ref().map(|browser| &browser.input)
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn shot_workspace_browser_state(&self) -> String {
        let pending = self.workspaces.browser.as_ref().and_then(|browser| browser.loading);
        format!(
            "protocol={}, folder={:?}, pending browse={pending:?}, workspace error={:?}",
            self.protocol,
            self.browsed_workspace_path(),
            self.workspaces.error,
        )
    }

    #[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
    pub(super) fn workspace_browser_scroll(&self) -> gpui_kit::Pixels {
        self.workspaces.browser.as_ref().unwrap().scroll.offset().y
    }

    pub(super) fn workspace_browser_open(&self) -> bool {
        self.workspaces.browser.is_some()
    }

    pub(super) fn workspace_browser_disconnected(&mut self) {
        if let Some(browser) = &mut self.workspaces.browser {
            browser.loading = None;
            if let Some(form) = &mut browser.create {
                form.pending = None;
            }
            self.workspaces.error = Some(tr!("workspace-disconnected-from-server").into());
        }
        self.workspaces.pending_navigation = None;
        self.workspaces.pending_thread = None;
        self.workspaces.pending = false;
        self.workspaces.switching_to = None;
        self.workspaces.chat_preview = None;
    }

    fn browse_workspace(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(browser) = self.workspaces.browser.as_mut() else {
            return;
        };
        if self.workspaces.pending || browser.create.is_some() {
            return;
        }
        self.workspaces.error = None;
        self.workspaces.next_request += 1;
        let request = self.workspaces.next_request;
        match self.out.send(ClientMsg::BrowseWorkspace {
            request,
            path,
            hidden: browser.hidden,
        }) {
            Ok(()) => {
                browser.loading = Some(request);
                browser.focus.focus(window, cx);
            }
            Err(_) => self.workspaces.error = Some(tr!("workspace-cannot-request-folder-list").into()),
        }
        cx.notify();
    }

    pub(super) fn workspace_directory(
        &mut self,
        request: u64,
        result: Result<WorkspaceDirectory, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self
            .workspaces
            .browser
            .as_mut()
            .filter(|b| b.loading == Some(request))
        else {
            return;
        };
        browser.loading = None;
        match result {
            Ok(directory) => {
                browser.input.update(cx, |input, cx| {
                    input.set_value(directory.path.clone(), window, cx)
                });
                browser.directory = Some(directory);
                browser.selected = None;
                browser.scroll = ScrollHandle::new();
            }
            Err(error) => {
                self.workspaces.error = Some(error.into());
                browser.input.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
    }

    fn open_create_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("workspace-folder-name")));
        cx.subscribe_in(
            &name,
            window,
            |this, name, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) && !composing(&name, window, cx) {
                    this.create_workspace(cx);
                }
            },
        )
        .detach();
        name.read(cx).focus_handle(cx).focus(window, cx);
        if let Some(browser) = &mut self.workspaces.browser {
            browser.create = Some(CreateForm {
                name,
                kind: WorkspaceKind::Empty,
                pending: None,
            });
            self.workspaces.error = None;
            cx.notify();
        }
    }

    fn create_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = &mut self.workspaces.browser else {
            return;
        };
        let Some(directory) = &browser.directory else {
            return;
        };
        let Some(form) = browser
            .create
            .as_mut()
            .filter(|form| form.pending.is_none())
        else {
            return;
        };
        let name = form.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.workspaces.error = Some(tr!("workspace-enter-a-folder-name").into());
            cx.notify();
            return;
        }
        self.workspaces.next_request += 1;
        let request = self.workspaces.next_request;
        let parent = format!("{}/", directory.path);
        match self.out.send(ClientMsg::CreateWorkspace {
            request,
            parent,
            name,
            kind: form.kind,
        }) {
            Ok(()) => {
                form.pending = Some(request);
                self.workspaces.error = None;
            }
            Err(_) => self.workspaces.error = Some(tr!("workspace-cannot-request-workspace-creation").into()),
        }
        cx.notify();
    }

    pub(super) fn workspace_created(
        &mut self,
        request: u64,
        result: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = &mut self.workspaces.browser else {
            return;
        };
        let Some(form) = browser
            .create
            .as_mut()
            .filter(|form| form.pending == Some(request))
        else {
            return;
        };
        form.pending = None;
        match result {
            Ok(path) => {
                browser.create = None;
                self.browse_workspace(path, window, cx);
            }
            Err(error) => self.workspaces.error = Some(error.into()),
        }
    }

    fn workspace_browser_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = self.workspaces.browser.as_mut() else {
            return;
        };
        let Some(directory) = browser.directory.as_ref() else {
            return;
        };
        if browser.loading.is_some() || self.workspaces.pending || browser.create.is_some() {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" | "down" if !directory.entries.is_empty() => {
                let last = directory.entries.len() - 1;
                let index = if event.keystroke.key == "up" {
                    browser
                        .selected
                        .map_or(last, |index| index.saturating_sub(1))
                } else {
                    browser.selected.map_or(0, |index| (index + 1).min(last))
                };
                if let Some(index) = newly_selected(browser.selected, index) {
                    browser.selected = Some(index);
                    browser.scroll.scroll_to_item(index);
                    cx.notify();
                }
            }
            "enter" | "right" => {
                if let Some(entry) = browser
                    .selected
                    .and_then(|i| directory.entries.get(i))
                    .filter(|e| e.directory)
                {
                    let target = child_path(&directory.path, &entry.name);
                    self.browse_workspace(target, window, cx);
                }
            }
            "backspace" | "left" => {
                if let Some((parent, _)) = directory.path.rsplit_once('/') {
                    let target = format!("{parent}/");
                    self.browse_workspace(target, window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn render_workspace_browser(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let browser = self.workspaces.browser.as_ref()?;
        let theme = cx.theme().clone();
        let directory = browser.directory.as_ref();
        let path = directory.map(|dir| dir.path.as_str()).unwrap_or("~");
        let form = browser.create.as_ref();
        let busy = browser.loading.is_some()
            || self.workspaces.pending
            || form.is_some_and(|form| form.pending.is_some());
        let legacy = self.protocol < 15;
        let can_open = if legacy {
            !browser.input.read(cx).value().trim().is_empty()
        } else {
            directory.is_some() && path != "~" && browser.input.read(cx).value().as_str() == path
        };
        let mut prefix = String::new();
        let breadcrumb = h_flex()
            .id("workspace-breadcrumb")
            .gap_1()
            .w_full()
            .overflow_x_scroll()
            .children(path.split('/').enumerate().map(|(index, name)| {
                if index != 0 {
                    prefix.push('/');
                }
                prefix.push_str(name);
                let target = format!("{prefix}/");
                h_flex()
                    .gap_1()
                    .flex_none()
                    .children(
                        (index != 0).then(|| Symbol::ChevronRight.tinted(theme.muted_foreground)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("workspace-crumb-{index}")))
                            .ghost()
                            .small()
                            .label(if index == 0 { tr!("workspace-home") } else { name }.to_owned())
                            .disabled(busy || form.is_some())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.browse_workspace(target.clone(), window, cx)
                            })),
                    )
            }));

        let mut panel = v_flex()
            .id("workspace-browser")
            .track_focus(&browser.focus)
            .occlude()
            .w_full()
            .max_w(px(780.))
            .h_full()
            .max_h(px(620.))
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .shadow_lg()
            .p_4()
            .gap_3()
            .on_key_down(cx.listener(|this, event, window, cx| {
                if this
                    .workspaces
                    .browser
                    .as_ref()
                    .is_some_and(|b| b.focus.is_focused(window))
                {
                    this.workspace_browser_key(event, window, cx);
                }
            }))
            .child(
                h_flex()
                    .justify_between()
                    .child(div().font_bold().child(tr!("workspace-open-workspace")))
                    .child(
                        Button::new("cancel-open-workspace")
                            .ghost()
                            .small()
                            .icon(Symbol::X.icon())
                            .accessibility_label(tr!("workspace-close"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_workspace_browser(window, cx);
                            })),
                    ),
            )
            .when(!legacy, |panel| panel.child(breadcrumb))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .id("workspace-path-input")
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&browser.input).disabled(form.is_some())),
                    )
                    .when(!legacy, |row| {
                        row.child(
                            Button::new("workspace-go-to-path")
                                .outline()
                                .small()
                                .label(tr!("workspace-go"))
                                .disabled(busy || form.is_some())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(browser) = &this.workspaces.browser {
                                        let path = browser.input.read(cx).value().to_string();
                                        this.browse_workspace(path, window, cx);
                                    }
                                })),
                        )
                    }),
            )
            .when(!legacy, |panel| {
                panel.child(
                    h_flex()
                        .justify_between()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(if browser.loading.is_some() {
                            tr!("workspace-loading")
                        } else {
                            tr!("workspace-server-folders")
                        })
                        .child(
                            Button::new("workspace-hidden")
                                .ghost()
                                .small()
                                .label(if browser.hidden {
                                    tr!("workspace-hide-hidden-items")
                                } else {
                                    tr!("workspace-show-hidden-items")
                                })
                                .disabled(busy || form.is_some() || directory.is_none())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(browser) = &mut this.workspaces.browser {
                                        if let Some(directory) = &browser.directory {
                                            browser.hidden = !browser.hidden;
                                            let path = format!("{}/", directory.path);
                                            this.browse_workspace(path, window, cx);
                                        }
                                    }
                                })),
                        ),
                )
            })
            .when(!legacy, |panel| {
                panel.child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .bg(theme.secondary)
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .id("workspace-directory-list")
                                .size_full()
                                .flex()
                                .flex_col()
                                .pr_3()
                                .overflow_y_scroll()
                                .track_scroll(&browser.scroll)
                                .when(directory.is_some_and(|d| d.entries.is_empty()), |list| {
                                    list.child(
                                        div()
                                            .p_3()
                                            .text_sm()
                                            .text_color(theme.muted_foreground)
                                            .child(tr!("workspace-this-folder-is-empty")),
                                    )
                                })
                                .children(directory.into_iter().flat_map(|dir| {
                                    dir.entries.iter().enumerate().map(|(index, entry)| {
                                        self.render_workspace_entry(
                                            index, entry, dir, busy || form.is_some(), cx,
                                        )
                                    }).collect::<Vec<_>>()
                                })),
                        )
                        // Keep the scrollbar fixed above the rows. The scroll handle's
                        // child indices then match the directory entry indices.
                        .vertical_scrollbar(&browser.scroll),
                )
            })
            .children(
                self.workspaces
                    .error
                    .clone()
                    .map(|error| div().text_sm().text_color(theme.danger).child(error)),
            );

        if let Some(form) = form {
            panel = panel.child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(tr!("workspace-new-workspace")))
                    .child(
                        div()
                            .id("workspace-create-name")
                            .child(Input::new(&form.name).disabled(busy)),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .children(KINDS.map(|(kind, key)| {
                                Button::new(key)
                                    .outline()
                                    .small()
                                    .label(tr!(key))
                                    .toggled(kind == form.kind)
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(form) = this
                                            .workspaces
                                            .browser
                                            .as_mut()
                                            .and_then(|browser| browser.create.as_mut())
                                        {
                                            form.kind = kind;
                                            cx.notify();
                                        }
                                    }))
                            })),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("workspace-create-cancel")
                                    .ghost()
                                    .label(tr!("workspace-back"))
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(browser) = &mut this.workspaces.browser {
                                            browser.create = None;
                                            browser.focus.focus(window, cx);
                                        }
                                        this.workspaces.error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("workspace-create-confirm")
                                    .primary()
                                    .label(tr!("workspace-create"))
                                    .disabled(busy)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.create_workspace(cx)),
                                    ),
                            ),
                    ),
            );
        } else {
            panel = panel.child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .justify_end()
                    .when(!legacy, |row| {
                        row.child(
                            Button::new("workspace-create")
                                .outline()
                                .label(tr!("workspace-create-a-workspace"))
                                .disabled(busy || directory.is_none())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_create_workspace(window, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("confirm-open-workspace")
                            .primary()
                            .label(tr!("workspace-open-this-folder"))
                            .disabled(busy || !can_open)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let Some(browser) = &this.workspaces.browser else {
                                    return;
                                };
                                let path = if let Some(directory) = &browser.directory {
                                    format!("{}/", directory.path)
                                } else {
                                    browser.input.read(cx).value().to_string()
                                };
                                this.request_open_workspace(path, cx);
                            })),
                    ),
            );
        }
        let theme = cx.theme();
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.foreground.opacity(0.20))
                .p_4()
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_workspace_entry(
        &self,
        index: usize,
        entry: &WorkspaceEntry,
        dir: &WorkspaceDirectory,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let selected = self.workspaces.browser.as_ref().and_then(|b| b.selected) == Some(index);
        let target = child_path(&dir.path, &entry.name);
        h_flex()
            .id(("workspace-directory-entry", index))
            .flex_none()
            .min_h(px(34.))
            .py_0p5()
            .px_3()
            .gap_2()
            .text_sm()
            .when(selected, |row| row.bg(theme.muted))
            .child(
                (if entry.directory {
                    Symbol::Folder
                } else {
                    Symbol::FileText
                })
                .tinted(theme.muted_foreground),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(entry.name.clone()),
            )
            .children(
                [
                    (entry.workspace, tr!("workspace-workspace")),
                    (entry.git, "Git"),
                    (entry.fuzukue, "fuzukue.toml"),
                ]
                .into_iter()
                .filter(|(show, _)| *show)
                .map(|(_, label)| {
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(label)
                }),
            )
            .when(!busy, |row| {
                let directory = entry.directory;
                row.cursor_pointer().on_click(cx.listener(
                    move |this, event: &gpui_kit::ClickEvent, window, cx| {
                        if directory && event.click_count() == 2 {
                            this.browse_workspace(target.clone(), window, cx);
                        } else if let Some(browser) = &mut this.workspaces.browser {
                            browser.selected = Some(index);
                            browser.focus.focus(window, cx);
                            cx.notify();
                        }
                    },
                ))
            })
    }
}

#[cfg(test)]
mod browser_tests {
    use super::*;

    #[test]
    fn workspace_path_hint_omits_a_duplicate_title() {
        let mut entry = WorkspaceInfo {
            id: "labo".into(),
            path: "/home/user/labo".into(),
            title: "labo".into(),
            last_opened: None,
            running: false,
        };
        assert_eq!(workspace_path_hint(&entry), None);
        entry.title = "Laboratory".into();
        assert_eq!(workspace_path_hint(&entry), Some("labo"));
    }

    #[test]
    fn folder_keyboard_reveals_only_a_changed_selection() {
        assert_eq!(newly_selected(None, 0), Some(0));
        assert_eq!(newly_selected(Some(0), 1), Some(1));
        assert_eq!(newly_selected(Some(0), 0), None);
        assert_eq!(newly_selected(Some(8), 8), None);
    }
}
