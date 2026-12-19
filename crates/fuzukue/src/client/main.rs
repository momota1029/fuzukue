#![cfg_attr(windows, windows_subsystem = "windows")]

use crate::sizes::touch_button;

#[path = "../chat_ui.rs"]
mod chat_ui;
#[cfg(all(target_os = "linux", feature = "headless-shot"))]
mod shot;
#[path = "../math/render.rs"]
#[allow(dead_code)] // The desktop editor uses the other math selection modes.
mod math_render;
#[cfg(test)]
#[path = "../i18n.rs"]
#[allow(dead_code)]
mod i18n;
#[cfg(test)]
#[path = "../test_app.rs"]
#[allow(dead_code)]
mod test_app;
mod alerts;
mod appearance;
mod client_push;
mod developer;
mod desk_ui;
mod attachments;
mod chat_reply;
mod chat_input;
#[path = "../markdown_editor.rs"]
mod markdown_editor;
#[path = "../image_render.rs"]
mod image_render;
mod chat_settings;
mod connections;
mod document_browser;
mod app_chat;
mod app_chat_bar;
mod document_commands;
mod document_content;
#[path = "../draft_copy.rs"]
mod draft_copy;
mod document_paths;
mod document_rename;
mod external;
mod files_tab;
mod font_preferences;
mod fonts;
mod github;
mod manuscript_comments;
mod memo;
mod navigation;
mod preferences;
mod reading;
mod replay;
mod research;
mod rich_document;
mod sidebar;
#[path = "../sidebar_flyout.rs"]
mod sidebar_flyout;
mod sizes;
mod tabs;
mod tab_inactivity;
mod transcript;
mod wire;
mod ui;
mod remote_enrollment;
#[cfg(windows)]
mod enrollment_commands;
mod work_pane;
mod inline_progress;
mod working_status;
mod followups;
mod right_area;
mod history;
mod history_pages;
mod progress_data;
mod rate_limits;
mod title_bar;

use right_area::RightArea;
use gpui_kit::component::scroll::ScrollableElement as _;

use std::{collections::HashMap, ffi::OsString, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{bail, ensure, Context as _, Result};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{negotiation, EditorTab, Event, EventBody, Pending, PermissionMode, PromptKind, Request, Response, Thread, ThreadSummary};
use gpui_kit::{
    list, FollowMode, ListAlignment, ListState,
    base::{input::{Enter, MoveDown, MoveUp}, Disableable as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::TextareaState,
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex, ActiveTheme as _, IconName, WindowExt as _,
    },
    div,
    prelude::*,
    px, relative, rems, size, Anchor, AnyElement, Bounds, Context, Entity, FocusHandle, Focusable as _, Task, Window,
    WindowBounds, WindowOptions,
};

use crate::{
    chat_ui::{composing, style_user_bubble},
    document_paths::DocumentPaths,
    tabs::{CloseRequest, Tab},
    transcript::{Role, Transcript},
};

const CHAT_COLUMN_WIDTH: f32 = 900.;

async fn read_thread(
    stream: &mut wire::Connection, id: &str, document_events: &mut bool,
) -> Result<Thread> {
    if *document_events {
        match stream.exchange(&Request::GetThreadWithDocumentEvents { thread_id: id.into() }).await? {
            Response::Thread { thread } if thread.id == id => return Ok(thread),
            Response::Error { code, .. } if code == "invalid_request" => *document_events = false,
            response => return Err(unexpected(response)),
        }
    }
    match stream.exchange(&Request::GetThread { thread_id: id.into() }).await? {
        Response::Thread { thread } if thread.id == id => Ok(thread),
        response => Err(unexpected(response)),
    }
}

struct Draft {
    // Local view preference only. Never consulted by send, queue or retry.
    progress: Option<inline_progress::Peek>,
    reading: Option<history_pages::ChatPosition>,
    input: Entity<TextareaState>,
    post: Option<Post>,
    error: Option<String>,
    action_pending: bool,
    compaction: Option<right_area::CompactRequest>,
    worker_answer: Option<String>,
    followup_edit: Option<followups::Edit>,
    attachments: attachments::Attachments,
    picking_attachments: bool,
}

struct Post {
    id: String,
    text: String,
    attachment_ids: Vec<String>,
    sending: bool,
    started: std::time::Instant,
}

struct Client {
    address: SocketAddr,
    connection_file: PathBuf,
    #[cfg(any(windows, all(target_os = "linux", feature = "headless-shot")))]
    launcher: Option<gpui_kit::WeakEntity<connections::Launcher>>,
    locale: Locale,
    threads: Vec<ThreadSummary>,
    selected: Option<String>,
    tabs: Vec<Tab>,
    window_tab_order: Vec<EditorTab>,
    yumark_drafts: Entity<rich_document::YumarkDrafts>,
    active_tab: Option<usize>,
    work_history: navigation::WorkHistory,
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    shot_before_navigation: bool,
    files_panes: files_tab::FilesPanes,
    research: research::Desk,
    // A late server tab response must respect newer local tab selections.
    local_selection_version: u64,
    selected_opening: Option<EditorTab>,
    tab_busy: bool,
    tab_session: Option<tabs::Session>,
    activating: Option<EditorTab>,
    pending_created_tabs: Vec<(EditorTab, String, u64)>,
    pending_papers: std::collections::VecDeque<(EditorTab, String)>,
    inactivity: tab_inactivity::TabInactivity,
    closing_tab: Option<EditorTab>,
    document_paths: Result<DocumentPaths, String>,
    tab_focus: FocusHandle,
    close_request: Option<CloseRequest>,
    document_error: Option<String>,
    creation_notice: Option<String>,
    manuscript_comments: HashMap<String, manuscript_comments::Comments>,
    book: Option<Entity<rich_document::Viewer>>,
    book_active: bool,
    app_chats: HashMap<app_chat::AppKey, app_chat::AppChat>,
    document_commands: HashMap<String, document_commands::DocumentCommand>,
    edit_reviews: HashMap<fuzukue_server_protocol::DocumentEditReference, document_commands::EditReview>,
    transcript: Option<Transcript>,
    drafts: HashMap<String, Draft>,
    pending_compactions: usize,
    sidebar_search: sidebar::Search,
    sidebar: sidebar::Sidebar,
    sound_setting: Entity<alerts::SoundSetting>,
    _alert_watch: Task<()>,
    _update_watch: Task<()>,
    client_update: client_push::Panel,
    developer: Option<developer::Panel>,
    _rate_limit_watch: Task<()>,
    rate_limit_reset: Option<Task<()>>,
    rate_limits: Vec<fuzukue_server_protocol::rate_limits::RateLimits>,
    github: github::GitHubUi,
    folder_picker: Option<Entity<document_browser::FolderPicker>>,
    main_menu_anchor: title_bar::FolderAnchor,
    main_menu_open: bool,
    add_menu_open: bool,
    main_menu_group: Option<title_bar::MenuGroup>,
    reference_folders: Vec<fuzukue_server_protocol::ReferenceFolder>,
    reference_roots: Option<Result<Vec<fuzukue_server_protocol::DocumentRoot>, String>>,
    reference_roots_task: Option<Task<()>>,
    history_selection: gpui_kit::base::TextSelectionScopeId,
    scroll: ListState,
    paged_history: Option<history_pages::PagedHistory>,
    history_page_task: Option<Task<()>>,
    watch: Option<Task<()>>,
    work_watch: Option<Task<()>>,
    open_work: serde_json::Value,
    followups: Option<Vec<fuzukue_server_protocol::ChatFollowup>>,
    work_clock: Option<working_status::ServerClock>,
    work_groups: std::rc::Rc<work_pane::WorkGroups>,
    right_area: Option<RightArea>,
    right_pane: right_area::PaneWidth,
    history: history::History,
    notice: Option<(String, std::time::Instant)>,
    seen_notices: [Option<String>; 5],
    work_selection: Option<work_pane::WorkSelection>,
    work_items_page: usize,
    work_overview: gpui_kit::ListState,
    chat_role_models: Option<Entity<chat_settings::RoleModels>>,
    chat_link_task: Option<Task<()>>,
    chat_image_limit: Option<u64>,
    chat_image_limit_task: Option<Task<()>>,
    fetching: bool,
    list_error: Option<String>,
    stream_error: Option<String>,
    results: HashMap<(String, String), String>,
    attachment_images: HashMap<String, Option<attachments::TranscriptImage>>,
    opened_attachments: Vec<tempfile::TempDir>,
}

impl Client {
    fn new(
        address: SocketAddr,
        document: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::install_tab_handlers(window, cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                if this.research.active {
                    this.refresh_research(cx);
                } else if let Some(thread) = this.selected.clone() {
                    this.refresh_linked_questions(thread, cx);
                }
            } else {
                this.desk_window_blur(cx);
            }
        }).detach();
        let locale = client_locale();
        let sidebar_search = sidebar::Search::new(locale, window, cx);

        let scroll = ListState::new(0, ListAlignment::Top, px(160.));
        let view = cx.weak_entity();
        scroll.set_scroll_handler(move |event, _, cx| {
            if !event.is_following_tail && event.visible_range.start == 0 {
                let _ = view.update(cx, |this, cx| {
                    this.load_older_history(false, cx);
                });
            }
        });
        let mut client = Self {
            address,
            connection_file: client_state_dir().join(connections::FILE_NAME),
            #[cfg(any(windows, all(target_os = "linux", feature = "headless-shot")))]
            launcher: None,
            locale,
            sidebar_search,
            sidebar: sidebar::Sidebar::load(),
            sound_setting: cx.new(|_| alerts::SoundSetting::load(client_state_dir().join("sounds-muted"))),
            _alert_watch: alerts::watch(address, window, cx),
            _update_watch: client_push::watch(address, window, cx),
            client_update: Default::default(),
            developer: developer::Panel::start(window, cx),
            _rate_limit_watch: rate_limits::watch(address, cx),
            rate_limit_reset: None,
            rate_limits: Vec::new(),
            github: Default::default(),
            folder_picker: None,
            main_menu_anchor: Default::default(),
            main_menu_open: false,
            add_menu_open: false,
            main_menu_group: None,
            reference_folders: Vec::new(),
            reference_roots: None,
            reference_roots_task: None,
            threads: Vec::new(),
            selected: None,
            tabs: Vec::new(),
            window_tab_order: Vec::new(),
            yumark_drafts: cx.new(|_| Default::default()),
            active_tab: None,
            work_history: Default::default(),
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            shot_before_navigation: false,
            files_panes: files_tab::FilesPanes::default(),
            research: Default::default(),
            local_selection_version: 0,
            selected_opening: None,
            tab_busy: false,
            tab_session: None,
            activating: None,
            pending_created_tabs: Vec::new(),
            pending_papers: Default::default(),
            inactivity: Default::default(),
            closing_tab: None,
            document_paths: DocumentPaths::load().map_err(|err| format!("{err:#}")),
            tab_focus: cx.focus_handle(),
            close_request: None,
            document_error: None,
            creation_notice: None,
            manuscript_comments: HashMap::new(),
            book: None,
            book_active: false,
            app_chats: HashMap::new(),
            document_commands: HashMap::new(),
            edit_reviews: HashMap::new(),
            transcript: None,
            drafts: HashMap::new(),
            pending_compactions: 0,
            history_selection: gpui_kit::base::TextSelectionScopeId::new(),
            scroll,
            paged_history: None,
            history_page_task: None,
            watch: None,
            work_watch: None,
            open_work: serde_json::Value::Null,
            followups: None,
            work_clock: None,
            work_groups: Default::default(),
            right_area: None,
            right_pane: right_area::PaneWidth::load(),
            history: history::History::new(cx.weak_entity()),
            notice: None,
            seen_notices: Default::default(),
            work_selection: None,
            work_items_page: 0,
            work_overview: gpui_kit::ListState::new(0, gpui_kit::ListAlignment::Top, gpui_kit::px(32.)),
            chat_role_models: None,
            chat_link_task: None,
            chat_image_limit: None,
            chat_image_limit_task: None,
            fetching: false,
            list_error: None,
            stream_error: None,
            results: HashMap::new(),
            attachment_images: HashMap::new(),
            opened_attachments: Vec::new(),
        };
        client.start_draft_session(document, window, cx);
        client.refresh_github_account(cx);
        client
    }

    fn create_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab_busy || self.close_request.is_some() {
            return;
        }
        self.sidebar_search.visible = false;
        let title = self.locale.text("fuzukue-client-new-thread").to_owned();
        self.load_threads(Some(title), window, cx);
    }

    fn load_threads(&mut self, title: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.load_threads_for(title, false, window, cx);
    }

    fn load_threads_for(&mut self, title: Option<String>, for_research: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.local_selection_version;
        if self.fetching {
            return;
        }
        let creating = title.is_some();
        let choosing_question = !creating && (self.research.choosing_plan_chat()
            || self.manuscript_comments.values().any(|s| s.editing()));
        if creating {
            self.tab_busy = true;
        }
        self.fetching = true;
        self.list_error = None;
        cx.notify();
        let address = self.address;
        cx.spawn_in(window, async move |view, cx| {
            let mut created = None;
            let mut desk_supported = None;
            let result = async {
                let response = if let Some(title) = &title {
                    let request = Request::CreateThread {
                        title: title.clone(),
                    };
                    let mut stream = wire::Connection::connect(address).await?;
                    stream.send_batch(&[request, Request::ListThreads]).await?;
                    match stream.bounded_receive().await? {
                        Response::Thread { thread } => created = Some(thread),
                        response => return Err(unexpected(response)),
                    }
                    stream.bounded_receive().await?
                } else if choosing_question {
                    let mut stream = wire::Connection::open(address, &Request::ListThreads).await?;
                    desk_supported = Some(stream.supports(fuzukue_server_protocol::negotiation::RESEARCH_DESK) == Some(true));
                    stream.bounded_receive().await?
                } else {
                    wire::command(address, &Request::ListThreads).await?
                };
                match response {
                    Response::Threads { threads } => Ok(threads),
                    response => Err(unexpected(response)),
                }
            }
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.fetching = false;
                if let Some(supported) = desk_supported {
                    this.research.supported = Some(supported);
                }
                if creating {
                    this.tab_busy = false;
                }
                if let Some(thread) = &created {
                    this.threads.push(ThreadSummary {
                        id: thread.id.clone(),
                        title: thread.title.clone(),
                        active: thread.active,
                    });
                }
                match result {
                    Ok(threads) => this.threads = threads,
                    Err(err) => this.list_error = Some(err.to_string()),
                }
                if let Some(thread) = created {
                    if for_research {
                        if this.research.active && selection == this.local_selection_version {
                            this.created_research_thread(thread.id, window, cx);
                        }
                    } else if selection == this.local_selection_version {
                        this.open_conversation(thread.id, window, cx);
                    }
                }
                this.open_queued_documents(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_conversation(&mut self) {
        self.remember_chat_position();
        self.chat_link_task = None;
        self.reset_history_pages();
        self.watch = None;
        self.work_watch = None;
        self.set_open_work(serde_json::Value::Null);
        if matches!(self.right_area, Some(RightArea::Inbox)) {
            self.right_pane.finish();
            self.right_area = None;
        }
        self.work_selection = None;
        self.work_items_page = 0;
        self.work_overview.reset(0);
        self.research.jump = None;
        self.selected = None;
        self.chat_role_models = None;
        self.chat_image_limit_task = None;
        self.chat_image_limit = None;
        self.scroll.reset(0);
        self.selected_opening = None;
        self.transcript = None;
        self.stream_error = None;
    }

    fn select(&mut self, id: String, opening: EditorTab,
        page: Option<fuzukue_server_protocol::ThreadPage>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let locale = self.locale;
        self.drafts.entry(id.clone()).or_insert_with(|| {
            let input = cx.new(|cx| {
                chat_input::new(7, window, cx)
                    .placeholder(locale.text("chat-write-a-message"))
            });
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            Draft {
                progress: None,
                reading: None,
                input,
                post: None,
                error: None,
                action_pending: false,
                compaction: None,
                worker_answer: None,
                followup_edit: None,
                attachments: attachments::Attachments::default(),
                picking_attachments: false,
            }
        });
        if self.selected_opening.as_ref() == Some(&opening) {
            return;
        }
        self.remember_chat_position();
        self.reset_history_pages();
        self.selected_opening = Some(opening.clone());
        self.chat_link_task = None;
        self.research.jump = self.research.jump.take().filter(|(thread, _, _)| thread == &id);
        self.selected = Some(id.clone());
        self.refresh_linked_questions(id.clone(), cx);
        self.transcript = None;
        self.stream_error = None;
        self.scroll.reset(0);
        self.scroll.set_follow_mode(FollowMode::Tail);
        let address = self.address;
        self.set_open_work(serde_json::Value::Null);
        match self.right_area {
            Some(RightArea::Inbox) => self.refresh_inbox(&id, cx),
            Some(RightArea::Progress) => self.select_right_area(None, cx),
            _ => {}
        }
        self.work_selection = None;
        self.work_items_page = 0;
        self.work_overview.reset(0);
        if let Some((_, _, Some(result))) = &self.research.jump {
            self.get_result(id.clone(), result.clone(), window, cx);
        }
        self.chat_image_limit = None;
        self.chat_role_models = None;
        self.work_watch = None;
        let (limit, initial) = futures::channel::oneshot::channel();
        self.install_image_limit(id.clone(), async move { initial.await.unwrap_or(None) }, cx);
        // Install an authoritative suffix before opening the dedicated stream.
        // Replay starts at its cursor, including events committed during connect.
        let start = page.map(|page| {
            let cursor = page.thread.events.last().map_or(0, |event| event.cursor);
            self.install_history_page(&opening, page, window, cx);
            cursor
        });
        // Drafts get focus immediately, even offline. Restored or newly
        // opened conversations also reach this point without a prefetched
        // page. Use an existing control socket before falling back to the
        // subscription connection for their first page.
        let initial_read = if start.is_none()
            && self.tab_session.as_ref().is_some_and(|s| s.can_read_page(address))
        {
            let pending = self.drafts[&id].post.as_ref().map(|post| post.id.clone());
            self.tab_session.take().map(|session| (session, pending))
        } else {
            None
        };
        // Dropping the old task closes its dedicated connection and discards its queued updates.
        self.watch = Some(cx.spawn_in(window, async move |view, cx| {
            let mut limit = Some(limit);
            let mut cursor = start;
            if let Some((mut session, pending)) = initial_read {
                if let Ok(page) = session.read_page(&id, pending).await {
                    cursor = Some(page.thread.events.last().map_or(0, |event| event.cursor));
                    if view.update_in(cx, |this, window, cx| {
                        if this.selected_opening.as_ref() != Some(&opening) { return false; }
                        if !this.tab_busy {
                            this.tab_session.get_or_insert(session);
                        }
                        this.install_history_page(&opening, page, window, cx);
                        true
                    }).ok() != Some(true) {
                        return;
                    }
                }
            }
            let mut history = None;
            let mut document_events = true;
            let mut durable = cursor.is_some();
            let mut pages = cursor.is_some();
            let cache = replay::ReplayCache::for_thread(address, &id);
            let mut probe_cache = cursor.is_none();
            let mut unsaved = 0;
            loop {
                let result: Result<()> = async {
                    let mut stream = wire::Connection::connect(address).await?;
                    let documents = stream.supports(negotiation::DOCUMENT_EVENTS);
                    if let Some(supported) = documents {
                        if supported != document_events {
                            cursor = None;
                            document_events = supported;
                        }
                    }
                    let cache_supported = documents == Some(true)
                        && stream.supports(negotiation::DURABLE_REPLAY) == Some(true);
                    if cache_supported != durable {
                        cursor = None;
                        durable = cache_supported;
                    }
                    let supports_pages = documents == Some(true)
                        && stream.supports(negotiation::THREAD_HISTORY_PAGES) == Some(true);
                    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
                    let supports_pages = supports_pages && !shot::profile_legacy_history();
                    if supports_pages != pages {
                        cursor = None;
                        pages = supports_pages;
                    }
                    // A full checkpoint can be arbitrarily old or large. On
                    // paged servers request the current tail directly instead of
                    // replaying every intervening delta on the UI thread.
                    let cache = cache.as_ref().filter(|_| durable && !pages);
                    if cache.is_none() {
                        history = None;
                    }
                    if cursor.is_none() {
                        let restored = match cache {
                            Some(cache) if probe_cache => cache.load(&id).await,
                            _ => None,
                        };
                        probe_cache = false;
                        let restored_from_cache = restored.is_some();
                        if pages {
                            let pending_request = view.update_in(cx, |this, _, _| {
                                this.drafts[&id].post.as_ref().map(|post| post.id.clone())
                            })?;
                            let page = history_pages::read_page(&mut stream, &id, None, pending_request).await?;
                            cursor = Some(page.thread.events.last().map_or(0, |event| event.cursor));
                            view.update_in(cx, |this, window, cx| {
                                this.install_history_page(&opening, page, window, cx);
                            })?;
                        } else {
                            let thread = match restored {
                                Some(thread) => thread,
                                None => read_thread(&mut stream, &id, &mut document_events).await?,
                            };
                            cursor = Some(thread.events.last().map_or(0, |event| event.cursor));
                            view.update_in(cx, |this, window, cx| {
                                this.install_replay_snapshot(&opening, &thread, window, cx);
                            })?;
                            if let Some(cache) = cache {
                                if !restored_from_cache {
                                    cache.save(&thread).await;
                                }
                                history = Some(thread);
                            }
                        }
                        unsaved = 0;
                    }
                    let combined = document_events && documents == Some(true)
                        && stream.supports(negotiation::TAB_WORK_EVENTS) == Some(true);
                    view.update_in(cx, |this, window, cx| {
                        if combined {
                            this.work_watch = None;
                        } else if this.work_watch.is_none() {
                            this.watch_progress(window, cx);
                        }
                    })?;
                    let settings = limit.take().and_then(|send| {
                        chat_settings::image_limit_request(&stream, id.clone()).map(|req| (send, req))
                    });
                    let after = cursor.unwrap_or(0);
                    let request = if document_events {
                        Request::SubscribeEditorTabWithDocumentEvents {
                            tab: opening.clone(), thread_id: id.clone(), after,
                        }
                    } else {
                        Request::SubscribeEditorTab {
                            tab: opening.clone(), thread_id: id.clone(), after,
                        }
                    };
                    if let Some((send, settings)) = settings {
                        stream.send_batch(&[settings, request]).await?;
                        let response = stream.bounded_receive().await?;
                        let _ = send.send(chat_settings::image_limit(response).ok().flatten());
                    } else {
                        stream.send(&request).await?;
                    }
                    view.update_in(cx, |this, _, cx| {
                        this.stream_error = None;
                        cx.notify();
                    })?;
                    loop {
                        match stream.receive().await? {
                            Response::OpenWork { thread_id, work } if combined && thread_id == id => {
                                view.update_in(cx, |this, window, cx| {
                                    if this.selected_opening.as_ref() == Some(&opening) {
                                        this.receive_work(&id, work, window, cx);
                                        cx.notify();
                                    }
                                })?;
                            }
                            Response::Event { thread_id, event } if thread_id == id => {
                                if cursor.is_some_and(|last| event.cursor <= last) {
                                    continue;
                                }
                                if event.cursor.checked_sub(1) != cursor {
                                    cursor = None;
                                    history = None;
                                    bail!("Gap in fuzukue-server event history");
                                }
                                let applied_cursor = event.cursor;
                                let boundary = matches!(event.body, EventBody::TurnFinished { .. });
                                let state = view.update_in(cx, |this, window, cx| {
                                    if let EventBody::UserMessage {
                                        client_request_id, ..
                                    } = &event.body
                                    {
                                        this.confirm_post(&id, client_request_id, window, cx);
                                        this.refresh_after_pin(id.clone(), cx);
                                    }
                                    this.queue_created_document(&opening, &id, &event);
                                    this.apply_transcript_event(event.clone());
                                    if boundary {
                                        this.load_chat_image_limit(cx);
                                    }
                                    if !matches!(event.body, EventBody::Progress {
                                        worker_report: Some(fuzukue_server_protocol::WorkerReport::Activity { .. }
                                            | fuzukue_server_protocol::WorkerReport::AllowedCommand { .. }
                                            | fuzukue_server_protocol::WorkerReport::FileEdits { .. }), ..
                                    }) {
                                        this.open_queued_documents(window, cx);
                                    }
                                    if this.right_area == Some(RightArea::History)
                                        && matches!(&event.body, EventBody::WorkerStatus { status, .. }
                                            if matches!(status.as_str(), "completed" | "failed" | "cancelled" | "unreported" | "undelivered" | "stale"))
                                    {
                                        this.load_commits(true, cx);
                                    }
                                    cx.notify();
                                    this.transcript.as_ref().map(|transcript| {
                                        (transcript.active, transcript.pending.clone(), transcript.permission_mode)
                                    })
                                })?;
                                cursor = Some(applied_cursor);
                                if let (Some(cache), Some(thread), Some((active, pending, permission_mode))) =
                                    (cache, &mut history, state)
                                {
                                    thread.active = active;
                                    thread.pending = pending;
                                    thread.permission_mode = permission_mode;
                                    thread.events.push(event);
                                    unsaved += 1;
                                    if boundary || unsaved >= 64 {
                                        cache.save(thread).await;
                                        unsaved = 0;
                                    }
                                }
                            }
                            Response::CursorExpired { thread, cursor: replacement, .. } if thread.id == id => {
                                anyhow::ensure!(
                                    thread.events.last().map_or(0, |event| event.cursor) == replacement,
                                    "Invalid fuzukue-server replay snapshot",
                                );
                                view.update_in(cx, |this, window, cx| {
                                    this.install_replay_snapshot(&opening, &thread, window, cx);
                                })?;
                                cursor = Some(replacement);
                                if let Some(cache) = cache {
                                    cache.save(&thread).await;
                                    history = Some(thread);
                                }
                                unsaved = 0;
                            }
                            Response::Error { code, message } if code == "tab_closed" => {
                                view.update_in(cx, |this, window, cx| this.refresh_tabs(window, cx))?;
                                bail!("{message}");
                            }
                            Response::Error { code, message } if code == "invalid_cursor" => {
                                cursor = None;
                                history = None;
                                bail!("{message}");
                            }
                            Response::Error { code, .. } if code == "invalid_request" && documents.is_none() && document_events => {
                                document_events = false;
                                cursor = None;
                                history = None;
                                return Ok(());
                            }
                            response => return Err(unexpected(response)),
                        }
                    }
                }
                .await;
                if unsaved > 0 {
                    if let (Some(cache), Some(thread)) = (&cache, &history) {
                        cache.save(thread).await;
                    }
                    unsaved = 0;
                }
                if let Err(err) = result {
                    if view
                        .update_in(cx, |this, _, cx| {
                            // Closing the view can end its stream before the
                            // close receipt arrives on the control socket.
                            if this.selected_opening.as_ref() != Some(&opening)
                                || this.closing_tab.as_ref() == Some(&opening)
                            {
                                return;
                            }
                            this.stream_error = Some(err.to_string());
                            if this.work_watch.is_none() {
                                this.set_open_work(serde_json::Value::Null);
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                smol::Timer::after(Duration::from_millis(600)).await;
            }
        }));
        cx.notify();
    }

    fn install_replay_snapshot(
        &mut self, opening: &EditorTab, thread: &Thread, window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.reset_history_pages();
        self.display_snapshot(opening, thread, &[], window, cx);
        self.restore_chat_position(cx);
    }

    fn watch_progress(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(work_id), Some(work_tab)) = (self.selected.clone(), self.selected_opening.clone()) else {
            return;
        };
        let address = self.address;
        // Older peers use a dedicated work subscription.
        self.work_watch = Some(cx.spawn_in(window, async move |view, cx| {
            loop {
                let result: Result<()> = async {
                    let mut stream = wire::Connection::open(address, &Request::WatchEditorTabOpenWork {
                        tab: work_tab.clone(), thread_id: work_id.clone(),
                    }).await?;
                    loop {
                        match stream.receive().await? {
                            Response::OpenWork { thread_id, work } if thread_id == work_id => {
                                view.update_in(cx, |this, window, cx| {
                                    if this.selected_opening.as_ref() == Some(&work_tab) {
                                        this.receive_work(&work_id, work, window, cx);
                                        cx.notify();
                                    }
                                })?;
                            }
                            response => return Err(unexpected(response)),
                        }
                    }
                }.await;
                if result.is_err() {
                    let _ = view.update_in(cx, |this, _, cx| {
                        if this.selected_opening.as_ref() == Some(&work_tab) {
                            this.set_open_work(serde_json::Value::Null);
                            cx.notify();
                        }
                    });
                    smol::Timer::after(Duration::from_secs(2)).await;
                }
            }
        }));
    }

    fn display_snapshot(
        &mut self, opening: &EditorTab, thread: &Thread, context: &[Event],
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        for event in &thread.events {
            if let EventBody::UserMessage { client_request_id, .. } = &event.body {
                self.confirm_post(&thread.id, client_request_id, window, cx);
            }
            self.queue_created_document(opening, &thread.id, event);
        }
        if !self.threads.iter().any(|summary| summary.id == thread.id) {
            self.threads.push(ThreadSummary {
                id: thread.id.clone(), title: thread.title.clone(), active: thread.active,
            });
        }
        self.remember_chat_position();
        self.transcript = Some(Transcript::from_history_with_context(thread, context, self.locale));
        self.open_queued_documents(window, cx);
        self.scroll.reset_with_uniform_height(self.transcript.as_ref().unwrap().lines.len(), px(72.));
        self.scroll.set_follow_mode(FollowMode::Tail);
        if self.research.jump.is_some() {
            // A specific question takes precedence over the last reading position.
            if let Some(draft) = self.drafts.get_mut(&thread.id) {
                draft.reading = None;
            }
            self.locate_research_post();
        }
        self.stream_error = None;
        cx.notify();
    }

    fn apply_transcript_event(&mut self, event: Event) {
        let Some(transcript) = &mut self.transcript else { return };
        let previous = transcript.lines.len();
        if let Some(history) = self.paged_history.as_mut() {
            if event.cursor > transcript.cursor {
                history.push(event.clone());
            }
        }
        transcript.apply(event);
        if let Some(history) = self.paged_history.as_mut() {
            history.update_state(transcript);
        }
        let count = transcript.lines.len();
        if count > previous {
            self.scroll.splice_with_height_estimates(previous..previous, std::iter::repeat_n(px(72.), count - previous));
        }
        if let Some(row) = transcript.changed_row.filter(|row| *row < previous) {
            self.scroll.remeasure_items(row..row + 1);
        }
    }

    fn worker_answer(&self, draft: &Draft) -> Option<&Pending> {
        let transcript = self.transcript.as_ref()?;
        let target = draft.worker_answer.as_ref()?;
        transcript.worker_prompts.values()
            .map(|prompt| &prompt.pending)
            .find(|pending| &pending.id == target)
    }

    fn pending_answer(&self, draft: &Draft) -> Option<&Pending> {
        let transcript = self.transcript.as_ref()?;
        transcript.pending.iter().chain(self.worker_answer(draft))
            .find(|pending| pending.kind == PromptKind::Question)
    }

    fn can_send(&self, draft: &Draft) -> bool {
        self.stream_error.is_none()
            && !self.compacting(draft)
            && self.transcript.as_ref().is_some_and(|transcript| {
                !transcript.active || self.pending_answer(draft).is_some() || self.followup_cursor().is_some()
            })
            && !draft.action_pending
            && draft.post.as_ref().is_none_or(|post| !post.sending)
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let draft = &self.drafts[&id];
        if !self.can_send(draft) || composing(&draft.input, window, cx) {
            return;
        }
        if self.pending_answer(draft).is_some() {
            self.answer(window, cx);
            return;
        }
        let text = draft.input.read(cx).value().to_string();
        let Some(attachment_ids) = draft.attachments.pending.iter()
            .map(|file| file.ready_attachment().map(|stored| stored.id.clone()))
            .collect::<Option<Vec<_>>>() else { return };
        if text.trim().is_empty() && attachment_ids.is_empty() {
            return;
        }
        let queued = self.followup_cursor();
        let draft = self.drafts.get_mut(&id).expect("selected draft");
        let request_id = draft
            .post
            .as_ref()
            .filter(|post| post.text == text && post.attachment_ids == attachment_ids)
            .map_or_else(
                || format!("{:032x}", rand::random::<u128>()),
                |post| post.id.clone(),
            );
        draft.post = Some(Post {
            id: request_id.clone(),
            text: text.clone(),
            attachment_ids: attachment_ids.clone(),
            sending: true,
            started: std::time::Instant::now(),
        });
        draft.error = None;
        let address = self.address;
        let source = self.selected_opening.clone();
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let request = if let Some(turn_cursor) = queued {
                Request::ChangeFollowup {
                    thread_id: id.clone(), turn_cursor, id: request_id.clone(),
                    change: fuzukue_server_protocol::FollowupChange::Queue { text, attachment_ids },
                }
            } else {
                Request::PostMessage {
                    thread_id: id.clone(), client_request_id: request_id.clone(), text, attachment_ids,
                }
            };
            let (result, stream) = match wire::post(address, source.as_ref(), request).await {
                Ok((response, stream)) => (Ok(response), stream),
                Err(error) => (Err(error), None),
            };
            let accepted = matches!(&result, Ok(Response::Accepted { thread_id, .. }) if *thread_id == id);
            let _ = view.update_in(cx, |this, window, cx| {
                let draft = this.drafts.get_mut(&id).expect("posted draft");
                let Some(post) = draft.post.as_mut().filter(|post| post.id == request_id) else {
                    return;
                };
                match result {
                    Ok(Response::Accepted { thread_id, .. }) if thread_id == id => {
                        // Queued posts are confirmed by this receipt. Only their
                        // eventual batch has a UserMessage event.
                        if queued.is_some() {
                            this.confirm_post(&id, &request_id, window, cx);
                            cx.notify();
                        }
                        return;
                    }
                    Ok(response @ Response::Error { .. }) => {
                        draft.post = None;
                        draft.error = Some(unexpected(response).to_string());
                    }
                    other => {
                        post.sending = false;
                        draft.error = Some(match other {
                            Ok(response) => unexpected(response).to_string(),
                            Err(err) => err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
            if let (true, Some(source), Some(stream)) = (accepted, source, stream) {
                Self::serve_post(view, cx, address, source, request_id, stream, ui::Session::default()).await;
            }
        })
        .detach();
    }

    async fn serve_post(
        view: gpui_kit::WeakEntity<Self>, cx: &mut gpui_kit::AsyncWindowContext,
        address: SocketAddr, source: EditorTab, request_id: String, mut stream: wire::Connection,
        mut session: ui::Session,
    ) {
        let mut next = 1;
        while let Ok(response) = stream.receive_document().await {
            match response {
                Response::PaperRequested { client_request_id, document_id }
                    if request_id == client_request_id && next == 1
                        && stream.supports(negotiation::DESK_UI) != Some(true) => {
                    let _ = view.update_in(cx, |this, window, cx| {
                        if this.address == address {
                            this.pending_papers.push_back((source.clone(), document_id));
                            this.open_queued_documents(window, cx);
                        }
                    });
                    break;
                }
                Response::UiRequested { client_request_id, sequence, command }
                    if request_id == client_request_id && sequence == next
                        && stream.supports(negotiation::DESK_UI) == Some(true) => {
                    next += 1;
                    let start = std::time::Instant::now();
                    let mut dispatched = false;
                    loop {
                        let Ok(receipt) = view.update_in(cx, |this, window, cx| {
                            if this.address != address || !this.tabs.iter().any(|tab| tab.opening == source) {
                                return Err(());
                            }
                            Ok(session.receive(this, &source, &command, sequence, dispatched,
                                start.elapsed() >= Duration::from_secs(8), window, cx))
                        }) else { return };
                        match receipt {
                            Err(()) => return,
                            Ok(Some(receipt)) => {
                                if stream.ui_receipt(&receipt).await.is_err() { return }
                                break;
                            }
                            Ok(None) => {
                                dispatched = true;
                                smol::Timer::after(Duration::from_millis(35)).await;
                            }
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(pending) = self.pending_answer(&self.drafts[&id]) else {
            return;
        };
        let text = self.drafts[&id].input.read(cx).value().to_string();
        if text.trim().is_empty() || composing(&self.drafts[&id].input, window, cx) {
            return;
        }
        let request = Request::Answer {
            thread_id: id.clone(),
            prompt_id: pending.id.clone(),
            text: text.clone(),
        };
        self.action(id, request, Some(text), window, cx);
    }

    fn decide(&mut self, approved: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let Some(pending) = self.transcript.as_ref().and_then(|t| t.pending.as_ref()) else {
            return;
        };
        if pending.kind != PromptKind::Approval {
            return;
        }
        self.approve_prompt(id, pending.id.clone(), approved, window, cx);
    }

    fn approve_prompt(
        &mut self, thread_id: String, prompt_id: String, approved: bool,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.action(thread_id.clone(), Request::Approve {
            thread_id, prompt_id, approved,
        }, None, window, cx);
    }

    fn worker_controls(&self, index: usize, cx: &Context<Self>) -> Vec<Button> {
        let Some(thread) = self.selected.as_ref() else { return Vec::new() };
        let Some(prompt) = self.transcript.as_ref()
            .and_then(|transcript| transcript.worker_prompts.get(&index))
        else { return Vec::new() };
        let disabled = self.stream_error.is_some() || self.drafts[thread].action_pending;
        match prompt.pending.kind {
            PromptKind::Question => {
                let prompt_id = prompt.pending.id.clone();
                vec![touch_button(format!("worker-answer-{index}"))
                    .label(self.locale.text("chat-answer"))
                    .ghost()
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(thread) = this.selected.as_ref() else { return };
                        let draft = this.drafts.get_mut(thread).expect("selected draft");
                        draft.worker_answer = Some(prompt_id.clone());
                        draft.input.read(cx).focus_handle(cx).focus(window, cx);
                        cx.notify();
                    }))]
            }
            PromptKind::Approval => [("Approve", true), ("Decline", false)].into_iter()
                .filter(|(_, approved)| {
                    prompt.approval_choices.as_ref().is_none_or(|choices| choices.contains(approved))
                })
                .map(|(label, approved)| {
                    let thread = thread.clone();
                    let prompt_id = prompt.pending.id.clone();
                    touch_button(format!("worker-{label}-{index}"))
                        .label(self.locale.text(if approved { "chat-approve" } else { "chat-decline" }))
                        .ghost()
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.approve_prompt(thread.clone(), prompt_id.clone(), approved, window, cx)
                        }))
                }).collect(),
        }
    }

    fn cancel(&mut self, turn: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let draft = &self.drafts[&id];
        // The turn or the draft may have changed since the Stop button was drawn.
        if !self.transcript.as_ref().is_some_and(|t| t.active && t.turn_cursor() == turn)
            || !draft.input.read(cx).value().trim().is_empty()
            || !draft.attachments.pending.is_empty()
            || draft.post.as_ref().is_some_and(|post| post.sending)
            || composing(&draft.input, window, cx)
        {
            return;
        }
        self.action(
            id.clone(),
            Request::Cancel { thread_id: id },
            None,
            window,
            cx,
        );
    }

    fn action(
        &mut self,
        id: String,
        request: Request,
        answer: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.drafts.get_mut(&id).expect("selected draft");
        if draft.action_pending || self.stream_error.is_some() {
            return;
        }
        draft.action_pending = true;
        draft.error = None;
        let address = self.address;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = wire::command(address, &request).await;
            let _ = view.update_in(cx, |this, window, cx| {
                let draft = this.drafts.get_mut(&id).expect("action draft");
                draft.action_pending = false;
                match result {
                    Ok(Response::Accepted { thread_id, .. }) if thread_id == id => {
                        if let Request::ChangeFollowup { change: fuzukue_server_protocol::FollowupChange::Edit { text, .. }, .. } = &request {
                            if draft.followup_edit.as_ref().is_some_and(|edit| {
                                edit.input.read(cx).value().as_ref() == text && !composing(&edit.input, window, cx)
                            }) {
                                draft.followup_edit = None;
                            }
                        }
                        if matches!(request, Request::ReconnectBackend { .. }) && this.selected.as_ref() == Some(&id) {
                            if let Some(transcript) = &mut this.transcript {
                                transcript.reconnect = None;
                            }
                        }
                        if let Some(text) = answer {
                            if draft.input.read(cx).value().as_ref() == text
                                && !composing(&draft.input, window, cx)
                            {
                                draft
                                    .input
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                            }
                        }
                    }
                    _ if matches!(request, Request::ReconnectBackend { .. }) => {
                        draft.error = Some(this.locale.text("fuzukue-client-reconnect-failed").into());
                    }
                    Ok(response) => draft.error = Some(unexpected(response).to_string()),
                    Err(err) => draft.error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_post(
        &mut self,
        id: &str,
        request_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.drafts.get_mut(id).expect("watched draft");
        if draft
            .post
            .as_ref()
            .is_some_and(|post| post.id == request_id)
        {
            let post = draft.post.take().expect("matching post");
            draft.attachments.pending.retain(|file| {
                file.stored.as_ref().is_none_or(|stored| !post.attachment_ids.contains(&stored.id))
            });
            if draft.input.read(cx).value().as_ref() == post.text
                && !composing(&draft.input, window, cx)
            {
                draft
                    .input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            draft.error = None;
        }
    }

    fn get_result(
        &mut self,
        thread_id: String,
        result_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_work(Some(work_pane::WorkSelection::Result(result_id.clone())), cx);
        let key = (thread_id.clone(), result_id.clone());
        let locale = self.locale;
        self.results.insert(key.clone(), locale.text("fuzukue-client-folder-loading").into());
        cx.notify();
        let address = self.address;
        cx.spawn_in(window, async move |view, cx| {
            let response = wire::command(
                address,
                &Request::GetResult {
                    thread_id,
                    result_id,
                },
            )
            .await;
            let text = match response {
                Ok(Response::Result { result }) => {
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| result.to_string())
                }
                Ok(Response::Error { code, .. }) if code=="not_found" => locale.text("research-unavailable").into(),
                Ok(Response::Error { code, message }) => format!("{code}: {message}"),
                Ok(response) => unexpected(response).to_string(),
                Err(error) => error.to_string(),
            };
            let _ = view.update_in(cx, |this, _, cx| {
                this.results.insert(key, text);
                cx.notify();
            });
        })
        .detach();
    }

    fn permission_menu(&self, id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let transcript = self.transcript.as_ref()?;
        let current = transcript.permission_mode;
        let disabled = transcript.active || self.compacting(&self.drafts[id]) || self.drafts[id].action_pending || self.stream_error.is_some();
        let locale = self.locale.clone();
        let id = id.to_owned();
        let view = cx.weak_entity();
        Some(touch_button("permission-mode")
            .label(permission_label(&locale, current))
            .outline()
            .w_full()
            .justify_start()
            .icon(IconName::ChevronDown)
            .disabled(disabled)
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                for mode in PermissionMode::LEVELS {
                    let view = view.clone();
                    let id = id.clone();
                    menu = menu.item(PopupMenuItem::element(move |_, _| {
                        h_flex().min_h(sizes::ROW_HEIGHT).child(permission_label(&locale, mode))
                    })
                        .checked(mode == current)
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.action(id.clone(), Request::SetPermissionMode {
                                    thread_id: id.clone(), mode,
                                }, None, window, cx);
                            });
                        }));
                }
                menu
            }).into_any_element())
    }

    fn chat_column_padding(&self, window: &Window) -> gpui_kit::Pixels {
        let padding = window.rem_size() * 1.5;
        if self.sidebar.visible() {
            padding.max(sizes::TOUCH_TARGET / 2.)
        } else {
            padding
        }
    }

    fn conversation_row(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(transcript) = self.transcript.as_ref() else { return div().into_any_element() };
        let Some(line) = transcript.lines.get(index) else { return div().into_any_element() };
        if transcript.hidden_replies.contains(&index) {
            return div().h_0().into_any_element();
        }
        if line.attachments.iter().any(|file| file.is_image() && !self.attachment_images.contains_key(&file.id)) {
            let files = line.attachments.clone();
            cx.defer_in(window, move |this, _, cx| this.load_transcript_images(files, cx));
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let danger = theme.danger;
        let bubble = theme.secondary;
        let text = line.text.clone();
        let row = match line.role {
            Role::User => div().w_full().min_w_0().flex().justify_end().child(
                style_user_bubble(
                    v_flex().gap_2().min_w_0().max_w(relative(0.82)).px_4().py_3().bg(bubble),
                    rems(0.75),
                )
                .when(!text.is_empty(), |bubble| bubble.child(
                    div().id(format!("conversation-user-{index}")).min_w_0()
                        .child(chat_reply::user(index, text, self.locale.text("chat-copy-code"), cx))
                ))
                .when(!line.attachments.is_empty(), |bubble| {
                    bubble.child(self.message_files(&line.attachments, cx))
                })
                .children(self.chat_source_links(line.cursor, cx)),
            ),
            Role::Reply => {
                let copy_code = self.locale.text("chat-copy-code");
                let reply = chat_reply::render(index, &text, copy_code, cx);
                div()
                    .w_full()
                    .min_w_0()
                    .child(div().id(format!("conversation-reply-{index}"))
                        .w_full().min_w_0().child(reply))
                    .children(self.transcript.as_ref()
                        .and_then(|transcript| transcript.document_edits.get(&index))
                        .map(|reference| self.proposal_controls(index, reference, cx)))
                    .child(h_flex().gap_2()
                        .child(touch_button(format!("copy-reply-{index}"))
                            .icon(gpui_kit::component::Icon::default().data(include_bytes!("../../assets/icons/copy.svg")))
                            .tooltip(self.locale.text("chat-copy-message"))
                            .accessibility_label(self.locale.text("chat-copy-message"))
                            .ghost()
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text.clone()));
                            })))
            }
            Role::Delegation => div()
                .w_full()
                .truncate()
                .text_sm()
                .text_color(muted)
                .child(text),
            Role::Status | Role::Error => {
                if let Some(creation) = self.transcript.as_ref()
                    .and_then(|transcript| transcript.document_candidates.get(&index))
                {
                    div().text_sm().text_color(muted).child(
                        v_flex().items_start().gap(crate::sizes::TARGET_GAP)
                            .child(self.locale.text("fuzukue-client-created-documents"))
                            .children(creation.documents.iter().map(|document| {
                                let id = document.id.clone();
                                touch_button(format!("created-document-{index}-{id}"))
                                    .label(document.locator.relative_path.clone())
                                    .ghost()
                                    .disabled(self.tab_busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_chat_document(id.clone(), window, cx);
                                    }))
                            })),
                    )
                } else {
                    let color = if line.role == Role::Error { danger } else { muted };
                    let mut row = div().text_sm().text_color(color).child(text)
                        .children(self.worker_controls(index, cx));
                    if let Some(report) = transcript.report_evidence.get(&index) {
                        let visible = if report.expanded { report.labels.len() } else { 2 };
                        let mut references = v_flex().id(format!("chat-evidence-{index}"))
                            .w_full().min_w_0().mt_1().pl_2().border_l_2().border_color(theme.border)
                            .children(report.labels.iter().take(visible).map(|label| {
                                div().whitespace_normal().child(label.clone())
                            }));
                        if report.labels.len() > 2 {
                            references = references.child(
                                touch_button(format!("chat-evidence-toggle-{index}"))
                                    .ghost()
                                    .label(self.locale.text(if report.expanded {
                                        "chat-report-less"
                                    } else {
                                        "chat-report-more"
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(report) = this.transcript.as_mut()
                                            .and_then(|t| t.report_evidence.get_mut(&index))
                                        {
                                            report.expanded = !report.expanded;
                                            this.scroll.remeasure_items(index..index + 1);
                                            cx.notify();
                                        }
                                    })),
                            );
                        }
                        row = row.child(references);
                    }
                    if let (Some(thread_id), Some(result_id)) =
                        (self.selected.clone(), line.result_id.clone())
                    {
                        row = row.child(
                            touch_button(format!("result-{index}"))
                                .label(self.locale.text("chat-get-result"))
                                .ghost()
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.get_result(
                                            thread_id.clone(),
                                            result_id.clone(),
                                            window,
                                            cx,
                                        );
                                    },
                                )),
                        );
                    }
                    row
                }
            }
        };
        div().id(format!("conversation-row-{index}")).w_full().min_w_0()
            .child(v_flex().w_full().min_w_0().max_w(px(CHAT_COLUMN_WIDTH)).mx_auto().px(self.chat_column_padding(window))
                .pb_5().child(row))
            .into_any_element()
    }

    fn conversation(&self, width: gpui_kit::Pixels, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let padding = self.chat_column_padding(window);
        let theme = cx.theme();
        let send_tint = theme.button_primary.opacity(0.22);
        let background = theme.background;
        let muted = theme.muted_foreground;
        let border = theme.border;
        let sending = self.selected.as_ref().and_then(|id| self.drafts.get(id))
            .and_then(|draft| draft.post.as_ref()).filter(|post| post.sending);
        let thinking = if self.stream_error.is_some() {
            None
        } else if let Some(transcript) = self.transcript.as_ref().filter(|t| t.pending.is_none()) {
            if let Some((cursor, started)) = transcript.thinking_since() {
                let snapshot = &self.open_work["desk"];
                let server_start = (snapshot["cursor"].as_u64() == Some(cursor))
                    .then(|| self.server_start(&snapshot["started_at_ms"]))
                    .flatten();
                Some(server_start.unwrap_or(working_status::Start::Local(started)))
            } else {
                sending.map(|post| working_status::Start::Local(post.started))
            }
        } else {
            None
        };
        let status = if self.stream_error.is_some() {
            Some("Reconnecting")
        } else if self.transcript.as_ref().and_then(|t| t.pending.as_ref()).is_some_and(|p| p.kind == PromptKind::Question) {
            Some(self.locale.text("fuzukue-client-waiting-for-response"))
        } else if self.transcript.is_none() && self.selected.is_some() {
            Some("Loading history")
        } else {
            None
        };
        let status = thinking.map(|start| {
            use working_status::{Dots, Elapsed, ElapsedKind, Pulse};
            let activity = self.desk_activity_label();
            let known = activity.is_some();
            h_flex()
                .min_w_0().w_full()
                .when(known, |row| row.child(div().mr(sizes::STATUS_GAP)
                    .child(Pulse::new("desk-activity", Dots::Work(cx.theme().primary), window, cx))))
                .child(div().min_w_0().truncate()
                    .child(activity.unwrap_or_else(|| self.locale.text("fuzukue-client-thinking").into())))
                .when(!known, |row| row.child(Pulse::new("desk-thinking", Dots::Thinking, window, cx)))
                .child(div().ml(sizes::STATUS_GAP)
                    .child(Elapsed::new("desk-thinking", self.locale, Some(start), ElapsedKind::Thinking, window, cx)))
                .into_any_element()
        }).or_else(|| status.map(|text| div().truncate().child(text).into_any_element()));

        use gpui_kit::base::ElementExt as _;
        let transcript = div()
            .id("history")
            .focusable()
            .on_key_down(cx.listener(|this, event, window, cx| {
                if let Some(down) = plain_arrow(event) {
                    this.scroll_history_line(down, window, cx);
                }
            }))
            .flex_1()
            .w_full()
            .min_w_0()
            .min_h_0()
            .child(
                list(self.scroll.clone(), cx.processor(|this, index, window, cx| {
                    this.conversation_row(index, window, cx)
                })).size_full()
            )
            .vertical_scrollbar(&self.scroll)
            .when(self.transcript.as_ref().is_some_and(|t| t.lines.is_empty() && !t.active && t.pending.is_none())
                && self.selected.is_some() && self.stream_error.is_none(), |view| {
                let l = self.locale;
                let title = self.selected.as_ref().and_then(|id| self.desk_chats().remove(id))
                    .unwrap_or_else(|| l.text("desk-untitled").into());
                view.relative().child(div().id("empty-chat").absolute().inset_0()
                    .overflow_y_scroll().p_3()
                    .child(desk_ui::group(cx).p_3().gap_2().max_w(px(480.)).mx_auto()
                        .child(desk_ui::context(desk_ui::CHAT, title, None,
                            l.text("desktop-write-here").into(), cx))
                        .child(h_flex().flex_wrap().gap_2()
                            .child(desk_ui::action("chat-files", desk_ui::FOLDER, l.text("menu-files-tab"), cx)
                                .on_click(cx.listener(|this, _, w, cx| this.open_files(files_tab::Pane::Main, w, cx))))
                            .child(desk_ui::action("chat-desk", desk_ui::BOOK, l.text("research-open"), cx)
                                .on_click(cx.listener(|this, _, w, cx| this.workspace_home(w, cx)))))))
            })
            .when(self.selected.is_none(), |view| {
                let l = self.locale;
                view.relative().child(div().id("chat-start").absolute().inset_0()
                    .overflow_y_scroll().p_3()
                    .child(desk_ui::section(l.text("desktop-start"), cx).max_w(px(420.)).mx_auto()
                        .when(self.fetching, |panel| panel.child(
                            desk_ui::status(l.text("fuzukue-client-search-loading"), false, cx)))
                        .when(self.list_error.is_some(), |panel| panel
                            .child(desk_ui::status(l.text("desktop-search-failed"), true, cx))
                            .child(touch_button("chat-refresh").outline().disabled(self.fetching)
                                .label(l.text("fuzukue-client-refresh"))
                                .on_click(cx.listener(|this, _, w, cx| this.load_threads(None, w, cx)))))
                        .child(desk_ui::action("start-chat", desk_ui::CHAT, l.text("fuzukue-client-new-thread"), cx)
                            .disabled(!self.tabs_available())
                            .on_click(cx.listener(|this, _, w, cx| this.create_thread(w, cx))))
                        .child(desk_ui::action("start-search", desk_ui::SEARCH, l.text("fuzukue-client-search"), cx)
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_search(w, cx))))
                        .child(desk_ui::action("start-desk", desk_ui::BOOK, l.text("research-open"), cx)
                            .on_click(cx.listener(|this, _, w, cx| this.workspace_home(w, cx))))))
            });

        v_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(background)
            .child(transcript.text_selection_region(self.history_selection))
            .children(self.selected.as_ref().and_then(|id| {
                use fuzukue_server_protocol::ConversationBackend;
                let backend = self.transcript.as_ref().filter(|t| !t.active)?.reconnect?;
                let message = match backend {
                    ConversationBackend::Codex => "fuzukue-client-reconnect-codex",
                    ConversationBackend::Claude => "fuzukue-client-reconnect-claude",
                };
                let id = id.clone();
                Some(v_flex().w_full().max_w(px(CHAT_COLUMN_WIDTH)).mx_auto().px(padding)
                    .pb_2().gap_1().items_start()
                    .child(div().text_sm().child(self.locale.text(message)))
                    .child(touch_button("reconnect-backend")
                        .label(self.locale.text("fuzukue-client-reconnect-backend"))
                        .disabled(!self.can_send(&self.drafts[&id]))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.action(id.clone(), Request::ReconnectBackend {
                                thread_id: id.clone(), backend,
                            }, None, window, cx);
                        }))))
            }))
            .children(self.selected.as_ref().and_then(|id| {
                let draft = &self.drafts[id];
                let transcript = self.transcript.as_ref()?;
                let enabled = self.stream_error.is_none() && !draft.action_pending;
                let approval = transcript
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.kind == PromptKind::Approval);
                approval.then(|| {
                    desk_ui::actions().justify_start()
                        .px(padding)
                        .pb_2()
                        .child(touch_button("approve").outline()
                            .label(self.locale.text("chat-approve"))
                            .disabled(!enabled)
                            .on_click(cx.listener(|this, _, window, cx| this.decide(true, window, cx))))
                        .child(touch_button("decline").ghost()
                            .label(self.locale.text("chat-decline"))
                            .disabled(!enabled)
                            .on_click(cx.listener(|this, _, window, cx| this.decide(false, window, cx))))
                })
            }))
            .children(self.selected.as_ref().map(|id| {
                let draft = &self.drafts[id];
                let input = draft.input.clone();
                let answering = self.pending_answer(draft).is_some();
                let answering_worker = self.worker_answer(draft).is_some();
                let has_text = !input.read(cx).value().trim().is_empty();
                let files = &draft.attachments.pending;
                let has_content = has_text || !files.is_empty();
                let ready = files.iter().all(|file| file.ready_attachment().is_some());
                let enabled = self.can_send(draft) && if answering {
                    has_text
                } else {
                    ready && has_content
                };
                let sending = draft.post.as_ref().is_some_and(|post| post.sending);
                let active = self.transcript.as_ref().is_some_and(|transcript| transcript.active);
                let turn = self.transcript.as_ref().and_then(Transcript::turn_cursor);
                let stopping = active && !has_content;
                // A press belongs to the action and turn shown when it started.
                let action_scope = if stopping {
                    ("composer-stop", turn.unwrap_or_default())
                } else {
                    ("composer-send", 0)
                };
                let send_disabled = if stopping {
                    self.stream_error.is_some() || draft.action_pending || sending
                } else {
                    !enabled
                };
                let label = if stopping {
                    self.locale.text("chat-stop-reply")
                } else if sending {
                    self.locale.text("chat-sending")
                } else if answering {
                    self.locale.text("chat-answer")
                } else if self.followup_cursor().is_some() {
                    self.locale.text("fuzukue-client-followup-queue")
                } else {
                    self.locale.text("chat-send")
                };
                let thread = id.clone();
                let send_button = touch_button("send")
                    .icon(if stopping { IconName::Square } else { IconName::ArrowUp })
                    .tooltip(label)
                    .accessibility_label(label)
                    .when_else(stopping, |button| button.outline(), |button| button.primary())
                    .disabled(send_disabled)
                    .when(send_disabled, |button| button.bg(send_tint))
                    .on_click(cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                        if this.selected.as_ref() != Some(&thread) {
                            return;
                        }
                        if !stopping {
                            this.send(window, cx);
                        } else if event.standard_click() && event.click_count() == 1 {
                            // A second click after a quick send must not stop the turn.
                            this.cancel(turn, window, cx);
                        }
                    }));
                v_flex()
                    .id("chat-composer")
                    .w_full()
                    .max_w(px(CHAT_COLUMN_WIDTH))
                    .mx_auto()
                    .px(padding)
                    .pb_2()
                    .when(answering_worker, |composer| {
                        composer.child(
                            h_flex()
                                .gap_2()
                                .text_sm()
                                .text_color(muted)
                                .child(self.locale.text("chat-answering-worker"))
                                .child(
                                    desk_ui::action("leave-worker-answer", desk_ui::BACK,
                                        self.locale.text("chat-back-to-chat"), cx)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            if let Some(thread) = &this.selected {
                                                let draft = this.drafts.get_mut(thread).expect("selected draft");
                                                draft.worker_answer = None;
                                                draft.input.read(cx).focus_handle(cx).focus(window, cx);
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    })
                    .when(draft.post.as_ref().is_some_and(|post| !post.sending) && draft.error.is_some(),
                        |body| body.child(desk_ui::status(self.locale.text("desktop-send-error"), true, cx)))
                    .children(self.followup_panel(id, cx))
                    .when(!files.is_empty(), |composer| composer.child(self.pending_files(id, cx)))
                    .children(draft.progress.as_ref().map(|peek| self.inline_progress(id, peek, cx)))
                    .child(self.chat_status_row(id, status, width < px(540.), cx))
                    .child(
                        h_flex()
                            .id("chat-input-box")
                            .items_end()
                            .gap(sizes::TARGET_GAP)
                            .rounded_lg()
                            .border_1()
                            .border_color(border)
                            .p(sizes::TARGET_GAP)
                            .child(touch_button("attach")
                                .icon(IconName::Plus).outline()
                                .tooltip(self.locale.text("fuzukue-client-attach"))
                                .accessibility_label(self.locale.text("fuzukue-client-attach"))
                                .disabled(sending || files.len() >= fuzukue_server_protocol::MAX_MESSAGE_ATTACHMENTS)
                                .on_click(cx.listener(|this, _, _, cx| this.choose_files(cx))))
                            .child(
                                v_flex()
                                    .min_h(sizes::CONTROL_HEIGHT)
                                    .justify_center()
                                    .flex_1()
                                    .min_w_0()
                                    .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                                        this.composer_arrow(false, window, cx);
                                    }))
                                    .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                                        this.composer_arrow(true, window, cx);
                                    }))
                                    .capture_action(cx.listener(
                                        move |this, action: &Enter, window, cx| {
                                            if composing(&input, window, cx) {
                                                cx.stop_propagation();
                                            } else if action.secondary && !action.shift {
                                                this.send(window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .child(
                                        fonts::prose_editor(
                                            sizes::touch_textarea(
                                                &draft.input, self.locale.text("chat-write-a-message"),
                                            ),
                                            1.,
                                            cx,
                                        )
                                            .when_some(fonts::editing(cx).size(), |input, size| {
                                                input.line_height(px(24.).max(size * 1.5))
                                            })
                                            .on_paste({
                                                let client = cx.weak_entity();
                                                move |item, _, cx| client.update(cx, |this, cx| {
                                                    this.paste_files(item, cx)
                                                }).unwrap_or(false)
                                            }),
                                    ),
                            )
                            .child(div().id(action_scope).child(send_button)),
                    )
            }))
    }
}

fn plain_arrow(event: &gpui_kit::KeyDownEvent) -> Option<bool> {
    if event.keystroke.modifiers.number_of_modifiers() != 0 {
        return None;
    }
    match event.keystroke.key.as_str() {
        "up" => Some(false),
        "down" => Some(true),
        _ => None,
    }
}

impl Client {
    fn composer_arrow(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.selected.as_ref().and_then(|id| self.drafts.get(id)) else {
            return;
        };
        let input = draft.input.read(cx);
        // MoveUp and MoveDown also have modified bindings on macOS.
        if window.modifiers().number_of_modifiers() == 0
            && input.focus_handle(cx).is_focused(window)
            && input.vertical_arrow_at_edge(down, cx)
        {
            self.scroll_history_line(down, window, cx);
        }
    }

    fn scroll_history_line(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.main_menu_open || self.close_request.is_some() || window.has_active_dialog(cx)
            || window.has_marked_text(cx) || self.scroll.is_scrollbar_dragging()
        {
            return;
        }
        let mut offset = self.scroll.scroll_px_offset_for_scrollbar();
        let line = window.line_height();
        offset.y += if down { -line } else { line };
        // Wheel coordinates clamp at both ends and resume tail following at the bottom.
        self.scroll.set_offset_from_wheel(offset);
        // Programmatic scrolling skips the list's scroll handler. Up must also
        // fetch another page when the loaded suffix fits in the viewport.
        if !down && self.scroll.logical_scroll_top().item_ix == 0 {
            self.load_older_history(false, cx);
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for Client {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sidebar.update_viewport(window);
        let sidebar_visible = self.sidebar.visible();
        let sidebar_width = self.sidebar.width(window);
        let overlay = self.sidebar.overlays_work(window);
        let (right_area, below) = match self.right_area_content(window, cx) {
            Some((width, panel)) if width == px(0.) => (None, Some(panel)),
            side => (side, None),
        };
        let frame = gpui_kit::component::window_paddings(window);
        let document_inset = self.sidebar.inset(window) + frame.left + frame.right
            + right_area.as_ref().map_or(px(0.), |(width, _)| *width);
        let foreground = cx.theme().foreground;
        let (content, protect_sidebar_edge) = if let Some(search) = self.search_panel(cx) {
            (search, true)
        } else if self.right_area == Some(RightArea::History) {
            (self.history_panel(cx), true)
        } else if self.research.active {
            (self.research_panel(window.viewport_size().width - document_inset, cx), true)
        } else if let Some(files) = self.files_panes.main() {
            (files.clone().into_any_element(), true)
        } else if let Some(memo) = self.active_memo(cx) {
            (memo, true)
        } else {
            let current = if self.book_active { self.book.clone().map(Ok) } else { self.active_document() };
            match current {
                Some(Ok(viewer)) => {
                    if viewer.read(cx).horizontal_inset != document_inset {
                        viewer.update(cx, |viewer, cx| {
                            viewer.horizontal_inset = document_inset;
                            cx.notify();
                        });
                    }
                    let app_open = viewer.read(cx).app_workspace_number().is_some();
                    let command = if app_open {
                        self.app_chat_bar(&viewer, window.viewport_size().width - document_inset, window, cx)
                    } else {
                        self.document_command(&viewer, cx)
                    };
                    let document = v_flex().relative().size_full()
                        .when(self.main_menu_open || self.close_request.is_some(), |content| {
                            content.capture_key_down(|event, _, cx| {
                                if plain_arrow(event).is_some() {
                                    cx.stop_propagation();
                                }
                            })
                        })
                        .child(div().flex_1().min_h_0().w_full().child(viewer.clone()))
                        .children(command)
                        .into_any_element();
                    (document, true)
                }
                Some(Err(message)) => (div().p_4().child(message).into_any_element(), false),
                None => (self.conversation(window.viewport_size().width - document_inset, window, cx).into_any_element(), false),
            }
        };
        let (sidebar_grip, sidebar_line) = (sidebar_visible && !overlay)
            .then(|| self.sidebar_divider(sidebar_width, protect_sidebar_edge, cx))
            .unzip();
        let minor_notice = self.minor_notice(window, cx);
        v_flex()
            .relative()
            .track_focus(&self.tab_focus)
            .size_full()
            .text_color(foreground)
            .on_drop(cx.listener(|this, paths: &gpui_kit::ExternalPaths, _, cx| {
                this.record_active_tab_use(cx);
                if let Some(thread) = this.selected.clone() {
                    this.queue_paths(thread, paths.paths().to_vec(), cx);
                }
            }))
            .child(self.title_bar(window, cx))
            .child(
                h_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    // The tab scrollbar handles presses before the grip.
                    .children(sidebar_grip)
                    .children((sidebar_visible && !overlay).then(|| self.sidebar(sidebar_width, cx)))
                    .child(
                        v_flex().flex_1().size_full().min_w_0().child(
                            div().flex_1().min_h_0().w_full()
                                .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                                    this.record_active_tab_use(cx);
                                }))
                                .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.desk_interaction(cx)))
                                .on_scroll(cx.listener(|this, _, _, cx| {
                                    this.desk_interaction(cx);
                                    this.record_active_tab_use(cx);
                                }))
                                .child(content),
                        ).children(below),
                    )
                    .children(right_area.map(|(_, panel)| panel))
                    .children(sidebar_line)
                    .when(overlay, |body| {
                        let (grip, line) = self.sidebar_divider(sidebar_width, false, cx);
                        body.child(div().absolute().inset_0().occlude()
                            .child(div().id("sidebar-backdrop").absolute().inset_0().left(sidebar_width)
                                .bg(gpui_kit::black().opacity(0.25))
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.sidebar.dismiss_overlay(w);
                                    cx.notify();
                                })))
                            .child(grip)
                            .child(self.sidebar(sidebar_width, cx))
                            .child(line))
                    }),
            )
            .children(self.tab_notice(cx))
            .children(minor_notice)
            .children(self.client_update_popup(cx))
            .children(self.folder_picker.clone())
    }
}

fn permission_label(locale: &Locale, mode: PermissionMode) -> &'static str {
    locale.text(match mode {
        PermissionMode::Confirm => "chat-ask-every-time",
        PermissionMode::AcceptEdits => "chat-approve-edits-automatically",
        PermissionMode::Plan => "chat-plan-only",
        PermissionMode::Auto => "chat-permission-auto",
        PermissionMode::AllowAll => "chat-permission-allow-all",
    })
}

fn unexpected(response: Response) -> anyhow::Error {
    match response {
        Response::Error { message, .. } => anyhow::anyhow!("{message}"),
        _ => anyhow::anyhow!("Unexpected response from fuzukue-server"),
    }
}

mod update_operator;

fn client_locale() -> Locale {
    cfg!(feature = "headless-shot")
        .then(|| std::env::var("FUZUKUE_HARNESS_LANG").ok())
        .flatten()
        .and_then(|tag| Locale::supported(&tag))
        .or_else(|| sys_locale::get_locales().find_map(|tag| Locale::supported(&tag)))
        .unwrap_or_else(|| Locale::supported("en").expect("English locale"))
}

fn launch_args(args: impl IntoIterator<Item = OsString>) -> Result<(Option<SocketAddr>, Option<PathBuf>)> {
    let mut args = args.into_iter();
    let mut document = None;
    let mut address = None;
    while let Some(arg) = args.next() {
        if arg == "--document" && document.is_none() {
            document = Some(args.next().context("Expected a local document path")?.into());
        } else if address.is_none() && !arg.to_string_lossy().starts_with('-') {
            address = Some(arg.to_string_lossy().parse::<SocketAddr>()
                .context("Expected a TCP address such as 127.0.0.1:7878")?);
        } else {
            bail!("Usage: fuzukue-client [ADDRESS] [--document PATH]");
        }
    }
    Ok((address, document))
}

fn client_profile() -> Option<PathBuf> {
    std::env::var_os("FUZUKUE_CLIENT_STATE_DIR").map(PathBuf::from)
}

fn client_state_dir() -> PathBuf {
    client_profile().unwrap_or_else(|| fuzukue_proto::compat::state_home().join("fuzukue/client"))
}

fn main() -> Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--build-id")) {
        if cfg!(all(windows, target_arch = "x86_64", feature = "dev-relay"))
            && std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--dev-update"))
        {
            println!("{} dev-client-v1", env!("FUZUKUE_CLIENT_BUILD_ID"));
        } else if cfg!(all(windows, target_arch = "x86_64", feature = "dev-relay"))
            && std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--dev-head"))
        {
            println!("{} dev-head-v1", env!("FUZUKUE_CLIENT_BUILD_ID"));
        } else {
            println!("{}", env!("FUZUKUE_CLIENT_BUILD_ID"));
        }
        return Ok(());
    }
    #[cfg(all(windows, feature = "dev-relay"))]
    if fuzukue_server::remote_enrollment::dev::client(std::env::args_os().skip(1).collect())? {
        return Ok(());
    }
    #[cfg(windows)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--send-client-key")) {
        return fuzukue_server::remote_enrollment::send_client_key(std::env::args_os().skip(2));
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--v2-health")) {
        let address: SocketAddr = std::env::args().nth(2).context("Missing local server")?.parse()?;
        ensure!(address.ip().is_loopback(), "Expected a local server");
        smol::block_on(wire::Connection::connect(address))?;
        println!("{}", env!("FUZUKUE_CLIENT_BUILD_ID"));
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if std::env::var_os("FUZUKUE_V2_PROFILE").is_none() {
        use std::os::unix::process::CommandExt;
        let home = PathBuf::from(std::env::var_os("HOME").context("No home directory")?);
        let base = home.join("Library/Application Support/fuzukue/v2");
        let app = home.join("Applications/fuzukue-v2.app/Contents");
        if base.join("github-v2.json").is_file()
            && std::env::current_exe()? == app.join("MacOS/fuzukue-client")
        {
            let python = std::fs::read_to_string(base.join("github-python"))?;
            let error = std::process::Command::new(python.trim_end())
                .arg("-I").arg(app.join("Resources/activate_v2.py")).arg("launch").arg(base).args(std::env::args_os().skip(1)).exec();
            return Err(error.into());
        }
    }
    if client_profile().is_some_and(|path| !path.is_absolute()) {
        bail!("FUZUKUE_CLIENT_STATE_DIR must use an absolute path");
    }
    let mut args = std::env::args_os().skip(1).peekable();
    #[cfg(feature = "dev-relay")]
    if cfg!(windows) && std::env::var_os("FUZUKUE_REMOTE_ENROLLED").is_some()
        && client_push::dev::startup(args.next())?
    {
        return Ok(());
    }
    if let Some(flag) = args.next_if(client_push::update_command_requested) {
        return client_push::command(flag, args);
    }
    #[cfg(windows)]
    if std::env::var_os("FUZUKUE_STABLE_WINDOWS_LAUNCHER").is_some() {
        use windows::{core::HSTRING, Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID};

        let id = include_str!("../../../fuzukue-launcher/AppUserModelID.txt").trim_ascii();
        // SAFETY: The ID is a terminated string and lives through the call.
        if let Err(error) = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(id)) } {
            eprintln!("Could not set the Fuzukue taskbar identity: {error}");
        }
    }
    let _update_lease = fuzukue_server_protocol::update::runtime_lease()?;
    if let Some(flag) = args.next_if(|arg| arg == "--apply-update" || arg == "--update-status") {
        return update_operator::run(&flag.to_string_lossy(), args);
    }
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    if args.next_if(|arg| arg == "--headless-document").is_some() {
        let path = args.next().context("Expected a local document path")?;
        let output = args.next().context("Expected capture output directory")?;
        return rich_document::shot::run(path.into(), output.into());
    }
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    let capture = if args.next_if(|arg| arg == "--headless-shot").is_some() {
        Some((
            args.next()
                .context("Expected capture output directory")?
                .into(),
            args.next().context("Expected fixture address")?,
        ))
    } else {
        None
    };
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    if let Some((output, address)) = capture {
        let attachments = args.next_if(|arg| arg == "--attachments").is_some();
        let editor = args.next_if(|arg| arg == "--document-workspace").is_some();
        let rename = match args.next_if(|arg| arg == "--document-rename" || arg == "--document-rename-restart") {
            Some(flag) => Some(flag == "--document-rename-restart"),
            None => None,
        };
        let (address, document) = launch_args(std::iter::once(address).chain(args))?;
        return shot::run(output, address.context("Expected fixture address")?, attachments, editor, rename, document);
    }

    #[cfg(windows)]
    if args.next_if(|arg| arg == "--recover-local").is_some() {
        let root = args.next().context("Expected the local installation root")?;
        ensure!(args.next().is_none(), "Usage: fuzukue-client --recover-local INSTALL_ROOT");
        return toryo_core::update_channel::handoff::NativeClient::recover_previous(std::path::Path::new(&root));
    }
    #[cfg(windows)]
    let native_root = if args.next_if(|arg| arg == "--local-install").is_some() {
        Some(PathBuf::from(args.next().context("Expected the local installation root")?))
    } else {
        None
    };
    let choose_connection = args.next_if(|arg| arg == "--choose-connection").is_some();
    let (address, document) = launch_args(args)?;
    ensure!(!choose_connection || address.is_none(), "Choose either a connection or a fixed address");
    #[cfg(windows)]
    let (address, local, failure) = if let Some(root) = &native_root {
        ensure!(address.is_none(), "Choose either a local installation or a remote address");
        if client_profile().is_none() {
            std::env::set_var("FUZUKUE_CLIENT_STATE_DIR", root.join("client-profile"));
        }
        match toryo_core::update_channel::handoff::NativeClient::start(root) {
            Ok(local) => {
                (Some(local.address()), Some(local), None)
            }
            Err(error) => (None, None, Some(format!("{error:#}"))),
        }
    } else {
        (remote_enrollment::initialize(address)?, None, None)
    };
    #[cfg(not(windows))]
    let failure = None;
    #[cfg(not(windows))]
    let address = remote_enrollment::initialize(address)?;
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            #[cfg(target_os = "macos")]
            developer::set_dock_icon();
            cx.set_quit_mode(gpui_kit::QuitMode::LastWindowClosed);
            #[cfg(windows)]
            if let Some(local) = local {
                if let Some(root) = native_root {
                    cx.set_global(enrollment_commands::NativeEnrollment(root));
                }
                let executor = cx.background_executor().clone();
                cx.spawn(async move |cx| {
                    loop {
                        executor.timer(std::time::Duration::from_millis(200)).await;
                        if local.shutdown_requested().unwrap_or(false) {
                            let _ = cx.update(|cx| cx.quit());
                            break;
                        }
                    }
                }).detach();
            }
            gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                appearance::restore(window, cx);
                cx.new(|cx| connections::Launcher::with_startup_error(
                    client_state_dir().join(connections::FILE_NAME), address, document, failure, choose_connection, window, cx,
                ))
            })
            .expect("open fuzukue-client window");
        });
    Ok(())
}

fn window_options(cx: &gpui_kit::App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(980.), px(690.)),
            cx,
        ))),
        window_decorations: Some(gpui_kit::WindowDecorations::Client),
        ..gpui_kit::component::TitleBar::window_options()
    }
}
