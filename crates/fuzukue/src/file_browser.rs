//! Folder navigation and file search within the workspace.

mod workspace_tree;
pub(crate) use workspace_tree::FileOperation;

use std::{collections::{HashMap, VecDeque}, time::Duration};

use fuzukue_proto::{
    ClientMsg, FileEntry, FileKind, FilePage, ResolvedFile, FILE_BROWSER_PROTOCOL,
};
use gpui_kit::{
    base::Disableable as _,
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex, ActiveTheme as _, Sizable as _, WindowExt as _,
    },
    div, point, prelude::*, px, AnyElement, App, Context, Entity, FocusHandle,
    Focusable as _, Keystroke, Pixels, ScrollHandle, Task, Window,
};

use crate::{focused_composition, icons::Symbol, RightPane, Workbench};

type Page = Result<FilePage, String>;

#[derive(Default)]
pub(super) struct Files {
    next_request: u64,
    listings: HashMap<String, Page>,
    pending: HashMap<u64, String>,
    last_dir: String,
    pub(super) hidden: bool,
    recent: VecDeque<String>,
    browser: Option<Browser>,
    artifact: Option<(u64, u64, String)>,
    clipboard_path: Option<u64>,
    tree: workspace_tree::WorkspaceTree,
    sidebar_opening: Option<(u64, u64, FileEntry)>,
    sidebar_error: Option<String>,
    document: Option<DocumentForm>,
    pub(super) paper_file: Option<(String, String)>,
}

enum CreationTarget {
    Material { session: String },
    Workspace { dir: String },
}

struct DocumentForm {
    input: Entity<InputState>,
    target: CreationTarget,
    request: Option<u64>,
    error: Option<String>,
}

struct Browser {
    previous: RightPane,
    previous_settings: bool,
    previous_focus: Option<FocusHandle>,
    input: Entity<InputState>,
    dir: String,
    typed_base: String,
    filter: String,
    search_on: bool,
    search: Option<u64>,
    search_task: Option<Task<()>>,
    matches: Option<Page>,
    selected: usize,
    scroll: ScrollHandle,
}

impl Files {
    pub(super) fn request(&mut self) -> u64 {
        self.next_request += 1;
        self.next_request
    }

    pub(super) fn take_workspace_items(&mut self) -> Self {
        Self {
            tree: std::mem::take(&mut self.tree),
            listings: std::mem::take(&mut self.listings),
            recent: std::mem::take(&mut self.recent),
            last_dir: std::mem::take(&mut self.last_dir),
            hidden: std::mem::take(&mut self.hidden),
            ..Self::default()
        }
    }

    pub(super) fn restore_workspace_items(&mut self, saved: Self) {
        self.tree = saved.tree;
        self.listings = saved.listings;
        self.recent = saved.recent;
        self.last_dir = saved.last_dir;
        self.hidden = saved.hidden;
    }

    pub(super) fn reset(&mut self) {
        let next_request = self.next_request;
        *self = Self {
            next_request,
            ..Self::default()
        };
    }

    fn page(&self) -> Option<&Page> {
        let browser = self.browser.as_ref()?;
        if browser.searching() {
            browser.matches.as_ref()
        } else {
            self.listings.get(&browser.dir)
        }
    }

    fn rows(&self) -> Vec<&FileEntry> {
        let Some(browser) = &self.browser else {
            return Vec::new();
        };
        let Some(Ok(page)) = self.page() else {
            return Vec::new();
        };
        if browser.searching() {
            page.entries.iter().collect()
        } else {
            let (_, query) = typed_location(&browser.typed_base, &browser.filter);
            filter_entries(&page.entries, query)
        }
    }
}

impl Browser {
    fn owns_focus(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    fn searching(&self) -> bool {
        self.search_on || self.filter.starts_with('/')
    }

    fn reset_results(&mut self) {
        self.selected = 0;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.search = None;
        self.search_task = None;
        self.matches = None;
    }
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.into()
    } else {
        format!("{dir}/{name}")
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn breadcrumbs(root: &str, dir: &str) -> Vec<(String, String)> {
    let mut segments = vec![(root.into(), String::new())];
    let mut path = String::new();
    for segment in dir.split('/').filter(|segment| !segment.is_empty()) {
        path = join(&path, segment);
        segments.push((segment.into(), path.clone()));
    }
    segments
}

fn filter_entries<'a>(entries: &'a [FileEntry], query: &str) -> Vec<&'a FileEntry> {
    let query = query.to_lowercase();
    if query.is_empty() {
        return entries.iter().collect();
    }
    let mut matches: Vec<_> = entries
        .iter()
        .filter_map(|entry| {
            let name = entry.name.to_lowercase();
            let offset = name.find(&query)?;
            Some(((name != query, offset), entry))
        })
        .collect();
    matches.sort_by_key(|(rank, _)| *rank);
    matches.into_iter().map(|(_, entry)| entry).collect()
}

fn typed_location<'a>(base: &str, input: &'a str) -> (String, &'a str) {
    match input.rsplit_once('/') {
        Some((dir, tail))
            if !dir.starts_with('/')
                && dir.split('/').all(|part| !matches!(part, "" | "." | "..")) =>
        {
            (join(base, dir), tail)
        }
        _ => (base.into(), input),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum PickerKey {
    Select(usize),
    Open,
    Parent,
    Close,
}

fn picker_key(
    key: &str,
    selected: usize,
    count: usize,
    empty: bool,
    folder: bool,
) -> Option<PickerKey> {
    match key {
        "up" if count > 0 => Some(PickerKey::Select(selected.saturating_sub(1))),
        "down" if count > 0 => Some(PickerKey::Select((selected + 1).min(count - 1))),
        "enter" if count > 0 => Some(PickerKey::Open),
        "right" if folder => Some(PickerKey::Open),
        "left" | "backspace" if empty => Some(PickerKey::Parent),
        "escape" => Some(PickerKey::Close),
        _ => None,
    }
}

impl Workbench {
    pub(super) fn file_browser_supported(&self) -> bool {
        self.protocol >= FILE_BROWSER_PROTOCOL
    }

    pub(super) fn open_file_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file_browser_at(self.files.last_dir.clone(), window, cx);
    }

    pub(super) fn toggle_file_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right == RightPane::WorkspaceFolder && !self.settings_open {
            self.close_file_browser(window, cx);
        } else {
            self.open_file_browser(window, cx);
        }
    }

    pub(super) fn open_workspace_link_directory(
        &mut self, dir: String, hidden: bool, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if hidden != self.files.hidden {
            self.files.hidden = hidden;
            self.files.listings.clear();
            self.files.pending.clear();
        }
        self.open_file_browser_at(dir, window, cx);
    }

    fn open_file_browser_at(&mut self, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.file_browser_supported() {
            return;
        }
        self.close_palette(window, cx);
        let previous = self.right;
        let previous_settings = self.settings_open;
        self.open_folder_overview(dir.clone(), cx);
        if self.files.browser.is_none() {
            self.create_folder_controls(previous, window, cx);
            self.files.browser.as_mut().unwrap().previous_settings = previous_settings;
        }
        self.navigate_files(dir, true, window, cx);
    }

    fn create_folder_controls(&mut self, previous: RightPane, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr!("file-browser-name-placeholder"))
        });
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change)
                && this.right == RightPane::WorkspaceFolder
                && this.files.browser.as_ref().is_some_and(|browser| browser.input == *input)
            {
                let value = input.read(cx).value().to_string();
                this.file_filter_changed(value, cx);
            }
        }).detach();
        self.files.browser = Some(Browser {
            previous,
            previous_settings: self.settings_open,
            previous_focus: window.focused(cx),
            input,
            dir: String::new(),
            typed_base: String::new(),
            filter: String::new(),
            search_on: false,
            search: None,
            search_task: None,
            matches: None,
            selected: 0,
            scroll: ScrollHandle::new(),
        });
    }

    pub(super) fn sync_folder_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.files.tree.folder.clone().unwrap_or_default();
        if self.files.browser.is_none() {
            self.create_folder_controls(RightPane::None, window, cx);
        }
        if self.files.browser.as_ref().is_some_and(|browser| browser.typed_base != dir) {
            self.navigate_files(dir, false, window, cx);
        }
    }

    pub(super) fn close_file_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_right_pane(cx);
        if let Some(browser) = self.files.browser.take() {
            let owns_focus = browser.owns_focus(window, cx);
            self.right = browser.previous;
            self.settings_open = browser.previous_settings;
            if owns_focus {
                browser.previous_focus.unwrap_or_else(|| self.view_focus.clone()).focus(window, cx);
            }
        }
        cx.notify();
    }

    fn request_file_list(&mut self, dir: &str, cx: &mut Context<Self>) {
        if self.files.listings.contains_key(dir)
            || self.files.pending.values().any(|path| path == dir)
        {
            return;
        }
        let request = self.files.request();
        if self
            .out
            .send(ClientMsg::ListFiles {
                request,
                dir: dir.into(),
                hidden: self.files.hidden,
            })
            .is_ok()
        {
            self.files.pending.insert(request, dir.into());
        } else {
            self.files
                .listings
                .insert(dir.into(), Err(tr!("file-browser-disconnected").into()));
        }
        cx.notify();
    }

    pub(super) fn on_file_list(
        &mut self, request: u64, result: Page, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Err(result) = self.receive_flyout_list(request, result, window, cx) else { return };
        if let Some(dir) = self.files.pending.remove(&request) {
            self.files.listings.insert(dir, result);
        }
    }

    fn show_file_dir(&mut self, dir: &str, cx: &mut Context<Self>) {
        let Some(browser) = &mut self.files.browser else {
            return;
        };
        browser.dir = dir.into();
        self.request_file_list(dir, cx);
    }

    fn navigate_files(
        &mut self,
        dir: String,
        focus_search: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(browser) = &mut self.files.browser else {
            return;
        };
        browser.typed_base = dir.clone();
        browser.search_on = false;
        browser.filter.clear();
        browser.reset_results();
        let input = browser.input.clone();
        self.files.last_dir = dir.clone();
        self.show_file_dir(&dir, cx);
        input.update(cx, |input, cx| input.set_value("", window, cx));
        if focus_search {
            input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn file_filter_changed(&mut self, value: String, cx: &mut Context<Self>) {
        let Some(browser) = &mut self.files.browser else {
            return;
        };
        browser.filter = value;
        browser.reset_results();
        if browser.searching() {
            self.queue_file_search(cx);
        } else {
            let (dir, _) = typed_location(&browser.typed_base, &browser.filter);
            self.show_file_dir(&dir, cx);
        }
        cx.notify();
    }

    fn queue_file_search(&mut self, cx: &mut Context<Self>) {
        let request = self.files.request();
        let Some(browser) = &mut self.files.browser else {
            return;
        };
        let query = browser
            .filter
            .strip_prefix('/')
            .unwrap_or(&browser.filter)
            .to_owned();
        let message = ClientMsg::FindFiles {
            request,
            query,
            hidden: self.files.hidden,
            recent: self.files.recent.iter().cloned().collect(),
        };
        browser.search = Some(request);
        browser.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.out.send(message).is_err() {
                    this.on_file_matches(request, Err(tr!("file-browser-disconnected").into()));
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn on_file_matches(&mut self, request: u64, result: Page) {
        if let Some(browser) = &mut self.files.browser {
            if browser.search == Some(request) {
                browser.matches = Some(result);
            }
        }
    }

    fn toggle_hidden_files(&mut self, cx: &mut Context<Self>) {
        self.files.hidden = !self.files.hidden;
        self.files.listings.clear();
        self.files.pending.clear();
        let Some(browser) = &mut self.files.browser else {
            return;
        };
        browser.reset_results();
        let dir = browser.dir.clone();
        let searching = browser.searching();
        self.show_file_dir(&dir, cx);
        self.refresh_open_folder_lists(cx);
        if searching {
            self.queue_file_search(cx);
        }
        cx.notify();
    }

    pub(super) fn file_picker_key(
        &mut self,
        event: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.right != RightPane::WorkspaceFolder
            || self.settings_open
            || event.modifiers.number_of_modifiers() != 0
        {
            return false;
        }
        let Some(browser) = &self.files.browser else {
            return false;
        };
        let key = event.key.as_str();
        let input = &browser.input;
        if !input.read(cx).focus_handle(cx).is_focused(window)
            || focused_composition(input, window, cx)
        {
            return false;
        }
        let rows = self.files.rows();
        let folder = rows
            .get(browser.selected)
            .is_some_and(|entry| entry.kind == FileKind::Directory);
        let empty = input.read(cx).value().is_empty();
        let dir = browser.dir.clone();
        let selected = browser.selected;
        match picker_key(key, selected, rows.len(), empty, folder) {
            Some(PickerKey::Select(index)) => {
                let browser = self.files.browser.as_mut().unwrap();
                if browser.selected != index {
                    browser.selected = index;
                    browser.scroll.scroll_to_item(index);
                    cx.notify();
                }
            }
            Some(PickerKey::Open) => self.open_selected_file(cx),
            Some(PickerKey::Parent) if !dir.is_empty() => self.open_folder_overview(parent(&dir).into(), cx),
            Some(PickerKey::Parent) => return false,
            Some(PickerKey::Close) => self.close_file_browser(window, cx),
            None => return false,
        }
        true
    }

    fn open_selected_file(&mut self, cx: &mut Context<Self>) {
        let Some(browser) = &self.files.browser else {
            return;
        };
        let Some(entry) = self
            .files
            .rows()
            .get(browser.selected)
            .map(|entry| (*entry).clone())
        else {
            return;
        };
        self.open_overview_entry(entry, cx);
    }

    pub(super) fn resolve_material_artifact(&mut self, path: &str) -> bool {
        if !self.file_browser_supported() || crate::materials::relative_path(path).is_none() {
            return false;
        }
        let request = self.files.request();
        if self.out.send(ClientMsg::ResolveFile {
            request, path: path.into(), lookup_deck: true,
        }).is_err() {
            return false;
        }
        self.files.artifact = Some((request, self.material_generation(), path.into()));
        true
    }

    pub(super) fn copy_resolved_file_path(&mut self, path: String) {
        let request = self.files.request();
        if self.out.send(ClientMsg::ResolveFile { request, path, lookup_deck: false }).is_ok() {
            self.files.clipboard_path = Some(request);
        }
    }

    pub(super) fn on_file_resolved(
        &mut self,
        request: u64,
        result: Result<ResolvedFile, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files.clipboard_path == Some(request) {
            self.files.clipboard_path = None;
            if let Ok(ResolvedFile { absolute: Some(path), .. }) = result {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(path));
            }
            return;
        }
        if self.files.sidebar_opening.as_ref().is_some_and(|(pending, _, _)| *pending == request) {
            let (_, generation, entry) = self.files.sidebar_opening.take().unwrap();
            if generation == self.material_generation() {
                match result {
                    Ok(_) => {
                        let session = self.materials_flyout_session().map(str::to_owned);
                        self.close_workspace_file_flyout(cx);
                        self.sidebar.mobile_open = false;
                        if let Some(session) = &session {
                            self.select_thread(session.clone(), cx);
                            self.sidebar.closed_threads.remove(session);
                        }
                        self.files.last_dir = parent(&entry.path).into();
                        self.files.recent.retain(|recent| recent != &entry.path);
                        self.files.recent.push_front(entry.path.clone());
                        self.files.recent.truncate(50);
                        self.files.browser = None;
                        self.open_workspace_tree_file(entry.path, window, cx, session.is_some());
                    }
                    Err(error) if crate::materials::is_pdf(&entry.path) => {
                        self.close_workspace_file_flyout(cx);
                        self.show_pdf_path_error(entry.path, Some(error), cx);
                    }
                    Err(error) => {
                        self.files.sidebar_error = Some(tr!("workbench-cannot-open", path = entry.path, e = error));
                    }
                }
                cx.notify();
            }
            return;
        }
        if self.files.artifact.as_ref().is_some_and(|(pending, _, _)| *pending == request) {
            let (_, generation, path) = self.files.artifact.take().unwrap();
            if generation == self.material_generation() {
                match result {
                    Ok(resolved) => {
                        if let Some(deck) = resolved.deck.filter(|deck| deck.card.is_some()) {
                            self.open_paper_from_chat(deck.path, deck.card, cx);
                        } else {
                            self.open_non_card_artifact(path, window, cx);
                        }
                    }
                    Err(error) if crate::materials::is_pdf(&path) => {
                        self.show_pdf_path_error(path, Some(error), cx);
                    }
                    Err(error) => {
                        self.notice = Some(tr!("workbench-cannot-open", path = path, e = error).into());
                        cx.notify();
                    }
                }
            }
            return;
        }
    }
}


impl Workbench {
    pub(super) fn start_new_document(&mut self, session: String, window: &mut Window, cx: &mut Context<Self>) {
        self.start_creation(CreationTarget::Material { session }, window, cx);
    }

    fn start_new_file(&mut self, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        self.start_creation(CreationTarget::Workspace { dir }, window, cx);
    }

    fn start_creation(&mut self, target: CreationTarget, window: &mut Window, cx: &mut Context<Self>) {
        let (title, destination) = match &target {
            CreationTarget::Material { .. } => (tr!("thread-new-document"), None),
            CreationTarget::Workspace { dir } => (tr!("menu-new-file"), Some(if dir.is_empty() {
                self.file_root_name().to_owned()
            } else {
                join(self.file_root_name(), dir)
            })),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("thread-document-name")));
        cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && !crate::composing(input, window, cx) {
                this.request_new_document(cx);
            }
        }).detach();
        self.files.document = Some(DocumentForm { input: input.clone(), target, request: None, error: None });
        let view = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let body = view.update(cx, |this, cx| {
                let form = this.files.document.as_ref()?;
                Some(v_flex().gap_3()
                    .children(destination.as_ref().map(|path| h_flex().gap_2().min_w_0()
                        .child(Symbol::Folder.tinted(cx.theme().muted_foreground).size(px(16.)))
                        .child(div().min_w_0().text_sm().child(path.clone()))))
                    .child(Input::new(&input).id("document-name").disabled(form.request.is_some()))
                    .children(form.error.as_ref().map(|error| div().id("document-create-error").text_sm().text_color(cx.theme().danger).child(error.clone())))
                    .child(h_flex().justify_end().gap_2()
                        .child(Button::new("document-cancel").ghost().label(tr!("threads-cancel"))
                            .disabled(form.request.is_some())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.files.document = None;
                                window.close_dialog(cx);
                            })))
                        .child(Button::new("document-create").label(tr!("thread-document-create"))
                            .disabled(form.request.is_some())
                            .on_click(cx.listener(|this, _, _, cx| this.request_new_document(cx))))))
            }).ok().flatten();
            let view = view.clone();
            dialog.title(title).w(px(380.)).overlay_closable(false).close_button(false)
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, cx| {
                    view.update(cx, |this, _| {
                        if this.files.document.as_ref().is_some_and(|form| form.request.is_some()) {
                            return false;
                        }
                        this.files.document = None;
                        true
                    }).unwrap_or(true)
                })
                .children(body)
        });
        if let Some(form) = &self.files.document {
            form.input.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    fn request_new_document(&mut self, cx: &mut Context<Self>) {
        let request = self.files.request();
        let Some(form) = self.files.document.as_mut().filter(|form| form.request.is_none()) else { return };
        let value = form.input.read(cx).value().to_string();
        let message = match &form.target {
            CreationTarget::Material { .. } if value.trim().is_empty() => Err(tr!("thread-document-name-required")),
            CreationTarget::Material { .. } => Ok(ClientMsg::NewDocument { request, name: value.trim().to_owned() }),
            CreationTarget::Workspace { .. } if !fuzukue_proto::supports_create_file(self.protocol) => Err(tr!("file-create-update")),
            CreationTarget::Workspace { .. } if !fuzukue_proto::valid_file_name(&value) => Err(tr!("file-create-invalid")),
            CreationTarget::Workspace { dir } => Ok(ClientMsg::CreateFile { request, dir: dir.clone(), name: value }),
        };
        form.error = match message.and_then(|message| self.out.send(message).map_err(|_| tr!("file-browser-disconnected"))) {
            Ok(()) => {
                form.request = Some(request);
                None
            }
            Err(reason) => Some(reason.into()),
        };
        cx.notify();
    }

    pub(super) fn on_document_created(
        &mut self, request: u64, result: Result<String, String>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(form) = self.files.document.as_mut().filter(|form| form.request == Some(request)) else { return };
        match result {
            Ok(path) => {
                let CreationTarget::Material { session } = &form.target else { return };
                let session = session.clone();
                self.files.document = None;
                self.files.listings.remove("");
                window.close_dialog(cx);
                self.select_thread(session, cx);
                self.open_material_file(path, None, window, cx);
            }
            Err(error) => {
                form.request = None;
                form.error = Some(tr!("thread-document-create-error", detail = error));
            }
        }
        cx.notify();
    }


    pub(super) fn on_file_created(
        &mut self, request: u64, result: Result<String, fuzukue_proto::CreateFileError>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        use fuzukue_proto::CreateFileError;
        let Some(form) = self.files.document.as_mut().filter(|form| form.request == Some(request)) else { return };
        let CreationTarget::Workspace { dir } = &form.target else { return };
        match result {
            Ok(path) => {
                let dir = dir.clone();
                self.files.document = None;
                window.close_dialog(cx);
                self.files.listings.remove(&dir);
                self.files.pending.retain(|_, path| *path != dir);
                self.request_file_list(&dir, cx);
                self.open_created_source(path.clone(), window, cx);
                self.notice = Some(tr!("file-created", path = path).into());
            }
            Err(reason) => {
                form.request = None;
                form.error = Some(match reason {
                    CreateFileError::AlreadyExists => tr!("file-create-exists").to_owned(),
                    CreateFileError::InvalidName => tr!("file-create-invalid").to_owned(),
                    CreateFileError::Other(detail) => tr!("file-create-error", detail = detail),
                });
                form.input.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn reset_workspace_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.document.is_some() {
            window.close_dialog(cx);
        }
        self.files.reset();
    }

    pub(super) fn file_browser_disconnected(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.files.listings.clear();
        self.files.pending.clear();
        self.close_workspace_file_flyout(cx);
        self.files.sidebar_opening = None;
        self.files.clipboard_path = None;
        if let Some(form) = &mut self.files.document {
            form.request = None;
            form.error = Some(tr!("file-browser-disconnected").into());
        }
        if self.right == RightPane::WorkspaceFolder {
            self.close_file_browser(window, cx);
        }
    }

    fn file_root_name(&self) -> &str {
        self.workspaces
            .current()
            .and_then(|workspace| workspace.path.rsplit('/').find(|part| !part.is_empty()))
            .unwrap_or(tr!("file-browser-root"))
    }

    pub(super) fn render_file_header(
        &self,
        path: &str,
        id: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let label = self.file_header_name(path, id, name).flex_1().text_sm()
            .tooltip({
                let path = path.to_owned();
                move |window, cx| gpui_kit::component::tooltip::Tooltip::new(path.clone()).build(window, cx)
            });
        let relative = self.file_browser_supported()
            && !path.starts_with('/') && !path.split('/').any(|part| part == "..");
        h_flex().min_w_0().gap_1().child(label)
            .children(relative.then(|| {
                let dir = parent(path).to_owned();
                Button::new(format!("{id}-folder")).ghost().xsmall().icon(Symbol::Folder.icon())
                    .tooltip(tr!("file-browser-folder-contents"))
                    .accessibility_label(tr!("file-browser-folder-contents"))
                    .text_color(theme.muted_foreground)
                    .on_click(cx.listener(move |this, _, window, cx| this.open_file_browser_at(dir.clone(), window, cx)))
            }))
            .child(self.file_header_menu(path, cx))
            .into_any_element()
    }

    fn render_folder_controls(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let browser = self.files.browser.as_ref()?;
        let theme = cx.theme();
        Some(h_flex().min_w_0().gap_1()
            .child(div().id("file-name-input").w(px(155.)).child(Input::new(&browser.input).xsmall()))
            .child(Button::new("file-search-all").xsmall().ghost()
                .label(tr!("file-browser-find-all"))
                .when(browser.searching(), |button| button.bg(theme.secondary))
                .on_click(cx.listener(|this, _, window, cx| {
                    let Some(browser) = &mut this.files.browser else { return };
                    browser.search_on = !browser.searching();
                    let value = browser.filter.trim_start_matches('/').to_owned();
                    let input = browser.input.clone();
                    input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                    this.file_filter_changed(value, cx);
                    input.read(cx).focus_handle(cx).focus(window, cx);
                })))
            .child(Button::new("file-browser-hidden").xsmall().ghost()
                .label(if self.files.hidden { tr!("file-browser-hide-hidden") } else { tr!("file-browser-show-hidden") })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_hidden_files(cx)))))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, kind: FileKind) -> FileEntry {
        FileEntry {
            path: path.into(),
            name: path.rsplit('/').next().unwrap().into(),
            kind,
            size: 0,
            modified_ms: None,
            document: None,
        }
    }

    #[test]
    fn creation_roots_keep_registered_paths_and_only_one_workspace_root() {
        let folder = |path| entry(path, FileKind::Directory);
        let roots = workspace_tree::folder_roots(
            &[folder("a/notes"), folder("b/notes"), folder("a/notes"), folder("")], folder(""));
        assert_eq!(roots.iter().map(|item| item.path.as_str()).collect::<Vec<_>>(), ["a/notes", "b/notes", ""]);
        assert_eq!(workspace_tree::folder_roots(&[], folder(""))[0].path, "");
    }

    #[test]
    fn segments_breadcrumbs_and_targets() {
        assert_eq!(
            breadcrumbs("lab", "papers/levy"),
            [
                ("lab".into(), "".into()),
                ("papers".into(), "papers".into()),
                ("levy".into(), "papers/levy".into()),
            ]
        );
        assert_eq!(breadcrumbs("lab", "").len(), 1);
    }

    #[test]
    fn filters_names_and_resolves_typed_directory_paths() {
        let files = [
            entry("docs/z_readme", FileKind::File),
            entry("docs/README", FileKind::File),
            entry("docs/readme.md", FileKind::File),
        ];
        let names = filter_entries(&files, "ReadMe")
            .into_iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["README", "readme.md", "z_readme"]);
        assert_eq!(
            typed_location("docs", "nested/deeper/read"),
            ("docs/nested/deeper".into(), "read")
        );
        assert_eq!(
            typed_location("docs", "nested/"),
            ("docs/nested".into(), "")
        );
        assert_eq!(typed_location("docs", "read"), ("docs".into(), "read"));
        assert_eq!(
            typed_location("docs", "../read"),
            ("docs".into(), "../read")
        );
    }

    #[test]
    fn picker_keys_keep_selection_bounded_and_allow_text_editing() {
        assert_eq!(
            picker_key("down", 1, 2, true, false),
            Some(PickerKey::Select(1))
        );
        assert_eq!(
            picker_key("up", 1, 2, true, false),
            Some(PickerKey::Select(0))
        );
        assert_eq!(picker_key("up", 0, 0, true, false), None);
        assert_eq!(
            picker_key("enter", 0, 1, false, false),
            Some(PickerKey::Open)
        );
        assert_eq!(
            picker_key("right", 0, 1, false, true),
            Some(PickerKey::Open)
        );
        assert_eq!(picker_key("right", 0, 1, false, false), None);
        assert_eq!(picker_key("backspace", 0, 0, false, false), None);
        assert_eq!(
            picker_key("backspace", 0, 0, true, false),
            Some(PickerKey::Parent)
        );
        assert_eq!(
            picker_key("escape", 0, 0, false, false),
            Some(PickerKey::Close)
        );
    }
}
