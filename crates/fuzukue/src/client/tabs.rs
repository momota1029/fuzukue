mod session;
pub(super) use session::Session;

use crate::sizes::touch_button;

use std::{
    collections::HashMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::Result;
use fuzukue_server_protocol::{
    Document, EditorTab, EditorTabTarget, Event, EventBody, Memo, Request, Response,
};
use gpui_kit::{
    component::{
        button::ButtonVariants as _,
        h_flex, ActiveTheme as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, Context, Entity, Focusable as _, Window,
};

use super::{
    app_chat::AppPost,
    document_browser::{document_roots_with_legacy, FolderAction},
    document_content::DocumentFile,
    document_paths::DocumentPaths,
    memo::MemoEditor,
    rich_document::Viewer,
    unexpected, wire, Client, RightArea,
};

pub(super) const SIDEBAR_WIDTH: f32 = 245.;

pub(super) struct Tab {
    pub(super) opening: EditorTab,
    pub(super) pinned: bool,
    pub(super) viewer: Option<Entity<Viewer>>,
    pub(super) activity: crate::research::recent::Activity,
    pub(super) last_activity: Option<std::time::Instant>,
    pub(super) document: Option<Document>,
    pub(super) memo: Option<MemoEditor>,
    pub(super) error: Option<String>,
}

impl Tab {
    pub(super) fn has_unsaved_changes(&self, cx: &Context<Client>) -> bool {
        self.memo.as_ref().is_some_and(|memo| memo.dirty(cx))
            || self.viewer.as_ref().is_some_and(|viewer| viewer.read(cx).has_unsaved_changes(cx))
    }

    pub(super) fn is_saving(&self, cx: &Context<Client>) -> bool {
        self.memo.as_ref().is_some_and(|memo| memo.saving)
            || self.viewer.as_ref().is_some_and(|viewer| viewer.read(cx).saving())
    }
}

pub(super) enum CloseRequest {
    Book(super::app_chat::AppKey),
    Document(EditorTab),
    Window,
}

enum TabAction {
    Startup(Option<PathBuf>),
    Refresh,
    OpenDocument { document_id: String, pin: bool },
    OpenManuscriptPdf { document_id: String },
    OpenQuestion { document_id: String, thread: String, question: String },
    AppChat(AppPost),
    Open(EditorTabTarget),
    CreateMemo,
    OpenCreated(Vec<(EditorTab, String, u64)>),
    OpenChatDocument { source: EditorTab, document_id: String },
    OpenPaper { source: EditorTab, document_id: String },
    Close(EditorTab),
    SetPinned(EditorTab, bool),
    Restore,
}

enum TabContent {
    Document(Document),
    Memo(Memo),
}

pub(super) async fn tab_command(address: SocketAddr, request: &Request) -> Response {
    // A reply can be lost after commit. Reuse the same request and wait for its receipt.
    loop {
        match wire::command(address, request).await {
            Ok(response) => return response,
            Err(_) => smol::Timer::after(Duration::from_millis(600)).await,
        };
    }
}

impl Client {
    pub(super) fn install_tab_handlers(window: &Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.update(cx, |this, cx| this.window_can_close(cx))
                .unwrap_or(true)
        });

        let view = cx.weak_entity();
        let window_id = window.window_handle().window_id();
        cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != window_id {
                return;
            }
            let key = &event.keystroke;
            let mods = key.modifiers;
            let command = if cfg!(target_os = "macos") {
                mods.platform && !mods.control
            } else {
                mods.control && !mods.platform
            };
            let available = !mods.alt && !window.has_active_dialog(cx);
            let consumed = view.update(cx, |this, cx| {
                #[cfg(any(windows, all(target_os = "linux", feature = "headless-shot")))]
                if this.launcher.as_ref().and_then(|launcher| launcher.upgrade()).is_some_and(|launcher| {
                    launcher.read(cx).connection_picker_open()
                }) {
                    return false;
                }
                if this.folder_picker.is_some() {
                    return false;
                }
                if available {
                    if !this.main_menu_open && this.close_request.is_none()
                        && this.navigation_shortcut(key, window, cx) {
                        return true;
                    }
                    if mods.number_of_modifiers() == 0 && key.key == "escape" && this.main_menu_open {
                        this.close_main_menu(cx);
                        // The focused popover may also need to handle Escape.
                    } else if mods.number_of_modifiers() == 0 && key.key == "escape"
                        && this.sidebar.overlays_work(window) && !window.has_marked_text(cx)
                        && this.close_request.is_none()
                    {
                        this.sidebar.dismiss_overlay(window);
                        cx.notify();
                        return true;
                    }
                    if mods.control && mods.number_of_modifiers() == 1 && key.key == "b"
                        && this.close_request.is_none()
                    {
                        this.toggle_sidebar(window, cx);
                        return true;
                    }
                    if key.key.eq_ignore_ascii_case("s")
                        && (mods.control || mods.platform)
                        && mods.number_of_modifiers() == 1
                        && this.close_request.is_none()
                        && !this.local_tab_active()
                    {
                        if let Some(Ok(viewer)) = this.active_document() {
                            if viewer.update(cx, |viewer, cx| viewer.save_focused_manuscript(window, cx)) {
                                this.record_active_tab_use(cx);
                                window.prevent_default();
                                return true;
                            }
                        }
                    }
                    if command && !mods.shift && this.close_request.is_none() {
                        match key.key.as_str() {
                            "k" => {
                                this.toggle_search(window, cx);
                                return true;
                            }
                            "o" => {
                                this.close_main_menu(cx);
                                this.pick_folder(FolderAction::OpenFile, this.main_menu_anchor.get(), window, cx);
                                return true;
                            }
                            _ => {}
                        }
                    }
                    if mods.control && mods.shift && !mods.platform
                        && key.key.eq_ignore_ascii_case("t") && this.restore_tab(window, cx)
                    {
                        return true;
                    }
                }
                if available && !this.main_menu_open && !this.sidebar_search.visible {
                    this.desk_interaction(cx);
                }
                this.record_active_tab_use(cx);
                false
            }).unwrap_or(false);
            if consumed {
                cx.stop_propagation();
            }
        })
        .detach();
    }

    pub(super) fn load_tabs(
        &mut self,
        document: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_tabs(TabAction::Startup(document), window, cx);
    }

    pub(super) fn refresh_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_tabs(TabAction::Refresh, window, cx);
    }

    pub(super) fn open_document(
        &mut self,
        document_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_tabs(TabAction::OpenDocument { document_id, pin: false }, window, cx);
    }

    pub(super) fn open_manuscript_pdf(
        &mut self,
        document_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_tabs(TabAction::OpenManuscriptPdf { document_id }, window, cx);
    }

    pub(super) fn open_question_manuscript(
        &mut self, document_id: String, thread: String, question: String,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.change_tabs(TabAction::OpenQuestion { document_id, thread, question }, window, cx);
    }

    pub(super) fn document_is_pinned(&self, document_id: &str) -> bool {
        self.tabs.iter().any(|tab| tab.pinned && matches!(&tab.opening.target,
            EditorTabTarget::Document { document_id: id } if id == document_id))
    }

    pub(super) fn pin_browser_document(
        &mut self, document_id: String, pinned: bool, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let target = EditorTabTarget::Document { document_id: document_id.clone() };
        if let Some(index) = self.tab_index(&target) {
            self.set_tab_pinned(self.tabs[index].opening.clone(), pinned, window, cx);
        } else if pinned {
            self.change_tabs(TabAction::OpenDocument { document_id, pin: true }, window, cx);
        }
    }

    pub(super) fn open_app_conversation(
        &mut self, post: AppPost, window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.change_tabs(TabAction::AppChat(post), window, cx);
    }

    pub(super) fn open_conversation(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tab(EditorTabTarget::Conversation { thread_id: id }, window, cx);
    }

    pub(super) fn open_tab(&mut self, target: EditorTabTarget, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tab_index(&target) {
            self.activate_tab(index, window, cx);
            return;
        }
        self.change_tabs(TabAction::Open(target), window, cx);
    }

    fn take_tab_session(&mut self) -> Session {
        self.tab_session.take().map_or_else(
            || Session::new(self.address),
            |session| session.for_address(self.address),
        )
    }

    fn pending_post(&self, opening: &EditorTab) -> Option<String> {
        let EditorTabTarget::Conversation { thread_id } = &opening.target else { return None };
        self.drafts.get(thread_id)?.post.as_ref().map(|post| post.id.clone())
    }

    fn select_open_tab(&mut self, opening: EditorTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_busy || self.close_request.is_some() {
            return;
        }
        self.tab_busy = true;
        self.activating = Some(opening.clone());
        self.document_error = None;
        cx.notify();

        let mut session = self.take_tab_session();
        let pending = self.pending_post(&opening);
        cx.spawn_in(window, async move |view, cx| {
            let result = session.activate(&opening, pending).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.tab_session = Some(session);
                this.tab_busy = false;
                let wanted = this.activating.take();
                if wanted.as_ref() != Some(&opening) {
                    if let Some(index) = this.tabs.iter().position(|tab| Some(&tab.opening) == wanted.as_ref()) {
                        this.activate_tab(index, window, cx);
                    }
                } else {
                    match result {
                        Ok((Response::EditorTabUseRecorded, page)) => {
                            if let Some(index) = this.tabs.iter().position(|tab| tab.opening == opening) {
                                this.tabs[index].last_activity = Some(Instant::now());
                                this.focus_tab_with_page(index, page, window, cx);
                                this.desk_visit(index, cx);
                            }
                        }
                        Ok((Response::Error { code, .. }, _)) if code == "tab_closed" || code == "invalid_request" => {
                            this.change_tabs(TabAction::Open(opening.target), window, cx);
                        }
                        Ok((response, _)) => this.document_error = Some(unexpected(response).to_string()),
                        Err(error) => this.document_error = Some(error.to_string()),
                    }
                }
                this.open_queued_documents(window, cx);
                this.refresh_after_inactivity(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn create_memo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change_tabs(TabAction::CreateMemo, window, cx);
    }

    pub(super) fn set_tab_pinned(
        &mut self,
        opening: EditorTab,
        pinned: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_tabs(TabAction::SetPinned(opening, pinned), window, cx);
    }

    pub(super) fn open_chat_document(&mut self, document_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(source) = self.selected_opening.clone() {
            self.change_tabs(TabAction::OpenChatDocument { source, document_id }, window, cx);
        }
    }

    pub(super) fn open_document_id(
        &mut self,
        document_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_document(document_id, window, cx);
    }

    pub(super) fn queue_created_document(&mut self, source: &EditorTab, thread: &str, event: &Event) {
        if let EventBody::DocumentCreated { creation } = &event.body {
            if creation.conversation_id == thread && creation.main_document_id.is_some() {
                self.pending_created_tabs.push((source.clone(), thread.to_owned(), event.cursor));
            }
        }
    }

    pub(super) fn open_queued_documents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_busy || self.close_request.is_some() { return; }
        while let Some((source, document_id)) = self.pending_papers.pop_front() {
            if self.tabs.iter().any(|tab| tab.opening == source) {
                self.change_tabs(TabAction::OpenPaper { source, document_id }, window, cx);
                return;
            }
        }
        if !self.pending_created_tabs.is_empty() {
            let queued = std::mem::take(&mut self.pending_created_tabs);
            self.change_tabs(TabAction::OpenCreated(queued), window, cx);
        }
    }

    fn change_tabs(&mut self, action: TabAction, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_busy || self.close_request.is_some() {
            return;
        }
        self.tab_busy = true;
        self.document_error = None;
        if let TabAction::Close(tab) = &action {
            self.flush_desk_position(cx);
            self.closing_tab = Some(tab.clone());
            if !self.local_tab_active() && self
                .active_tab
                .is_some_and(|index| self.tabs[index].opening == *tab)
            {
                self.tab_focus.focus(window, cx);
            }
        }
        cx.notify();

        let locale = self.locale;
        let address = self.address;
        let mut session = self.take_tab_session();
        let paths = self.document_paths.clone();
        let local_version = self.local_selection_version;
        let mut loaded = self
            .tabs
            .iter()
            .filter(|tab| tab.viewer.is_some() || tab.memo.is_some())
            .map(|tab| tab.opening.clone())
            .collect::<Vec<_>>();
        cx.spawn_in(window, async move |view, cx| {
            let migrations = match (&action, &paths) {
                (TabAction::Startup(_) | TabAction::Refresh | TabAction::Restore, Ok(paths)) => {
                    paths.migrate_tabs(address).await
                }
                _ => Ok(HashMap::new()),
            };
            let client_request_id = format!("{:032x}", rand::random::<u128>());
            let mut app_target = None;
            let mut focus_source = None;
            let mut origins = Vec::new();
            let changed = async {
                let request = match &action {
                    TabAction::Startup(None) | TabAction::Refresh => return Ok(None),
                    TabAction::Startup(Some(path)) => Request::OpenEditorTab {
                        target: EditorTabTarget::Document {
                            document_id: startup_document(address, &paths, path).await?,
                        },
                        client_request_id,
                    },
                    TabAction::OpenPaper { source, document_id } => {
                        focus_source = Some(source.clone());
                        Request::OpenEditorTab {
                            target: EditorTabTarget::Document { document_id: document_id.clone() },
                            client_request_id,
                        }
                    }
                    TabAction::OpenChatDocument { document_id, .. }
                    | TabAction::OpenManuscriptPdf { document_id }
                    | TabAction::OpenQuestion { document_id, .. }
                    | TabAction::OpenDocument { document_id, .. } => Request::OpenEditorTab {
                        target: EditorTabTarget::Document { document_id: document_id.clone() },
                        client_request_id,
                    },
                    TabAction::AppChat(post) => {
                        let target = post.target(address, locale).await?;
                        let bound = view.update(cx, |this, _| {
                            this.address == address && this.bind_app_thread(post, &target)
                        }).unwrap_or(false);
                        anyhow::ensure!(bound, "Workspace closed before the conversation opened");
                        app_target = Some(target.clone());
                        Request::OpenEditorTab { target, client_request_id }
                    }
                    TabAction::Open(target) => Request::OpenEditorTab {
                        target: target.clone(),
                        client_request_id,
                    },
                    TabAction::OpenCreated(creations) => {
                        let mut focused = None;
                        for (source, thread_id, cursor) in creations {
                            let request = Request::OpenCreatedDocument {
                                source: source.clone(),
                                thread_id: thread_id.clone(),
                                cursor: *cursor,
                            };
                            match session.command(&request).await {
                                Response::CreatedDocumentTab { tab: Some(tab), focus } => {
                                    if let EditorTabTarget::Document { document_id } = &tab.target {
                                        origins.push((document_id.clone(), source.target.clone()));
                                    }
                                    if focus {
                                        focus_source = Some(source.clone());
                                        focused = Some(tab);
                                    }
                                }
                                Response::CreatedDocumentTab { .. } => {}
                                response => return Err(unexpected(response)),
                            }
                        }
                        return Ok(focused);
                    }
                    TabAction::CreateMemo => Request::CreateMemo { client_request_id },
                    TabAction::Close(tab) => Request::CloseEditorTab {
                        tab: tab.clone(),
                        client_request_id,
                    },
                    TabAction::SetPinned(tab, pinned) => Request::SetEditorTabPinned {
                        tab: tab.clone(),
                        pinned: *pinned,
                        client_request_id,
                    },
                    TabAction::Restore => Request::RestoreEditorTab { client_request_id },
                };
                match session.command(&request).await {
                    Response::EditorTabChanged { tab } => {
                        if let (TabAction::OpenDocument { pin: true, .. }, Some(opening)) = (&action, &tab) {
                            let response = session.command(&Request::SetEditorTabPinned {
                                tab: opening.clone(), pinned: true,
                                client_request_id: format!("{:032x}", rand::random::<u128>()),
                            }).await;
                            if !matches!(response, Response::EditorTabChanged { .. }) {
                                return Err(unexpected(response));
                            }
                        }
                        Ok(tab)
                    }
                    response => Err(unexpected(response)),
                }
            }
            .await;

            let mut app_source = None;
            let mut focus = None;
            let mut fallback = matches!(action, TabAction::Startup(_)).then_some(0);
            let error = match (&action, changed) {
                (TabAction::Close(expected), Ok(Some(tab))) if *expected == tab => {
                    loaded.retain(|opening| opening.target != tab.target);
                    fallback = view.update_in(cx, |this, window, cx| {
                        this.closing_tab = None;
                        this.remove_closed_tab(&tab, window, cx)
                    }).ok().flatten();
                    None
                }
                (TabAction::Close(_), Ok(_)) => {
                    Some("Unexpected close receipt from fuzukue-server".into())
                }
                (TabAction::SetPinned(..), Ok(_)) => None,
                (TabAction::AppChat(_), Ok(tab)) => {
                    // Keep the current document selected, including its workspace and input.
                    app_source = tab.filter(|tab| Some(&tab.target) == app_target.as_ref());
                    None
                }
                (_, Ok(tab)) => {
                    focus = tab.map(|tab| tab.target);
                    None
                }
                (_, Err(error)) => Some(error.to_string()),
            };

            let snapshot = match session.command(&Request::ListEditorTabs).await {
                Response::EditorTabs { tabs, pinned } => {
                    let mut snapshot = Vec::with_capacity(tabs.len());
                    let mut positions = Vec::new();
                    let mut requests = Vec::new();
                    for opening in tabs {
                        if !loaded.contains(&opening) {
                            let request = match &opening.target {
                                EditorTabTarget::Document { document_id } => Some(Request::GetDocument {
                                    document_id: document_id.clone(),
                                }),
                                EditorTabTarget::Memo { memo_id } => Some(Request::GetMemo {
                                    memo_id: memo_id.clone(),
                                }),
                                EditorTabTarget::Conversation { .. } => None,
                            };
                            if let Some(request) = request {
                                positions.push(snapshot.len());
                                requests.push(request);
                            }
                        }
                        let is_pinned = pinned.contains(&opening);
                        snapshot.push((opening, is_pinned, None));
                    }
                    let replies = session.metadata(&requests).await;
                    for (index, response) in positions.into_iter().zip(replies) {
                        let (opening, _, content) = &mut snapshot[index];
                        *content = Some(match (&opening.target, response) {
                            (EditorTabTarget::Document { document_id }, Response::Document { document })
                                if *document_id == document.id => Ok(TabContent::Document(document)),
                            (EditorTabTarget::Memo { memo_id }, Response::Memo { memo })
                                if *memo_id == memo.id => Ok(TabContent::Memo(memo)),
                            (_, response) => Err(unexpected(response)),
                        });
                    }
                    Ok(snapshot)
                }
                response => Err(unexpected(response)),
            };

            // Switching editors must be ordered with expiration, including
            // fallback selection after startup or an explicit close.
            let fallback = match (&snapshot, fallback) {
                (Ok(tabs), Some(index)) => tabs.get(index.min(tabs.len().saturating_sub(1))),
                _ => None,
            };
            let mut first_page = None;
            if let Some((opening, _, _)) = fallback {
                let pending = view.update_in(cx, |this, _, _| this.pending_post(opening)).ok().flatten();
                if let Ok((Response::EditorTabUseRecorded, page)) = session.activate(opening, pending).await {
                    focus = Some(opening.target.clone());
                    first_page = page;
                }
            }

            let _ = view.update_in(cx, |this, window, cx| {
                this.tab_session = Some(session);
                this.tab_busy = false;
                this.closing_tab = None;
                this.document_error = error.or_else(|| migrations.as_ref().err().map(ToString::to_string));
                // Apply the metadata even when a newer local selection owns focus.
                let focus = focus.filter(|_| local_version == this.local_selection_version
                    && !(this.local_tab_active() && matches!(action,
                        TabAction::Close(_) | TabAction::Startup(_) | TabAction::OpenCreated(_))));
                let focus = focus.filter(|_| focus_source.as_ref().is_none_or(|source| {
                    this.active_tab.is_some_and(|index| {
                        let active = &this.tabs[index];
                        active.opening == *source && (!matches!(action, TabAction::OpenPaper { .. })
                            || !this.tab_has_draft(active, cx) && !this.local_tab_active()
                                && !this.sidebar_search.visible && this.activating.is_none()
                                && this.folder_picker.is_none() && !this.main_menu_open
                                && !window.has_active_dialog(cx) && this.close_request.is_none())
                    })
                }));
                let passage = match (&action, &focus) {
                    (TabAction::OpenQuestion { document_id, thread, question },
                        Some(EditorTabTarget::Document { document_id: opened })) if opened == document_id =>
                        Some((document_id, thread, question)),
                    _ => None,
                };
                let visit = focus.clone().filter(|_| matches!(action,
                    TabAction::Open(_) | TabAction::OpenDocument { pin: false, .. }
                    | TabAction::OpenManuscriptPdf { .. }
                    | TabAction::OpenChatDocument { .. } | TabAction::OpenQuestion { .. }
                    | TabAction::Startup(Some(_)) | TabAction::CreateMemo | TabAction::Restore));
                if let TabAction::AppChat(post) = &action {
                    let current = snapshot.as_ref().is_ok_and(|tabs| {
                        tabs.iter().any(|(tab, _, _)| Some(tab) == app_source.as_ref())
                            && post.opening.as_ref().is_none_or(|editor| tabs.iter().any(|(tab, _, _)| tab == editor))
                    });
                    if !current || this.address != address {
                        app_source = None;
                    }
                }
                match snapshot {
                    Ok(snapshot) => this.apply_tab_snapshot(
                        snapshot, migrations.unwrap_or_default(), focus, first_page, window, cx,
                    ),
                    Err(err) => this.document_error = Some(err.to_string()),
                }
                if this.document_error.is_none() {
                    if let Some(index) = visit.as_ref().and_then(|target| this.tab_index(target)) {
                        this.desk_visit(index, cx);
                        if let TabAction::OpenManuscriptPdf { document_id } = &action {
                            let tab = &this.tabs[index];
                            if tab.document.as_ref().is_some_and(|doc| doc.id == *document_id) {
                                if let Some(viewer) = &tab.viewer {
                                    viewer.update(cx, |viewer, cx| viewer.open_manuscript_pdf(window, cx));
                                }
                            }
                        }
                    }
                    if let Some((document, thread, question)) = passage {
                        this.reveal_question_when_ready(document, thread, question, window, cx);
                    }
                    if let TabAction::OpenPaper { source, document_id }
                        | TabAction::OpenChatDocument { source, document_id } = &action {
                        origins.push((document_id.clone(), source.target.clone()));
                    }
                    for (document_id, source) in origins {
                        this.comment_origin(&document_id, &source);
                    }
                }
                if matches!(action, TabAction::Startup(_)) {
                    this.load_threads(None, window, cx);
                }
                if let TabAction::AppChat(post) = action {
                    this.post_app_chat(post, app_source, window, cx);
                }
                this.open_queued_documents(window, cx);
                this.refresh_after_inactivity(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_tab_snapshot(
        &mut self,
        snapshot: Vec<(EditorTab, bool, Option<Result<TabContent>>)>,
        mut migration_errors: HashMap<String, String>,
        focus: Option<EditorTabTarget>,
        first_page: Option<fuzukue_server_protocol::ThreadPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if focus.is_some() {
            self.flush_desk_position(cx);
        }
        let previous = self
            .active_tab
            .map(|index| self.tabs[index].opening.clone());
        let mut old = std::mem::take(&mut self.tabs);
        for (opening, pinned, content) in snapshot {
            let mut reopened = false;
            let mut tab = if let Some(index) = old
                .iter()
                .position(|tab| tab.opening.target == opening.target)
            {
                let mut tab = old.remove(index);
                reopened = tab.opening != opening;
                tab.opening = opening;
                tab
            } else {
                Tab {
                    opening,
                    pinned,
                    viewer: None,
                    activity: Default::default(),
                    last_activity: None,
                    document: None,
                    memo: None,
                    error: None,
                }
            };
            tab.pinned = pinned;
            if let Some(content) = content {
                match content {
                    Ok(TabContent::Document(document)) if tab.viewer.is_none() => {
                        let legacy = document.locator.toryo_id.strip_prefix("local-client-")
                            .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()));
                        if legacy {
                            let message = self.locale.text("fuzukue-client-document-migrate-error");
                            tab.error = Some(match migration_errors.remove(&document.id) {
                                Some(error) => format!("{message} {error}"),
                                None => message.into(),
                            });
                        } else {
                            let paths = self.document_paths.as_ref().ok().cloned();
                            let locale = self.locale;
                            let address = self.address;
                            let file = DocumentFile::from(&document);
                            let rename_pending = self.document_rename_pending(&document.id);
                            let viewer = cx.new(|cx| {
                                let mut viewer = Viewer::remote(address, file, locale, px(SIDEBAR_WIDTH));
                                viewer.set_rename_pending(rename_pending, cx);
                                viewer.start_workspace(paths, self.yumark_drafts.clone(), window, cx);
                                viewer
                            });
                            let mut waiting_for_editor = true;
                            cx.observe_in(&viewer, window, move |this, viewer, window, cx| {
                                if waiting_for_editor {
                                    if let Some(focus) = viewer.read(cx).tab_focus(cx) {
                                        waiting_for_editor = false;
                                        let active = this.active_tab
                                            .and_then(|index| this.tabs[index].viewer.as_ref());
                                        if active == Some(&viewer) && !this.local_tab_active()
                                            && !this.sidebar_search.visible && this.tab_focus.is_focused(window) {
                                            focus.focus(window, cx);
                                        }
                                    }
                                }
                                if let Some(index) = this.tabs.iter().position(|t| t.viewer.as_ref() == Some(&viewer)) {
                                    if viewer.read(cx).app_workspace_number().is_none() {
                                        this.app_chats.retain(|(id, _), chat| {
                                            *id != viewer.entity_id() || chat.sending || chat.input.read(cx).text().len() > 0
                                        });
                                    }
                                    this.desk_editor_changed(index, cx);
                                }
                                this.report_tab_drafts();
                                cx.notify();
                            }).detach();
                            self.init_document_command(&document.id, window, cx);
                            self.init_comments(&document, &viewer, window, cx);
                            tab.viewer = Some(viewer);
                            tab.error = None;
                        }
                        tab.document = Some(document);
                    }
                    Ok(TabContent::Document(document)) => tab.document = Some(document),
                    Ok(TabContent::Memo(memo)) => {
                        if !tab.memo.as_ref().is_some_and(|editor| editor.saving || editor.dirty(cx)) {
                            tab.memo = Some(MemoEditor::new(self.address, tab.opening.clone(), memo, self.locale, window, cx));
                            tab.error = None;
                        }
                    }
                    Err(err) => tab.error = Some(err.to_string()),
                }
            }
            let target = reopened.then(|| tab.opening.target.clone());
            self.tabs.push(tab);
            if let Some(target) = target {
                self.resume_memo_save(&target, window, cx);
            }
        }

        for tab in old {
            // Another client may have closed an opening. Keep any local edits
            // until this client has resolved its own discard confirmation.
            if self.tab_has_draft(&tab, cx) {
                self.tabs.push(tab);
            } else if let Some(viewer) = tab.viewer {
                self.app_chats.retain(|(id, _), _| *id != viewer.entity_id());
                viewer.update(cx, |viewer, cx| viewer.release_tab(window, cx));
            }
        }

        // A local reorder survives refresh. Never inherit a closed opening's rank.
        if !self.window_tab_order.is_empty() {
            self.window_tab_order.retain(|opening|self.tabs.iter().any(|t|&t.opening==opening));
            self.tabs.sort_by_cached_key(|t| (!t.pinned, self.window_tab_order.iter()
                .position(|opening|*opening==t.opening).unwrap_or(usize::MAX)));
        }
        let focused = focus.as_ref().and_then(|target| self.tab_index(target));
        let index = focused.or_else(|| {
            previous.as_ref().and_then(|tab| self.tab_index(&tab.target))
        });
        self.active_tab = index;
        self.work_history.reconcile(&self.tabs);
        if let Some(index) = focused {
            self.focus_tab_with_page(index, first_page, window, cx);
        } else if let Some(index) = index.filter(|_| !self.local_tab_active()) {
            // A concurrent reopen may require new subscriptions for the current
            // conversation. A background refresh leaves focus where it is.
            let opening = &self.tabs[index].opening;
            if let EditorTabTarget::Conversation { thread_id } = &opening.target {
                if previous.as_ref() != Some(opening) {
                    self.select(thread_id.clone(), opening.clone(), None, window, cx);
                }
            }
        } else {
            self.clear_conversation();
        }
    }

    pub(super) fn tab_index(&self, target: &EditorTabTarget) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| &tab.opening.target == target)
    }

    pub(super) fn activate_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(wanted) = &mut self.activating {
            // Coalesce clicks while an activation is in flight. Never paint a
            // superseded reply or drop the user's most recent selection.
            *wanted = self.tabs[index].opening.clone();
            return;
        }
        let tab = &self.tabs[index];
        if self.active_tab == Some(index) || self.tab_has_draft(tab, cx) {
            self.focus_tab(index, window, cx);
            self.desk_visit(index, cx);
            self.record_active_tab_use(cx);
        } else if tab.viewer.is_some() || tab.memo.is_some()
            || matches!(tab.opening.target, EditorTabTarget::Conversation { .. })
        {
            self.select_open_tab(tab.opening.clone(), window, cx);
        } else {
            // Retry a document or memo whose content failed to load.
            self.change_tabs(TabAction::Open(tab.opening.target.clone()), window, cx);
        }
    }

    pub(super) fn focus_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_tab_with_page(index, None, window, cx);
    }

    fn focus_tab_with_page(
        &mut self, index: usize, page: Option<fuzukue_server_protocol::ThreadPage>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        if self.active_tab != Some(index) {
            self.flush_desk_position(cx);
        }
        self.research.reveal = None;
        self.sidebar.dismiss_overlay(window);
        self.leave_research(window, cx);
        self.files_panes.active = None;
        self.sidebar_search.visible = false;
        if self.right_area == Some(RightArea::History) {
            self.select_right_area(None, cx);
        }
        self.book_active = false;
        self.active_tab = Some(index);
        let opening = self.tabs[index].opening.clone();
        self.work_history.visit(crate::navigation::Place::Editor(opening.clone()));
        match &opening.target {
            EditorTabTarget::Conversation { thread_id } => {
                self.select(thread_id.clone(), opening.clone(), page, window, cx);
                self.drafts[thread_id].input.read(cx).focus_handle(cx).focus(window, cx);
            }
            EditorTabTarget::Document { .. } => {
                self.clear_conversation();
                let focus = self.tabs[index]
                    .viewer
                    .as_ref()
                    .and_then(|viewer| viewer.read(cx).tab_focus(cx))
                    .unwrap_or_else(|| self.tab_focus.clone());
                focus.focus(window, cx);
            }
            EditorTabTarget::Memo { .. } => {
                self.clear_conversation();
                if let Some(memo) = &self.tabs[index].memo {
                    memo.focus(window, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn close_tab(&mut self, opening: &EditorTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_busy || self.fetching || self.close_request.is_some() {
            return;
        }
        let Some(index) = self.tabs.iter().position(|tab| &tab.opening == opening) else {
            return;
        };
        if self.tabs[index].memo.as_ref().is_some_and(|memo| memo.saving) {
            return;
        }
        if self.tabs[index].is_saving(cx) || self.sending_note(&self.tabs[index], cx) {
            self.activate_tab(index, window, cx);
            return;
        }
        if self.tabs[index].has_unsaved_changes(cx) || self.editing_note(&self.tabs[index], cx) {
            self.close_request = Some(CloseRequest::Document(opening.clone()));
            self.focus_tab(index, window, cx);
        } else {
            self.change_tabs(TabAction::Close(opening.clone()), window, cx);
        }
    }

    fn remove_closed_tab(
        &mut self,
        opening: &EditorTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let index = self.tabs.iter().position(|tab| &tab.opening == opening)?;
        if let EditorTabTarget::Document { document_id } = &opening.target {
            self.manuscript_comments.remove(document_id);
        }
        if let Some(viewer) = self.tabs.remove(index).viewer {
            self.app_chats.retain(|(id, _), _| *id != viewer.entity_id());
            viewer.update(cx, |viewer, cx| viewer.release_tab(window, cx));
        }
        self.work_history.forget(&crate::navigation::Place::Editor(opening.clone()));
        cx.notify();
        let active = self.active_tab?;
        if active == index {
            if self.local_tab_active() {
                self.active_tab = self.tabs.len().checked_sub(1).map(|last| index.min(last));
                return None;
            }
            self.active_tab = None;
            self.clear_conversation();
            return Some(index);
        }
        if active > index {
            self.active_tab = Some(active - 1);
        }
        None
    }

    pub(super) fn restore_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.fetching {
            self.change_tabs(TabAction::Restore, window, cx);
        }
        true
    }

    fn editing_note(&self, tab: &Tab, cx: &Context<Self>) -> bool {
        tab.document.as_ref().is_some_and(|d| {
            self.manuscript_comments.get(&d.id).is_some_and(|s| s.editing())
                || self.app_chat_state(tab.viewer.as_ref(), cx).0
                || tab.viewer.as_ref().is_some_and(|v| v.read(cx).app_has_draft())
        })
    }

    fn sending_note(&self, tab: &Tab, cx: &Context<Self>) -> bool {
        tab.document.as_ref().is_some_and(|d| {
            self.manuscript_comments.get(&d.id).is_some_and(|s| s.sending)
                || self.app_chat_state(tab.viewer.as_ref(), cx).1
        })
    }

    pub(super) fn window_can_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.flush_desk_position(cx);
        let (draft, sending) = self.app_chat_state(self.book.as_ref(), cx);
        if sending || self.research.writing() || self.tabs.iter().any(|tab| tab.is_saving(cx) || self.sending_note(tab, cx)) {
            return false;
        }
        if draft || self.book.as_ref().is_some_and(|v| v.read(cx).app_has_draft() || v.read(cx).edited_book(None))
            || self.research.unsaved() || self.tabs.iter().any(|tab| tab.has_unsaved_changes(cx) || self.editing_note(tab, cx)) {
            self.close_request = Some(CloseRequest::Window);
            cx.notify();
            return false;
        }
        true
    }

    fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.close_request.take() {
            Some(CloseRequest::Document(tab)) => {
                self.change_tabs(TabAction::Close(tab), window, cx)
            }
            Some(CloseRequest::Book(key)) => self.discard_book(key, window, cx),
            Some(CloseRequest::Window) => window.remove_window(),
            None => {}
        }
        cx.notify();
    }

    pub(super) fn active_document(&self) -> Option<Result<Entity<Viewer>, String>> {
        let tab = self.tabs.get(self.active_tab?)?;
        if self.closing_tab.as_ref() == Some(&tab.opening) {
            return Some(Err(self.locale.text("fuzukue-client-updating-tabs").into()));
        }
        match tab.opening.target {
            EditorTabTarget::Document { .. } => Some(tab.viewer.clone().ok_or_else(|| {
                tab.error.clone().unwrap_or_else(|| {
                    self.locale
                        .text("fuzukue-client-document-unavailable")
                        .into()
                })
            })),
            EditorTabTarget::Conversation { .. } | EditorTabTarget::Memo { .. } => None,
        }
    }

    pub(super) fn tab_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let border = cx.theme().border;
        let notice = if let Some(request) = &self.close_request {
            let message = match request {
                CloseRequest::Document(opening) => {
                    let name = self
                        .tab_index(&opening.target)
                        .map(|index| self.tab_label(&self.tabs[index], cx))
                        .unwrap_or_default();
                    let mut args = fuzukue_i18n::FluentArgs::new();
                    args.set("name", name.as_str());
                    self.locale.format("editor-discard-unsaved-document", &args)
                }
                CloseRequest::Book((_, number)) => {
                    let mut args = fuzukue_i18n::FluentArgs::new();
                    args.set("number", number.to_string());
                    args.set("name", self.locale.format("editor-app-workspace", &args));
                    self.locale.format("editor-discard-unsaved-document", &args)
                }
                CloseRequest::Window => self.locale.text("editor-discard-unsaved-window").into(),
            };
            h_flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(message))
                .child(
                    touch_button("keep-editing")
                        .label(self.locale.text("editor-keep-editing"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close_request = None;
                            this.open_queued_documents(window, cx);
                            this.refresh_after_inactivity(window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    touch_button("discard-and-close")
                        .label(self.locale.text("editor-discard-changes-and-close"))
                        .danger()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.confirm_close(window, cx)),
                        ),
                )
        } else if let Some(message) = &self.creation_notice {
            h_flex().gap_2()
                .child(div().min_w_0().flex_1().child(message.clone()))
                .child(touch_button("dismiss-file-notice").ghost()
                    .label(self.locale.text("fuzukue-client-close"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.creation_notice = None;
                        cx.notify();
                    })))
        } else {
            return None;
        };
        Some(notice
            .absolute()
            .top_4()
            .right_4()
            .max_w(px(640.))
            .occlude()
            .px_4()
            .py_2()
            .text_sm()
            .rounded_lg()
            .border_1()
            .border_color(border)
            .bg(cx.theme().background)
            .shadow_md())
    }
}

async fn startup_document(
    address: SocketAddr,
    paths: &Result<DocumentPaths, String>,
    path: &Path,
) -> Result<String> {
    let absolute = std::path::absolute(path)?;
    let path = path.canonicalize().unwrap_or(absolute);
    let paths = paths.as_ref().map_err(|err| anyhow::anyhow!("{err}"))?;
    let locator = paths.locate(&path, &document_roots_with_legacy(address).await?)?;
    Ok(DocumentFile::resolve(address, locator).await?.id)
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
