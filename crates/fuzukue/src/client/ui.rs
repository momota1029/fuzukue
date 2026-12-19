//! Local half of desk_ui_v1. The owning post task drops all handles on EOF.
use crate::{
    document_browser::FolderAction, files_tab::Pane, title_bar::MenuGroup,
    work_pane::WorkSelection, Client, RightArea,
};
use fuzukue_server_protocol::{
    ui::{Action, AppSnapshot, Args, Command, Kind, Policy, Receipt, Scope, Status, Tab, WindowState},
    DocumentLocator, EditorTab, EditorTabTarget,
};
use gpui_kit::{component::WindowExt as _, Context, EntityId, Window};
use std::collections::HashMap;

#[derive(Clone, PartialEq)]
enum Target {
    Editor(EditorTab),
    App(super::app_chat::AppKey),
    Files(EntityId, Option<String>),
}

#[derive(Default)]
pub(super) struct Session {
    // An app-originated post must never follow the user to a different VM.
    workspace: Option<super::app_chat::AppKey>,
    handles: HashMap<u32, Target>,
    issued: std::collections::HashSet<u32>,
    // Never serialize draft text, locator, selection or the fingerprint.
    edit: Option<(u32, DocumentLocator, [u8; 32])>,
    opening: Option<EditorTab>,
    plan_key: Option<String>,
    review: Option<(u32, Action, u32)>,
    app_call: Option<(u32, smol::channel::Receiver<Result<u64, ()>>)>,
}

impl Session {
    pub(super) fn for_workspace(key: super::app_chat::AppKey) -> Self {
        Self { workspace: Some(key), ..Self::default() }
    }

    fn handle(&mut self, target: Target) -> u32 {
        if let Some((&id, _)) = self.handles.iter().find(|(_, t)| **t == target) {
            return id;
        }
        loop {
            let id = rand::random::<u32>();
            if id != 0 && self.issued.insert(id) {
                self.handles.insert(id, target);
                return id;
            }
        }
    }

    fn blocked(client: &Client, window: &mut Window, cx: &mut Context<Client>) -> bool {
        Self::blocked_except_plan(client, false, window, cx)
    }

    fn blocked_except_plan(
        client: &Client,
        allow_plan: bool,
        window: &mut Window,
        cx: &mut Context<Client>,
    ) -> bool {
        #[cfg(any(windows, all(target_os = "linux", feature = "headless-shot")))]
        if client
            .launcher
            .as_ref()
            .and_then(|l| l.upgrade())
            .is_some_and(|l| l.read(cx).connection_picker_open())
        {
            return true;
        }
        !client.tabs_available()
            || client.folder_picker.is_some()
            || client.activating.is_some()
            || window.has_active_dialog(cx)
            || window.has_marked_text(cx)
            || client.research.desk_busy(allow_plan)
    }

    fn window(c: &Client) -> WindowState {
        use fuzukue_server_protocol::ui::Pane;
        WindowState {
            sidebar: c.sidebar.visible(),
            search: c.sidebar_search.visible,
            menu: c.main_menu_open || c.add_menu_open,
            research: c.research.active,
            update: c.client_update.visible_offer().is_some(),
            right: c.right_area.map(|r| match r {
                RightArea::References => Pane::References,
                RightArea::Progress => Pane::Progress,
                RightArea::History => Pane::History,
                RightArea::Inbox => Pane::Inbox,
                RightArea::Files => Pane::Files,
            }),
        }
    }

    fn state(&mut self, client: &Client, source: &EditorTab, cx: &Context<Client>) -> Vec<Tab> {
        let mut tabs = Vec::new();
        for (i, t) in client.tabs.iter().enumerate() {
            let kind = match t.opening.target {
                EditorTabTarget::Document { .. } => Kind::Document,
                EditorTabTarget::Memo { .. } => Kind::Memo,
                EditorTabTarget::Conversation { .. } => Kind::Conversation,
            };
            let tab = self.handle(Target::Editor(t.opening.clone()));
            tabs.push(Tab {
                tab,
                kind,
                source: t.opening == *source,
                active: client.active_tab == Some(i) && !client.local_tab_active(),
                pinned: t.pinned,
                dirty: client.tab_has_draft(t, cx),
            });
        }
        // A bundled app has no server document. Issue this handle only to the
        // originating workspace post and revoke it once another VM is selected.
        if let Some(key) = self.workspace {
            if let Some(book) = client.book.as_ref().filter(|book| {
                client.book_active && !client.sidebar_search.visible
                    && client.right_area != Some(RightArea::History)
                    && book.entity_id() == key.0
                    && book.read(cx).app_workspace_number() == Some(key.1)
            }) {
                tabs.push(Tab {
                    tab: self.handle(Target::App(key)),
                    kind: Kind::App,
                    active: true,
                    source: false,
                    pinned: false,
                    dirty: book.read(cx).app_has_draft(),
                });
            }
        }
        for t in client
            .files_panes
            .tabs
            .iter()
            .chain(client.files_panes.right())
        {
            let id = t.entity_id();
            let right = client
                .files_panes
                .right()
                .is_some_and(|r| r.entity_id() == id);
            let active = if right {
                client.right_area == Some(RightArea::Files)
            } else {
                client.files_panes.active == Some(id)
            };
            tabs.push(Tab {
                tab: self.handle(Target::Files(id, t.read(cx).preview_id())),
                kind: if right { Kind::FilesRight } else { Kind::Files },
                source: false,
                active,
                pinned: false,
                dirty: t.read(cx).desk_reader_busy(cx),
            });
        }
        self.handles
            .retain(|id, _| tabs.iter().any(|t| t.tab == *id));
        tabs
    }

    /// None means the action has already been dispatched and only its result may be polled.
    pub(super) fn receive(
        &mut self,
        client: &mut Client,
        source: &EditorTab,
        command: &Command,
        sequence: u32,
        dispatched: bool,
        expired: bool,
        window: &mut Window,
        cx: &mut Context<Client>,
    ) -> Option<Receipt> {
        let mut review_children = Vec::new();
        let mut app = None;
        let status = match command {
            Command::State => Status::Applied,
            Command::Review { tab, action } => {
                if dispatched {
                    if expired {
                        Status::Busy
                    } else if client.activating.is_some() || client.fetching || client.tab_busy {
                        return None;
                    } else if client.selected_opening.as_ref() != Some(source)
                        || client.local_tab_active()
                        || Self::blocked(client, window, cx)
                    {
                        Status::Stale
                    } else {
                        let viewer = client
                            .tabs
                            .iter()
                            .find(|t| {
                                self.handles.get(tab) == Some(&Target::Editor(t.opening.clone()))
                            })
                            .and_then(|t| t.viewer.as_ref());
                        if let Some(viewer) = viewer {
                            if *action == Action::SaveAll {
                                review_children = viewer.read(cx).desk_children();
                            }
                            self.review = Some((*tab, *action, sequence + 1));
                            Status::Applied
                        } else {
                            Status::Stale
                        }
                    }
                } else if action.spec().policy != Policy::Confirm
                    || Self::blocked(client, window, cx)
                    || client.local_tab_active()
                    || client.main_menu_open
                    || client.add_menu_open
                    || client.sidebar_search.visible
                {
                    Status::Busy
                } else {
                    self.review = None;
                    let matches = client
                        .active_tab
                        .and_then(|i| client.tabs.get(i))
                        .is_some_and(|t| {
                            self.handles.get(tab) == Some(&Target::Editor(t.opening.clone()))
                                && !t.is_saving(cx)
                                && self.edit.as_ref().is_some_and(|(h, loc, hash)| {
                                    h == tab
                                        && t.document.as_ref().is_some_and(|d| &d.locator == loc)
                                        && t.viewer.as_ref().is_some_and(|v| {
                                            v.read(cx).desk_fingerprint(cx).as_ref() == Some(hash)
                                        })
                                })
                        });
                    if let Some(i) = client
                        .tabs
                        .iter()
                        .position(|t| &t.opening == source)
                        .filter(|_| matches)
                    {
                        client.activate_tab(i, window, cx);
                        return None;
                    } else {
                        Status::Stale
                    }
                }
            }
            Command::Open {
                document_id,
                locator,
                line,
                column,
                page,
                paper,
            } if dispatched => {
                if expired {
                    Status::Queued
                } else if client.tab_busy || client.activating.is_some() || client.fetching {
                    return None;
                } else if Self::blocked(client, window, cx) {
                    Status::Busy
                } else {
                    let target = EditorTabTarget::Document {
                        document_id: document_id.clone(),
                    };
                    if let Some(i) = client.tab_index(&target) {
                        let t = &client.tabs[i];
                        if t.document.as_ref().is_none_or(|d| &d.locator != locator)
                            || self.opening.as_ref().is_some_and(|o| o != &t.opening)
                        {
                            Status::Stale
                        } else if client.active_tab != Some(i) || client.local_tab_active() {
                            if *paper {
                                Status::Queued
                            } else {
                                Status::Stale
                            }
                        } else if let Some(viewer) = &t.viewer {
                            self.opening = Some(t.opening.clone());
                            if viewer.read(cx).read_failed() {
                                Status::Failed
                            } else if !viewer.read(cx).desk_ready()
                                || viewer
                                    .read(cx)
                                    .remote_pdf()
                                    .is_some_and(|pdf| pdf.read(cx).page_count() == 0)
                            {
                                return None;
                            } else {
                                let status = viewer.update(cx, |v, cx| {
                                    v.desk_position(*line, *column, *page, window, cx)
                                });
                                if status == Status::Applied && !paper {
                                    let handle = self.handle(Target::Editor(t.opening.clone()));
                                    self.edit = viewer
                                        .read(cx)
                                        .desk_fingerprint(cx)
                                        .map(|hash| (handle, locator.clone(), hash));
                                }
                                status
                            }
                        } else {
                            Status::Failed
                        }
                    } else {
                        Status::Failed
                    }
                }
            }
            Command::Run { action, args } if action.spec().name.starts_with("plan_") => {
                let key = client.research.plan_key();
                if *action != Action::PlanOpen && (key.is_none() || key != self.plan_key.as_deref())
                {
                    Status::Stale
                } else if Self::blocked_except_plan(client, key.is_some(), window, cx) {
                    Status::Busy
                } else {
                    let status = self.run(client, source, *action, args, window, cx);
                    if matches!(
                        status,
                        Status::Applied | Status::Queued | Status::Confirmation
                    ) {
                        self.plan_key = client.research.plan_key().map(str::to_owned);
                    }
                    status
                }
            }
            _ if Self::blocked(client, window, cx) => Status::Busy,
            Command::AppView { tab } | Command::AppCall { tab, .. } => {
                if client.main_menu_open || client.add_menu_open || client.sidebar_search.visible
                    || client.right_area == Some(RightArea::History)
                {
                    Status::Busy
                } else if let Some((viewer, _)) = client.active_app_host().filter(|(viewer, opening)| {
                    let Some(number) = viewer.read(cx).app_workspace_number() else { return false };
                    let key = (viewer.entity_id(), number);
                    if self.workspace != Some(key) { return false; }
                    match opening {
                        None => self.handles.get(tab) == Some(&Target::App(key)),
                        Some(editor) => self.handles.get(tab) == Some(&Target::Editor((*editor).clone()))
                            && self.edit.as_ref().is_some_and(|(id, locator, _)| {
                                id == tab && client.active_tab.and_then(|i| client.tabs.get(i))
                                    .and_then(|t| t.document.as_ref()).is_some_and(|d| &d.locator == locator)
                            }),
                    }
                }) {
                    let result = match command {
                        Command::AppView { .. } => viewer.read(cx).desk_app_view(),
                        Command::AppCall { session, revision, name, arguments, .. } => {
                            if !dispatched {
                                match viewer.update(cx, |v, cx| {
                                    v.desk_app_call(session, *revision, name, arguments, cx)
                                }) {
                                    Ok(receiver) => {
                                        self.app_call = Some((sequence, receiver));
                                        return None;
                                    }
                                    Err(status) => Err(status),
                                }
                            } else if viewer.read(cx).desk_app_session() != Some(session.as_str()) {
                                Err(Status::Stale)
                            } else if let Some((_, receiver)) = self.app_call.as_ref()
                                .filter(|(id, _)| *id == sequence)
                            {
                                match receiver.try_recv() {
                                    Ok(Ok(revision)) => Ok(AppSnapshot {
                                        session: session.clone(),
                                        revision,
                                        tools: vec![],
                                        screen: vec![],
                                    }),
                                    Ok(Err(())) => Err(Status::Failed),
                                    Err(smol::channel::TryRecvError::Closed) => Err(Status::Stale),
                                    Err(_) if expired => Err(Status::Queued),
                                    Err(_) => return None,
                                }
                            } else {
                                Err(Status::Stale)
                            }
                        }
                        _ => unreachable!(),
                    };
                    self.app_call = None;
                    match result {
                        Ok(snapshot) => {
                            app = Some(snapshot);
                            Status::Applied
                        }
                        Err(status) => status,
                    }
                } else {
                    Status::Stale
                }
            }
            Command::Open {
                document_id, paper, ..
            } => {
                let target = EditorTabTarget::Document {
                    document_id: document_id.clone(),
                };
                self.opening = client
                    .tab_index(&target)
                    .map(|i| client.tabs[i].opening.clone());
                self.edit = None;
                if *paper {
                    client
                        .pending_papers
                        .push_back((source.clone(), document_id.clone()));
                    client.open_queued_documents(window, cx);
                } else {
                    if client.main_menu_open
                        || client.add_menu_open
                        || client.sidebar_search.visible
                        || client.active_tab.is_some_and(|i| {
                            client.tabs[i].opening == *source
                                && client.tab_has_draft(&client.tabs[i], cx)
                        })
                    {
                        return Some(Receipt {
                            sequence,
                            status: Status::Busy,
                            window: Self::window(client),
                            tabs: self.state(client, source, cx),
                            blocked: true,
                            review_children: vec![],
                            app: None,
                        });
                    }
                    client.open_document_id(document_id.clone(), window, cx);
                }
                return None;
            }
            Command::Run { action, args }
                if action.spec().policy == Policy::Confirm
                    && self.review.take() != args.tab.map(|tab| (tab, *action, sequence)) =>
            {
                Status::Stale
            }
            Command::Run { action, args } => self.run(client, source, *action, args, window, cx),
        };
        cx.notify();
        let mut receipt = Receipt {
            sequence,
            status,
            window: Self::window(client),
            tabs: self.state(client, source, cx),
            blocked: Self::blocked(client, window, cx),
            review_children,
            app,
        };
        if receipt.app.is_some() && serde_json::to_vec(&receipt)
            .map_or(true, |bytes| bytes.len() >= 128 * 1024)
        {
            receipt.app = None;
            receipt.status = Status::OutOfRange;
        }
        Some(receipt)
    }

    fn run(
        &mut self,
        c: &mut Client,
        source: &EditorTab,
        action: Action,
        args: &Args,
        window: &mut Window,
        cx: &mut Context<Client>,
    ) -> Status {
        use Action::*;
        use Status::*;
        if (c.main_menu_open || c.add_menu_open)
            && !matches!(
                action,
                MenuClose
                    | MenuItem
                    | MenuCreate
                    | FileMenu
                    | ConnectionMenu
                    | DeveloperMenu
                    | ViewMenu
            )
            || c.sidebar_search.visible && !matches!(action, Search | SearchOpen | SearchQuery)
        {
            return Busy;
        }
        let index = args.line.unwrap_or(1).saturating_sub(1) as usize;
        let query = args.query.as_deref().unwrap_or_default();
        let text = args.text.as_deref().unwrap_or_default();
        match action.spec().scope {
            Scope::Chat if c.selected_opening.as_ref() != Some(source) || c.local_tab_active() => {
                return Stale;
            }
            Scope::Tab | Scope::Active | Scope::Files => {
                let Some(handle) = args.tab else { return Stale };
                match self.handles.get(&handle).cloned() {
                    Some(Target::Files(id, preview)) => {
                        let main = c
                            .files_panes
                            .tabs
                            .iter()
                            .find(|t| t.entity_id() == id)
                            .cloned();
                        let right = c
                            .files_panes
                            .right()
                            .filter(|t| t.entity_id() == id)
                            .cloned();
                        if !main
                            .as_ref()
                            .or(right.as_ref())
                            .is_some_and(|t| t.read(cx).preview_id() == preview)
                        {
                            return Stale;
                        }
                        if action == TabFocus {
                            if main.is_some() {
                                c.activate_files(id, window, cx);
                            } else if right.is_some() {
                                c.open_files(Pane::Right, window, cx);
                            } else {
                                return Stale;
                            }
                            return Applied;
                        }
                        if right.is_some() && c.right_area != Some(RightArea::Files)
                            || main.is_some() && c.files_panes.active != Some(id)
                        {
                            return Stale;
                        }
                        let Some(tab) = main.or(right) else {
                            return Stale;
                        };
                        if action == FilesOutput {
                            let Some(id) = tab.read(cx).preview_manuscript() else {
                                return Unavailable;
                            };
                            c.open_manuscript_pdf(id, window, cx);
                            return if c.tab_busy { Queued } else { Busy };
                        }
                        if action == OtherPane {
                            return c.desk_other_pane(&tab, window, cx);
                        }
                        if action == TabClose {
                            if tab.read(cx).desk_reader_busy(cx) {
                                return Busy;
                            }
                            c.close_files(id, window, cx);
                            return Applied;
                        }
                        return tab.update(cx, |t, cx| t.desk_action(action, args, window, cx));
                    }
                    Some(Target::Editor(opening)) => {
                        let Some(i) = c.tabs.iter().position(|t| t.opening == opening) else {
                            return Stale;
                        };
                        let t = &c.tabs[i];
                        match action {
                            TabMove => {
                                let Some(j) = c
                                    .tabs
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, other)| other.pinned == t.pinned)
                                    .nth(index)
                                    .map(|(j, _)| j)
                                else {
                                    return OutOfRange;
                                };
                                let active = c.active_tab.map(|i| c.tabs[i].opening.clone());
                                let tab = c.tabs.remove(i);
                                c.tabs.insert(j, tab);
                                c.window_tab_order =
                                    c.tabs.iter().map(|t| t.opening.clone()).collect();
                                c.active_tab =
                                    active.and_then(|a| c.tabs.iter().position(|t| t.opening == a));
                                return Applied;
                            }
                            CardPin => {
                                let Some(resource) = crate::research::Resource::from_tab(t) else {
                                    return Unavailable;
                                };
                                return c.desk_pin(resource, window, cx);
                            }
                            MemoAppend if c.active_tab == Some(i) && !c.local_tab_active() => {
                                let Some(memo) = &t.memo else {
                                    return Unavailable;
                                };
                                if memo.dirty(cx) || memo.saving || text.is_empty() {
                                    return Busy;
                                }
                                memo.input.update(cx, |input, cx| {
                                    let end = input.value().len();
                                    input.replace_range_atomically(end..end, text, window, cx);
                                });
                                return Queued;
                            }
                            ThreadArchive => {
                                let EditorTabTarget::Conversation { thread_id } = &opening.target
                                else {
                                    return Unavailable;
                                };
                                if opening == *source || c.tab_has_draft(t, cx) || t.is_saving(cx) {
                                    return Busy;
                                }
                                return c.desk_tab_change(
                                    opening.clone(),
                                    crate::Request::SetThreadArchived {
                                        thread_id: thread_id.clone(),
                                        archived: true,
                                    },
                                    window,
                                    cx,
                                );
                            }
                            MemoFocus if c.active_tab == Some(i) && !c.local_tab_active() => {
                                let Some(memo) = &t.memo else {
                                    return Unavailable;
                                };
                                memo.focus(window, cx);
                                return Applied;
                            }
                            TabFocus => {
                                c.activate_tab(i, window, cx);
                                return if c.tab_busy || c.activating.is_some() {
                                    Queued
                                } else if c.active_tab == Some(i) && !c.local_tab_active() {
                                    Applied
                                } else {
                                    Unavailable
                                };
                            }
                            TabPin | TabUnpin => {
                                if t.pinned == (action == TabPin) {
                                    return Applied;
                                }
                                c.set_tab_pinned(opening, action == TabPin, window, cx);
                                return Queued;
                            }
                            TabClose => {
                                if opening == *source
                                    || t.is_saving(cx)
                                    || c.tab_has_draft(t, cx) && !t.has_unsaved_changes(cx)
                                {
                                    return Busy;
                                }
                                c.close_tab(&opening, window, cx);
                                return if c.close_request.is_some() {
                                    Confirmation
                                } else if c.tab_busy {
                                    Queued
                                } else {
                                    Busy
                                };
                            }
                            TabRename => {
                                c.open_tab_rename(&opening, window, cx);
                                return if window.has_active_dialog(cx) {
                                    Confirmation
                                } else {
                                    Unavailable
                                };
                            }
                            _ => {}
                        }
                        // Approval controls are rendered in the sending chat. Only that
                        // chat may replace the selected editor while a decision is pending.
                        let reviewed_in_chat = action.spec().policy == Policy::Confirm
                            && c.selected_opening.as_ref() == Some(source);
                        if action.spec().scope != Scope::Active
                            || c.local_tab_active()
                            || (if action.spec().policy == Policy::Confirm {
                                !reviewed_in_chat
                                    || !c.active_tab.is_some_and(|j| c.tabs[j].opening == *source)
                            } else {
                                c.active_tab != Some(i)
                            })
                        {
                            return Stale;
                        }
                        let (Some(doc), Some(viewer)) = (&t.document, &t.viewer) else {
                            return Unavailable;
                        };
                        if action.spec().policy == Policy::Confirm
                            && !self.edit.as_ref().is_some_and(|(h, loc, hash)| {
                                *h == handle
                                    && *loc == doc.locator
                                    && viewer.read(cx).desk_fingerprint(cx).as_ref() == Some(hash)
                            })
                        {
                            return Stale;
                        }
                        if matches!(action, Reconnect | AnotherChat) {
                            use fuzukue_server_protocol::{
                                DocumentParentExpectation as Parent, Request,
                            };
                            if c.tab_has_draft(t, cx) || t.is_saving(cx) {
                                return Busy;
                            }
                            let expected_parent =
                                doc.parent.as_ref().map_or(Parent::Unassigned, |p| {
                                    Parent::Thread {
                                        thread_id: p.thread_id.clone(),
                                    }
                                });
                            let document_id = doc.id.clone();
                            let client_request_id = format!("ui-{:032x}", rand::random::<u128>());
                            let request = if action == Reconnect {
                                if !c.threads.iter().any(|t| t.id == query) {
                                    return Stale;
                                }
                                Request::ReconnectDocument {
                                    document_id,
                                    expected_parent,
                                    client_request_id,
                                    thread_id: query.into(),
                                }
                            } else {
                                Request::NewDocumentConversation {
                                    document_id,
                                    expected_parent,
                                    client_request_id,
                                }
                            };
                            return c.desk_tab_change(opening, request, window, cx);
                        }
                        if matches!(action, FolderOfFile | PreviewFile | ReadFile) {
                            use crate::document_content::{DocumentFile, Media};
                            let file = DocumentFile {
                                id: doc.id.clone(),
                                locator: doc.locator.clone(),
                            };
                            match action {
                                FolderOfFile => {
                                    let locator = &file.locator;
                                    let root = fuzukue_server_protocol::DocumentRoot {
                                        toryo_id: locator.toryo_id.clone(),
                                        name: locator.toryo_id.clone(),
                                        root_id: locator.root_id.clone(),
                                    };
                                    let path = locator
                                        .relative_path
                                        .rsplit_once('/')
                                        .map_or("", |(folder, _)| folder);
                                    let path = if path.is_empty()
                                        && locator.relative_path.starts_with('/')
                                    {
                                        "/".to_owned()
                                    } else if path.ends_with(':') {
                                        format!("{path}/")
                                    } else {
                                        path.to_owned()
                                    };
                                    c.switch_folder(root, path, window, cx);
                                }
                                PreviewFile
                                    if !matches!(file.media(), Media::Pdf)
                                        && c.files_panes
                                            .right()
                                            .is_none_or(|t| !t.read(cx).has_reader()) =>
                                {
                                    c.preview_chat_file(file, window, cx);
                                }
                                ReadFile if !matches!(file.media(), Media::Image(_)) => {
                                    c.open_desk_reader(file, None, window, cx)
                                }
                                _ => return Unavailable,
                            }
                            return Queued;
                        }
                        let status =
                            viewer.update(cx, |v, cx| v.desk_action(action, args, window, cx));
                        if status == Applied {
                            self.edit = viewer
                                .read(cx)
                                .desk_fingerprint(cx)
                                .map(|hash| (handle, doc.locator.clone(), hash));
                        }
                        if reviewed_in_chat && matches!(status, Applied | Queued) {
                            c.activate_tab(i, window, cx);
                        }
                        return status;
                    }
                    Some(Target::App(_)) | None => return Stale,
                }
            }
            _ => {}
        }
        match action {
            AddMenu => {
                c.add_menu_open = true;
                Applied
            }
            Report => {
                c.open_report(window, cx);
                if window.has_active_dialog(cx) {
                    Confirmation
                } else {
                    Unavailable
                }
            }
            MenuCreate
                if c.add_menu_open
                    || c.main_menu_open && c.main_menu_group == Some(MenuGroup::File) =>
            {
                let choice = match query {
                    "chat_new" => NewChat,
                    "memo_new" => NewMemo,
                    "file_create_dialog" => FileCreate,
                    _ => return Unavailable,
                };
                c.close_main_menu(cx);
                c.add_menu_open = false;
                return self.run(c, source, choice, &Args::default(), window, cx);
            }
            MenuItem => {
                // Only view commands with no parameters can pass through this menu.
                let choice = match (c.main_menu_group.filter(|_| c.main_menu_open), query) {
                    (Some(MenuGroup::File), "files_main") => FilesMain,
                    (Some(MenuGroup::File), "files_right") => FilesRight,
                    (Some(MenuGroup::File), "file_picker") => FilePicker,
                    (Some(MenuGroup::File), "folder_picker") => FolderPicker,
                    (Some(MenuGroup::File), "path_picker") => PathPicker,
                    (Some(MenuGroup::View), "sidebar_toggle") => Sidebar,
                    (Some(MenuGroup::View), "settings_open") => Settings,
                    (Some(MenuGroup::View), "references_open") => References,
                    (Some(MenuGroup::View), "history_open") => History,
                    (Some(MenuGroup::View), "inbox_open") => Inbox,
                    (Some(MenuGroup::Connection), "connection_dialog") => Connection,
                    (None, "workspace_home") if c.add_menu_open => Home,
                    (None, "files_main") if c.add_menu_open => FilesMain,
                    _ => return Unavailable,
                };
                c.close_main_menu(cx);
                c.add_menu_open = false;
                return self.run(c, source, choice, &Args::default(), window, cx);
            }
            SidebarWidth => c.sidebar.desk_width(args.column.unwrap_or(0) as f32),
            PaneWidth if c.right_area.is_some() => {
                c.right_pane.desk_width(args.column.unwrap_or(0) as f32)
            }
            SearchOpen => c.desk_search_result(index, window, cx),
            FontSelect => {
                if crate::fonts::desk_font(query, text, args.column.unwrap_or_default(), cx) {
                    Applied
                } else {
                    OutOfRange
                }
            }
            Usage => {
                let address = c.address;
                cx.spawn(async move |view, cx| {
                    if let Ok(crate::Response::RateLimits { providers }) =
                        crate::wire::command(address, &crate::Request::GetRateLimits).await
                    {
                        let _ = view.update(cx, |client, cx| {
                            client.rate_limits = providers;
                            client.schedule_rate_limit_reset(cx);
                            cx.notify();
                        });
                    }
                })
                .detach();
                Queued
            }
            Proposal => {
                let Some(transcript) = &c.transcript else {
                    return Unavailable;
                };
                let mut refs = transcript.document_edits.iter().collect::<Vec<_>>();
                refs.sort_by_key(|(n, _)| **n);
                let Some((_, reference)) = refs.get(index) else {
                    return OutOfRange;
                };
                c.preview_document_edit((*reference).clone(), window, cx);
                Queued
            }
            Issues | ResultOpen | Followup | ChatDraft => {
                let Some(thread) = c.selected.clone() else {
                    return Stale;
                };
                if action == Issues {
                    c.open_issue_threads(thread, None, window, cx);
                    return if window.has_active_dialog(cx) {
                        Confirmation
                    } else {
                        Unavailable
                    };
                }
                if action == ResultOpen {
                    if !c.transcript.as_ref().is_some_and(|t| {
                        t.lines
                            .iter()
                            .any(|l| l.result_id.as_deref() == Some(query))
                    }) {
                        return Stale;
                    }
                    c.get_result(thread, query.into(), window, cx);
                    return Queued;
                }
                let Some(draft) = c.drafts.get(&thread) else {
                    return Stale;
                };
                if text.trim().is_empty()
                    || draft.action_pending
                    || draft.followup_edit.is_some()
                    || draft.post.is_some()
                    || draft.worker_answer.is_some()
                {
                    return Busy;
                }
                if action == ChatDraft {
                    draft.input.update(cx, |input, cx| {
                        let end = input.value().len();
                        input.replace_range_atomically(end..end, text, window, cx);
                    });
                    Applied
                } else {
                    let Some(cursor) = c.followup_cursor() else {
                        return Stale;
                    };
                    let Some(entry) = c
                        .followups
                        .as_ref()
                        .and_then(|list| list.get(index))
                        .cloned()
                    else {
                        return OutOfRange;
                    };
                    c.edit_followup(cursor, &entry, window, cx);
                    let Some(edit) = &c.drafts[&thread].followup_edit else {
                        return Stale;
                    };
                    edit.input
                        .update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
                    Confirmation
                }
            }
            TabRestore => {
                c.restore_tab(window, cx);
                Queued
            }
            TabRefresh => {
                c.refresh_tabs(window, cx);
                Queued
            }
            Previous if c.previous_place().is_some() => {
                c.previous_work(window, cx);
                Queued
            }
            Switch => {
                c.switch_work(window, cx);
                if window.has_active_dialog(cx) {
                    Confirmation
                } else {
                    Unavailable
                }
            }
            Home => {
                c.workspace_home(window, cx);
                Applied
            }
            Research => {
                c.open_research(false, window, cx);
                Applied
            }
            ResearchRefresh if c.research.active => {
                c.refresh_research(cx);
                Queued
            }
            Sidebar => {
                c.toggle_sidebar(window, cx);
                Applied
            }
            SearchQuery => {
                let Some(query) = args.query.as_ref() else {
                    return Unavailable;
                };
                if !c.sidebar_search.visible {
                    c.toggle_search(window, cx);
                }
                c.sidebar_search
                    .input
                    .update(cx, |input, cx| input.set_value(query.clone(), window, cx));
                Applied
            }
            Search => {
                c.toggle_search(window, cx);
                Applied
            }
            References | History | Inbox | PaneClose => {
                c.select_right_area(
                    match action {
                        References => Some(RightArea::References),
                        History => Some(RightArea::History),
                        Inbox => Some(RightArea::Inbox),
                        _ => None,
                    },
                    cx,
                );
                Applied
            }
            Work | Desk => {
                c.show_work((action == Desk).then_some(WorkSelection::Desk), cx);
                Applied
            }
            FilesMain | FilesRight => {
                c.open_files(
                    if action == FilesMain {
                        Pane::Main
                    } else {
                        Pane::Right
                    },
                    window,
                    cx,
                );
                Applied
            }
            FilePicker | FolderPicker | FileCreate => {
                if action == FileCreate
                    && !c
                        .tab_session
                        .as_ref()
                        .is_some_and(|s| s.can_create_file(c.address))
                {
                    return Unavailable;
                }
                let picker = match action {
                    FilePicker => FolderAction::OpenFile,
                    FolderPicker => FolderAction::Open,
                    _ => FolderAction::Create,
                };
                c.pick_folder(picker, c.main_menu_anchor.get(), window, cx);
                if c.folder_picker.is_some() || window.has_active_dialog(cx) {
                    Confirmation
                } else {
                    Queued
                }
            }
            PathPicker => {
                c.pick_document_path(window, cx);
                Confirmation
            }
            AddFolder => {
                c.pick_reference_folder(window, cx);
                Confirmation
            }
            MemoOpen => {
                let Some(memo_id) = args.query.clone() else {
                    return Unavailable;
                };
                c.open_tab(EditorTabTarget::Memo { memo_id }, window, cx);
                if c.activating.is_some() || c.tab_busy {
                    Queued
                } else {
                    Applied
                }
            }
            NewMemo => {
                c.create_memo(window, cx);
                Queued
            }
            NewChat => {
                c.create_thread(window, cx);
                Queued
            }
            GroupDissolve | QuestionNew | QuestionEdit | QuestionArchive | QuestionPreview
            | BreakQuote | CardMove | CardStep | GroupCreate | GroupRename | PlanPrepare
            | PlanBookRole | PlanSearch | PlanContinue | PlanStructure | PlanRead
            | PlanSupplement | PlanPage | PlanVisit | PlanVisitChat | PlanRequest | PlanBack
            | PlanReload | PlanConfigure | PlanPick | PlanRole | PlanChat | PlanChats
            | PlanTodos | PlanTodoStep | PlanAllPdf | PlanCite | PlanPdfList | PlanOpen
            | PlanGoal | PlanStep | PlanField | PlanMaterial | PlanDependency | PlanLink
            | PlanTodo | PlanMove | PlanBook | PlanDraft | PlanArtifact | PlanImport
            | PlanDelete | PlanSubmit | PlanReview | PlanAsk | PlanPdf | PlanSupplements => {
                c.desk_research_change(source, action, args, window, cx)
            }
            ResearchArchive | ResearchCurrent | ResearchQuestions | ResearchResume
            | ResearchBreak | ResearchNote => c.desk_research(action, source, window, cx),
            ChatFocus => {
                use gpui_kit::Focusable as _;
                let Some(draft) = c.selected.as_ref().and_then(|id| c.drafts.get(id)) else {
                    return Unavailable;
                };
                draft.input.read(cx).focus_handle(cx).focus(window, cx);
                Applied
            }
            ChatUp | ChatDown => {
                if c.scroll.is_scrollbar_dragging() {
                    return Busy;
                }
                let before = c.scroll.scroll_px_offset_for_scrollbar();
                c.scroll_history_line(action == ChatDown, window, cx);
                if c.scroll.scroll_px_offset_for_scrollbar() != before {
                    Applied
                } else if c.history_page_task.is_some() {
                    Queued
                } else {
                    OutOfRange
                }
            }
            ChatAttachment => {
                if c.selected
                    .as_ref()
                    .and_then(|id| c.drafts.get(id))
                    .is_none_or(|d| d.picking_attachments)
                {
                    return Busy;
                }
                c.choose_files(cx);
                Confirmation
            }
            ChatOlder | ChatAll => {
                if c.history_page_task.is_some() {
                    return Busy;
                }
                c.load_older_history(action == ChatAll, cx);
                if c.history_page_task.is_some() {
                    Queued
                } else {
                    Unavailable
                }
            }
            Todo => {
                let Some(id) = args.query.as_deref().and_then(|v| v.parse::<i64>().ok()) else {
                    return Unavailable;
                };
                let Some((index, todo)) = c
                    .work_todos()
                    .iter()
                    .enumerate()
                    .find(|(_, t)| t["id"].as_i64() == Some(id))
                else {
                    return Stale;
                };
                let spec = todo["spec"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| todo["text"].as_str())
                    .map(str::to_owned);
                let ids = c
                    .work_groups
                    .0
                    .get(index)
                    .into_iter()
                    .flatten()
                    .filter_map(|&i| Some(c.work_jobs().get(i)?["id"].as_str()?.to_owned()))
                    .collect();
                c.show_work(
                    Some(WorkSelection::Jobs {
                        ids,
                        todo_spec: spec,
                    }),
                    cx,
                );
                Applied
            }
            Job => {
                let Some(id) = args.query.as_ref() else {
                    return Unavailable;
                };
                if !c
                    .work_jobs()
                    .iter()
                    .any(|j| j["id"].as_str() == Some(id.as_str()))
                {
                    return Stale;
                }
                c.show_work(
                    Some(WorkSelection::Jobs {
                        ids: vec![id.clone()],
                        todo_spec: None,
                    }),
                    cx,
                );
                Applied
            }
            HistoryMore | HistoryRefresh if c.right_area == Some(RightArea::History) => {
                c.desk_load_commits(action == HistoryRefresh, cx)
            }
            ThemeDark | ThemeLight => {
                use crate::appearance::{self, Appearance};
                appearance::select(
                    if action == ThemeDark {
                        Appearance::Dark
                    } else {
                        Appearance::Light
                    },
                    window,
                    cx,
                );
                Applied
            }
            SoundEnable | SoundDisable => c.sound_setting.update(cx, |setting, cx| {
                let enabled = action == SoundEnable;
                if setting.enabled != enabled {
                    setting.toggle();
                    cx.notify();
                }
                if setting.enabled == enabled {
                    Applied
                } else {
                    Failed
                }
            }),
            Settings => {
                c.global_settings(window, cx);
                Confirmation
            }
            Connection => {
                c.connection_dialog(window, cx);
                Confirmation
            }
            Sound => {
                c.sound_setting
                    .update(cx, |setting, cx| setting.play(window, cx));
                Queued
            }
            UpdateReview | UpdateDismiss => {
                if c.client_update.review(action == UpdateDismiss) {
                    Applied
                } else {
                    Unavailable
                }
            }
            FileMenu | ConnectionMenu | DeveloperMenu | ViewMenu => {
                c.add_menu_open = false;
                c.main_menu_group = Some(match action {
                    FileMenu => MenuGroup::File,
                    ConnectionMenu => MenuGroup::Connection,
                    DeveloperMenu if c.developer.is_some() => MenuGroup::Developer,
                    ViewMenu => MenuGroup::View,
                    _ => return Unavailable,
                });
                c.main_menu_open = true;
                Applied
            }
            MenuClose => {
                c.add_menu_open = false;
                c.close_main_menu(cx);
                Applied
            }
            _ => Unavailable,
        }
    }
}

impl Client {
    fn desk_tab_change(
        &mut self,
        opening: EditorTab,
        request: crate::Request,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Status {
        use fuzukue_server_protocol::{Request, Response};
        let address = self.address;
        cx.spawn_in(w, async move |view, cx| {
            // A tab refresh reuses loaded viewers and skips their metadata.
            // Fetch the confirmed parent so the next command can use its ID
            // without reopening the viewer or disturbing a local edit.
            let result: anyhow::Result<_> = async {
                let reply = crate::wire::command(address, &request).await?;
                match (&opening.target, reply) {
                    (
                        EditorTabTarget::Document { document_id },
                        Response::DocumentParentChanged { document_id: id, thread_id },
                    ) if document_id == &id => {
                        let request = Request::GetDocument { document_id: id };
                        let Response::Document { document } = crate::wire::command(address, &request).await?
                        else {
                            anyhow::bail!("Missing document after conversation change");
                        };
                        anyhow::ensure!(&document.id == document_id
                            && document.parent.as_ref().is_some_and(|p| p.thread_id == thread_id));
                        Ok(Some(document))
                    }
                    (EditorTabTarget::Conversation { thread_id }, Response::Accepted { thread_id: id, .. })
                        if thread_id == &id => Ok(None),
                    _ => anyhow::bail!("Unexpected tab change receipt"),
                }
            }.await;
            let _ = view.update_in(cx, |client, w, cx| {
                if client.address != address {
                    return;
                }
                let Some(tab) = client.tabs.iter_mut().find(|t| t.opening == opening) else {
                    return;
                };
                if let Ok(updated) = result {
                    if let Some(document) = updated {
                        let Some(current) = tab.document.as_mut().filter(|d| {
                            d.id == document.id && d.locator == document.locator
                        }) else {
                            return;
                        };
                        current.parent = document.parent;
                    }
                    client.load_threads(None, w, cx);
                } else {
                    client.document_error = Some(client.locale.text("research-unavailable").into());
                }
                cx.notify();
            });
        })
        .detach();
        Status::Queued
    }
}

#[test]
fn normalized_page_coordinates_reject_missing_or_invalid_edges() {
    let mut args = Args {
        column: Some(1),
        line: Some(1),
        end_column: Some(10000),
        end_line: Some(10000),
        ..Default::default()
    };
    assert_eq!(pdf_points(&args), Some([0., 0., 1., 1.]));
    for bad in [None, Some(0), Some(10001), Some(u32::MAX)] {
        args.line = bad;
        assert_eq!(pdf_points(&args), None);
    }
}

pub(crate) fn pdf_points(args: &Args) -> Option<[f32; 4]> {
    let values = [args.column?, args.line?, args.end_column?, args.end_line?];
    values
        .iter()
        .all(|n| (1..=10000).contains(n))
        .then(|| values.map(|v| (v - 1) as f32 / 9999.))
}

pub(crate) fn pdf_selection<T: 'static>(
    pdf: &gpui_kit::Entity<gpui_pdf::PdfView>,
    args: &Args,
    area: bool,
    cx: &mut Context<T>,
) -> Status {
    use gpui_pdf::NormPoint;
    let Some([x, y, r, b]) = pdf_points(args) else {
        return Status::OutOfRange;
    };
    let Some(page) = args.page.and_then(|n| n.checked_sub(1)) else {
        return Status::OutOfRange;
    };
    match pdf.update(cx, |p, cx| {
        p.select_page_span(
            page as usize,
            NormPoint { x, y },
            NormPoint { x: r, y: b },
            area,
            cx,
        )
    }) {
        Some(true) => Status::Applied,
        Some(false) => Status::OutOfRange,
        None => Status::Busy,
    }
}
