mod location;
mod reader;
mod view;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use filer_core::{sort_entries, Column, ColumnPrefs, EntryKind, SortState};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{
    is_environment_path, DocumentLocator, DocumentRoot, MAX_DOCUMENT_VIEW_BYTES, MAX_FILE_BYTES,
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    AppContext as _, Context, Entity, EntityId, FocusHandle, RenderImage, ScrollHandle,
    ScrollStrategy, Task, UniformListScrollHandle, WeakEntity, Window,
};
use serde::{Deserialize, Serialize};

pub(super) use self::location::breadcrumbs;
use self::location::{Folder, History, Row};
use super::{
    document_browser::document_roots_with_legacy,
    document_content::{Content, DocumentFile, Media, ReadResponseError},
    fonts::FontChoice,
    preferences,
    reading::Study,
    Client, RightArea,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pane {
    Main,
    Right,
}

impl Pane {
    fn other(self) -> Self {
        match self {
            Self::Main => Self::Right,
            Self::Right => Self::Main,
        }
    }

    fn id(self, part: &str) -> String {
        let pane = match self {
            Self::Main => "main",
            Self::Right => "right",
        };
        format!("files-{pane}-{part}")
    }

    fn preferences_path(self, profile: &std::path::Path) -> PathBuf {
        profile.join(self.id("view.json"))
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
struct ViewPreferences {
    size_column: bool,
    modified_column: bool,
    size_width: u16,
    modified_width: u16,
    font: FontChoice,
}

impl Default for ViewPreferences {
    fn default() -> Self {
        Self {
            size_column: true,
            modified_column: true,
            size_width: 104,
            modified_width: 152,
            font: FontChoice::default(),
        }
    }
}

impl ViewPreferences {
    fn columns(&self) -> ColumnPrefs {
        ColumnPrefs {
            kind: false,
            size: self.size_column,
            modified: self.modified_column,
            size_width: self.size_width.clamp(64,400) as f32,
            modified_width: self.modified_width.clamp(64,400) as f32,
            ..ColumnPrefs::default()
        }
    }
}

#[derive(Default)]
pub(super) struct FilesPanes {
    pub(super) tabs: Vec<Entity<FilesTab>>,
    right: Option<Entity<FilesTab>>,
    pub(super) active: Option<EntityId>,
}

impl FilesPanes {
    pub(super) fn main(&self) -> Option<&Entity<FilesTab>> {
        let id = self.active?;
        self.tabs.iter().find(|tab| tab.entity_id() == id)
    }

    pub(super) fn right(&self) -> Option<&Entity<FilesTab>> {
        self.right.as_ref()
    }
}

impl Client {
    pub(super) fn preview_chat_file(
        &mut self,
        file: DocumentFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // PDF has its own viewer. The Files pane previews text and images in place.
        if matches!(file.media(), Media::Pdf) {
            self.open_document_id(file.id, window, cx);
            return;
        }
        if let Some(tab) = self.show_files(Pane::Right, None, window, cx) {
            let name = file
                .locator
                .relative_path
                .rsplit('/')
                .next()
                .unwrap_or_default();
            let preview = PreviewFile {
                name: format!("{name} · {}", file.locator.toryo_id),
                file: Some(file),
                size: None,
                study: None,
            };
            tab.update(cx, |tab, cx| tab.open_preview(preview, window, cx));
        }
    }

    pub(crate) fn open_desk_reader(&mut self, file: DocumentFile, study: Option<DocumentFile>, window: &mut Window, cx: &mut Context<Self>) {
        // Reuse a live reader, including any uncommitted annotation or slide.
        if let Some(tab) = self.files_panes.tabs.iter().find(|tab| {
            matches!(&tab.read(cx).preview, Some((f, Preview::Reader(_))) if f.file.as_ref() == Some(&file))
        }) {
            self.activate_files(tab.entity_id(), window, cx);
            return;
        }
        if let Some(tab) = self.show_files(Pane::Main, None, window, cx) {
            let name = file.locator.relative_path.rsplit('/').next().unwrap_or_default().to_owned();
            let preview = PreviewFile { name, file: Some(file), size: None, study };
            tab.update(cx, |tab, cx| tab.open_preview(preview, window, cx));
        }
    }

    // Switching from Saved folders reuses an open tab, including its preview
    // and scroll position. Explicit new-tab actions still always open a tab.
    pub(super) fn switch_folder(
        &mut self, root: DocumentRoot, path: String, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let existing = self.files_panes.main().into_iter().chain(&self.files_panes.tabs).find(|tab| {
            tab.read(cx).history.current.as_ref().is_some_and(|folder|
                folder.root.toryo_id == root.toryo_id && folder.root.root_id == root.root_id
                    && folder.path == path)
        });
        if let Some(tab) = existing {
            self.activate_files(tab.entity_id(), window, cx);
        } else {
            self.open_folder_overview(root, path, window, cx);
        }
    }

    pub(super) fn open_folder_overview(
        &mut self,
        root: DocumentRoot,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_files(Pane::Main, Some(Folder { root, path }), window, cx);
    }

    pub(super) fn refresh_file_listings(&self, cx: &mut Context<Self>) {
        for tab in self.files_panes.tabs.iter().chain(self.files_panes.right()) {
            tab.update(cx, |tab, cx| tab.load_listing(cx));
        }
    }

    pub(super) fn open_files(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        self.show_files(pane, None, window, cx);
    }

    fn show_files(
        &mut self,
        pane: Pane,
        folder: Option<Folder>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<FilesTab>> {
        if self.close_request.is_some() {
            return None;
        }
        let client = cx.weak_entity();
        let (address, locale) = (self.address, self.locale);
        let new_tab = |cx: &mut Context<Self>, window: &mut Window| {
            cx.new(|cx| FilesTab::new(client, pane, address, locale, folder, window, cx))
        };
        let tab = match pane {
            Pane::Main => {
                let tab = new_tab(cx, window);
                cx.observe(&tab, |_, _, cx| cx.notify()).detach();
                self.files_panes.tabs.push(tab.clone());
                self.activate_files(tab.entity_id(), window, cx);
                tab
            }
            Pane::Right => {
                let tab = self
                    .files_panes
                    .right
                    .get_or_insert_with(|| new_tab(cx, window))
                    .clone();
                self.select_right_area(Some(RightArea::Files), cx);
                tab.read(cx).focus.clone().focus(window, cx);
                cx.notify();
                tab
            }
        };
        Some(tab)
    }

    pub(super) fn activate_files(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_request.is_some() {
            return;
        }
        let Some(tab) = self
            .files_panes
            .tabs
            .iter()
            .find(|tab| tab.entity_id() == id)
        else {
            return;
        };
        let focus = tab.read(cx).focus.clone();
        self.flush_desk_position(cx);
        self.activating = None;
        self.sidebar.dismiss_overlay(window);
        self.leave_research(window, cx);
        self.book_active = false;
        self.files_panes.active = Some(id);
        self.work_history.visit(crate::navigation::Place::Files(id));
        self.local_selection_version += 1;
        self.sidebar_search.visible = false;
        self.clear_conversation();
        if self.right_area == Some(RightArea::History) {
            self.select_right_area(None, cx);
        }
        focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_files(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_request.is_some() {
            return;
        }
        if self
            .files_panes
            .right()
            .is_some_and(|tab| tab.entity_id() == id)
        {
            self.files_panes.right = None;
            self.select_right_area(None, cx);
            let focus = self
                .files_panes
                .main()
                .map(|tab| tab.read(cx).focus.clone())
                .unwrap_or_else(|| self.tab_focus.clone());
            focus.focus(window, cx);
        } else if let Some(index) = self
            .files_panes
            .tabs
            .iter()
            .position(|tab| tab.entity_id() == id)
        {
            self.files_panes.tabs.remove(index);
            self.work_history.forget(&crate::navigation::Place::Files(id));
            if self.files_panes.active == Some(id) {
                self.files_panes.active = None;
                let tabs = &self.files_panes.tabs;
                if let Some(next) = tabs.get(index).or_else(|| tabs.last()) {
                    self.activate_files(next.entity_id(), window, cx);
                } else if let Some(index) = self
                    .active_tab
                    .or_else(|| (!self.tabs.is_empty()).then_some(0))
                {
                    self.focus_tab(index, window, cx);
                } else {
                    self.tab_focus.focus(window, cx);
                }
            }
        }
        cx.notify();
    }
}

enum Listing {
    Loading,
    Roots(Vec<DocumentRoot>),
    Rows(Vec<Row>),
    Unavailable,
}

#[derive(Clone)]
struct PreviewFile {
    name: String,
    file: Option<DocumentFile>,
    size: Option<u64>,
    study: Option<DocumentFile>,
}

enum Loaded {
    Standard(Preview),
    Reading(reader::Input),
}

enum Preview {
    Loading,
    Text(gpui_kit::SharedString),
    Reader(Entity<reader::Reader>),
    Image(Arc<RenderImage>),
    Unsupported,
    TooLarge,
    Unavailable,
}

pub(super) struct FilesTab {
    client: WeakEntity<Client>,
    pane: Pane,
    address: SocketAddr,
    locale: Locale,
    history: History,
    listing: Listing,
    selected: Option<String>,
    preview: Option<(PreviewFile, Preview)>,
    // Dropping a GPUI task cancels it, so a superseded read cannot apply its result.
    listing_task: Option<Task<()>>,
    preview_task: Option<Task<()>>,
    sort: SortState,
    view: ViewPreferences,
    width: f32,
    focus: FocusHandle,
    path_input: Entity<InputState>,
    invalid_path: bool,
    root_scroll: ScrollHandle,
    crumb_scroll: ScrollHandle,
    row_scroll: UniformListScrollHandle,
    preview_scroll: ScrollHandle,
}

pub(super) struct TabLabel {
    pub title: String,
    pub detail: String,
    pub tooltip: String,
}

impl FilesPanes {
    pub(super) fn labels(&self, cx: &Context<Client>) -> Vec<TabLabel> {
        let tabs: Vec<_> = self.tabs.iter().map(|tab| tab.read(cx)).collect();
        let folders: Vec<_> = tabs
            .iter()
            .map(|tab| tab.history.current.as_ref())
            .collect();
        let hints = location::folder_hints(&folders);
        tabs.into_iter()
            .zip(hints)
            .map(|(tab, hint)| {
                let title = tab.sidebar_title();
                let mut tooltip = tab
                    .history
                    .current
                    .as_ref()
                    .map_or_else(|| title.clone(), Folder::display_path);
                let preview = tab.preview.as_ref().map(|(file, _)| file.name.clone());
                if let Some(name) = &preview {
                    tooltip.push_str(&format!(" · {name}"));
                }
                if let Some(number) = hint.as_ref().filter(|hint| hint.starts_with('#')) {
                    tooltip.push_str(&format!(" · {number}"));
                }
                TabLabel {
                    title,
                    detail: hint.or(preview).unwrap_or_default(),
                    tooltip,
                }
            })
            .collect()
    }
}

impl FilesTab {
    pub(super) fn folder_location(&self) -> Option<(&DocumentRoot, &str)> {
        self.history.current.as_ref().map(|f| (&f.root, f.path.as_str()))
    }

    pub(super) fn sidebar_title(&self) -> String {
        self.history.current.as_ref().map_or_else(
            || self.locale.text("fuzukue-client-files").to_owned(),
            Folder::name,
        )
    }

    fn new(
        client: WeakEntity<Client>,
        pane: Pane,
        address: SocketAddr,
        locale: Locale,
        folder: Option<Folder>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(locale.text("fuzukue-client-absolute-path"))
        });
        cx.subscribe_in(&path_input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && !super::composing(&input, window, cx)
            {
                this.open_path(window, cx);
            }
        })
        .detach();
        if let Some(folder) = &folder {
            path_input.update(cx, |input, cx| input.set_value(&folder.path, window, cx));
        }
        let mut tab = Self {
            client,
            pane,
            address,
            locale,
            path_input,
            history: History::new(folder),
            listing: Listing::Loading,
            selected: None,
            preview: None,
            listing_task: None,
            preview_task: None,
            sort: SortState::None,
            view: preferences::load(&pane.preferences_path(&super::client_state_dir()))
                .unwrap_or_default(),
            width: 0.,
            focus: cx.focus_handle(),
            invalid_path: false,
            root_scroll: ScrollHandle::new(),
            crumb_scroll: ScrollHandle::new(),
            row_scroll: UniformListScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
        };
        tab.load_listing(cx);
        tab
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn shot_state(&self) -> (SortState, Option<String>, gpui_kit::Pixels) {
        (
            self.sort,
            self.selected.clone(),
            self.row_scroll.0.borrow().base_handle.offset().y,
        )
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn shot_reading_position(&self, cx: &gpui_kit::App) -> Option<gpui_pdf::ReadingPosition> {
        let (_, Preview::Reader(reader)) = self.preview.as_ref()? else { return None };
        let crate::research::recent::Spot::Reader { anchor, .. } = reader.read(cx).desk_place(cx)?.spot else { return None };
        Some(anchor?.position())
    }

    pub(super) fn font(&self) -> &FontChoice {
        &self.view.font
    }

    pub(super) fn set_font(&mut self, font: FontChoice, cx: &mut Context<Self>) {
        self.view.font = font;
        self.save_view(cx);
        cx.refresh_windows();
    }

    fn save_view(&self, cx: &mut Context<Self>) {
        if let Err(error) = preferences::save(
            &self.pane.preferences_path(&super::client_state_dir()),
            &self.view,
        ) {
            eprintln!("Could not save Files view preferences: {error:#}");
        }
        cx.notify();
    }

    fn navigate(&mut self, folder: Option<Folder>, window: &mut Window, cx: &mut Context<Self>) {
        self.history.visit(folder);
        self.location_changed(window, cx);
    }

    fn travel(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.travel(forward) {
            self.location_changed(window, cx);
        }
    }

    fn location_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self
            .history
            .current
            .as_ref()
            .map_or("", |folder| folder.path.as_str());
        self.path_input
            .update(cx, |input, cx| input.set_value(path, window, cx));
        self.selected = None;
        self.preview = None;
        self.preview_task = None;
        self.invalid_path = false;
        self.crumb_scroll = ScrollHandle::new();
        self.row_scroll = UniformListScrollHandle::new();
        self.focus.focus(window, cx);
        self.load_listing(cx);
    }

    fn open_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = &self.history.current else {
            return;
        };
        let path = self.path_input.read(cx).value().to_string();
        if path.is_empty() || is_environment_path(&path) {
            self.navigate(Some(folder.at(path)), window, cx);
        } else {
            self.invalid_path = true;
            cx.notify();
        }
    }

    fn load_listing(&mut self, cx: &mut Context<Self>) {
        self.listing = Listing::Loading;
        let folder = self.history.current.clone();
        let address = self.address;
        self.listing_task = Some(cx.spawn(async move |view, cx| {
            let result = if let Some(folder) = folder {
                folder.entries(address).await.map(Listing::Rows)
            } else {
                document_roots_with_legacy(address)
                    .await
                    .map(Listing::Roots)
            };
            let _ = view.update(cx, |this, cx| {
                this.listing = result.unwrap_or(Listing::Unavailable);
                this.sort_rows();
                if let Listing::Rows(rows) = &this.listing {
                    if this
                        .selected
                        .as_ref()
                        .is_some_and(|path| !rows.iter().any(|row| &row.key.path == path))
                    {
                        this.selected = None;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn sort_rows(&mut self) {
        if let Listing::Rows(rows) = &mut self.listing {
            sort_entries(rows, self.sort);
        }
    }

    fn selected_index(&self, rows: &[Row]) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        rows.iter().position(|row| &row.key.path == selected)
    }

    fn select_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let Listing::Rows(rows) = &self.listing else {
            return;
        };
        let Some(row) = rows.get(index) else { return };
        if self.selected.as_deref() != Some(&row.key.path) {
            self.selected = Some(row.key.path.clone());
            self.preview = None;
            self.preview_task = None;
        }
        self.row_scroll
            .scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn row_is_folder(&self, index: usize) -> bool {
        matches!(&self.listing, Listing::Rows(rows) if rows.get(index).is_some_and(|row| row.kind == EntryKind::Folder))
    }

    fn row_file(folder: &Folder, row: &Row) -> Option<DocumentFile> {
        Some(DocumentFile {
            id: row.key.document_id.clone()?,
            locator: DocumentLocator {
                toryo_id: folder.root.toryo_id.clone(),
                root_id: folder.root.root_id.clone(),
                relative_path: row.key.path.clone(),
            },
        })
    }

    fn activate_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Listing::Rows(rows) = &self.listing else {
            return;
        };
        let (Some(row), Some(folder)) = (rows.get(index), &self.history.current) else {
            return;
        };
        if row.kind == EntryKind::Folder {
            self.navigate(Some(folder.at(row.key.path.clone())), window, cx);
            return;
        }
        let file = Self::row_file(folder, row);
        // Opening the preview reduces the height of the list. Reveal the
        // selected row in the next layout, including keyboard activation.
        self.row_scroll
            .scroll_to_item(index, ScrollStrategy::Nearest);
        self.open_preview(
            PreviewFile {
                name: row.name.clone(),
                study: file.as_ref().and_then(|file| study_sibling(rows, file)),
                file,
                size: row.size,
            },
            window,
            cx,
        );
    }

    fn open_preview(&mut self, preview: PreviewFile, window: &Window, cx: &mut Context<Self>) {
        self.load_preview(preview, true, window, cx);
    }

    fn load_preview(
        &mut self,
        preview: PreviewFile,
        remember: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_task = None;
        self.preview_scroll = ScrollHandle::new();
        self.preview = Some((preview.clone(), Preview::Loading));
        let address = self.address;
        let locale = self.locale;
        let renderer = cx.svg_renderer();
        let recent = preview
            .file
            .as_ref()
            .filter(|_| remember)
            .map(|file| file.id.clone());
        self.preview_task = Some(cx.spawn_in(window, async move |view, cx| {
            let state = preview.read(address, locale, renderer).await;
            let _ = view.update_in(cx, |this, window, cx| {
                let pane = this.pane;
                let id = cx.entity_id();
                if let Some((request, preview)) = &mut this.preview {
                    // A refresh or superseded/background preview is not a visit.
                    let item = request.file.clone().map(|file| crate::research::Resource::File { file });
                    let mut activity = crate::research::recent::Activity::default();
                    let tracked = item.as_ref().filter(|item| remember && state.is_ok() && this.client.update(cx, |client, _| {
                        let visible = match pane {
                            Pane::Main => client.files_panes.active == Some(id),
                            Pane::Right => client.right_area == Some(RightArea::Files),
                        };
                        if visible { client.desk_reader_visit(&mut activity, item, false); }
                        visible
                    }).unwrap_or(false));
                    if let Some(document_id) = recent.filter(|_| state.is_ok()) {
                        cx.spawn(async move |_, _| {
                            let request = fuzukue_server_protocol::Request::RecordDocumentPreview {
                                document_id,
                            };
                            let _ = crate::wire::command(address, &request).await;
                        })
                        .detach();
                    }
                    *preview = match state {
                        Ok(Loaded::Reading(input)) => {
                            let position = tracked.and_then(|item| {
                                crate::research::recent::lookup_position(address, item, &input.source.sha256)
                            });
                            let reader = cx.new(|cx| reader::Reader::new(input, locale, position, window, cx));
                            if let Some(item) = item {
                                cx.subscribe(&reader, move |this, reader, event: &reader::Moved, cx| {
                                    if !matches!(&this.preview, Some((_, Preview::Reader(current))) if current == &reader) {
                                        return;
                                    }
                                    let place = reader.read(cx).desk_place(cx);
                                    let _ = this.client.update(cx, |client, _| {
                                        if event.edited {
                                            client.desk_reader_visit(&mut activity, &item, true);
                                        }
                                        if let Some(place) = place {
                                            client.desk_reader_position(&mut activity, &item, place);
                                        }
                                    });
                                }).detach();
                            }
                            Preview::Reader(reader)
                        }
                        Ok(Loaded::Standard(preview)) => preview,
                        Err(preview) => preview,
                    };
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn refresh(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.invalid_path = false;
        self.load_listing(cx);
        if let Some((file, _)) = &self.preview {
            let file = file.clone();
            self.load_preview(file, false, window, cx);
        }
    }

    fn toggle_sort(&mut self, column: Column, cx: &mut Context<Self>) {
        self.sort = self.sort.toggled(column);
        self.sort_rows();
        cx.notify();
    }

    fn open_folder_tab(&self, folder: Folder, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.client.update(cx, |client, cx| {
            client.open_folder_overview(folder.root, folder.path, window, cx);
        });
    }

    fn open_in_other_pane(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((file, _)) = &self.preview else {
            return;
        };
        let other = self.pane.other();
        let _ = self.client.update(cx, |client, cx| {
            let folder = if other == Pane::Main {
                self.history.current.clone()
            } else {
                None
            };
            if let Some(tab) = client.show_files(other, folder, window, cx) {
                tab.update(cx, |tab, cx| tab.open_preview(file.clone(), window, cx));
            }
        });
    }
}

// Pair only known siblings from the same listing. File contents cannot
// request another path or introduce a network location.
fn study_paths(file: &DocumentFile) -> [String; 2] {
    let path = &file.locator.relative_path;
    let stem = path
        .rsplit_once('.')
        .filter(|(_, ext)| !ext.contains('/'))
        .map_or(path.as_str(), |(stem, _)| stem);
    [format!("{path}.study.json"), format!("{stem}.study.json")]
}

pub(crate) fn is_study_sibling(file: &DocumentFile, study: &DocumentFile) -> bool {
    file.locator.toryo_id == study.locator.toryo_id && file.locator.root_id == study.locator.root_id
        && file.id != study.id && file.locator.relative_path != study.locator.relative_path
        && study_paths(file).contains(&study.locator.relative_path)
}

fn study_sibling(rows: &[Row], file: &DocumentFile) -> Option<DocumentFile> {
    if matches!(file.media(), Media::Image(_)) {
        return None;
    }
    let path = &file.locator.relative_path;
    study_paths(file).iter()
        .find_map(|candidate| {
            let row = rows.iter().find(|row| {
                &row.key.path == candidate && candidate != path && row.kind != EntryKind::Folder
            })?;
            Some(DocumentFile {
                id: row.key.document_id.clone()?,
                locator: DocumentLocator {
                    relative_path: candidate.clone(),
                    ..file.locator.clone()
                },
            })
        })
}

impl PreviewFile {
    async fn read(
        self,
        address: SocketAddr,
        locale: Locale,
        renderer: gpui_kit::SvgRenderer,
    ) -> Result<Loaded, Preview> {
        let file = self.file.ok_or(Preview::Unavailable)?;
        let limit = match file.media() {
            Media::Pdf => MAX_FILE_BYTES,
            Media::Text => MAX_DOCUMENT_VIEW_BYTES as u64,
            Media::Image(_) => MAX_FILE_BYTES,
        };
        let content = file
            .read(address, locale, renderer.clone())
            .await
            .map_err(|error| {
                match error
                    .downcast_ref::<ReadResponseError>()
                    .map(|error| error.code.as_str())
                {
                    Some("file_too_large") => Preview::TooLarge,
                    // Older hosts collapse limit errors into these responses.
                    Some("document_unavailable" | "toryo_unavailable")
                        if self.size.is_some_and(|size| size > limit) =>
                    {
                        Preview::TooLarge
                    }
                    Some("document_unavailable") => Preview::Unsupported,
                    _ => Preview::Unavailable,
                }
            })?;
        let (revision, original) = match content {
            Content::Image { data, .. } => return Ok(Loaded::Standard(Preview::Image(data))),
            Content::Text(snapshot, _)
                if self.study.is_none() && !crate::reading::slides::is_beamer(&snapshot.text) =>
            {
                return Ok(Loaded::Standard(Preview::Text(snapshot.text.into())))
            }
            Content::Text(snapshot, _) => {
                (snapshot.revision, reader::Original::Text(snapshot.text))
            }
            Content::Pdf {
                revision, bytes, ..
            } => (revision, reader::Original::Pdf(bytes)),
        };
        let study = if let Some(study) = &self.study {
            Some(match study.read(address, locale, renderer).await {
                Ok(Content::Text(snapshot, _)) => {
                    let revision = revision.clone();
                    smol::unblock(move || Study::parse(&snapshot.text, &revision)).await
                }
                Ok(_) => Err(anyhow::anyhow!("expected a text study file")),
                Err(error) => Err(error),
            })
        } else {
            None
        };
        Ok(Loaded::Reading(reader::Input {
            companion: self.study,
            source: crate::reading::Source {
                locator: file.locator,
                sha256: revision,
            },
            original,
            study,
        }))
    }
}

#[cfg(test)]
#[test]
fn files_view_preferences_are_saved_per_pane() -> anyhow::Result<()> {
    let profile = tempfile::tempdir()?;
    let main = Pane::Main.preferences_path(profile.path());
    let right = Pane::Right.preferences_path(profile.path());
    preferences::save(&main, &serde_json::json!({"size_column":false}))?;
    let mut view: ViewPreferences = preferences::load(&main).unwrap();
    assert!(!view.columns().size);
    assert!(view.columns().modified);
    assert_eq!(view.font, FontChoice::default());

    view.font = serde_json::from_value(serde_json::json!({
        "family": "DejaVu Serif",
        "size": 20
    }))?;
    preferences::save(&main, &view)?;
    assert_eq!(preferences::load::<ViewPreferences>(&main), Some(view));
    assert_eq!(
        preferences::load::<ViewPreferences>(&right).unwrap_or_default(),
        ViewPreferences::default(),
    );
    Ok(())
}

#[cfg(test)]
#[test]
fn reading_uses_only_the_matching_listed_sibling() {
    let source = DocumentFile {
        id: "original".into(),
        locator: DocumentLocator {
            toryo_id: "desk".into(),
            root_id: "documents".into(),
            relative_path: "a.b/notes.pdf".into(),
        },
    };
    let sibling = |path: &str, id: &str| {
        location::row(fuzukue_server_protocol::FileEntry {
            name: path.rsplit('/').next().unwrap().into(),
            relative_path: path.into(),
            is_directory: false,
            document_id: Some(id.into()),
            size: None,
            modified: None,
        })
    };
    let mut rows = vec![sibling("elsewhere/notes.study.json", "other")];
    assert!(study_sibling(&rows, &source).is_none());
    rows.push(sibling("a.b/notes.study.json", "stem"));
    assert_eq!(study_sibling(&rows, &source).unwrap().id, "stem");
    rows.push(sibling("a.b/notes.pdf.study.json", "exact"));
    let chosen = study_sibling(&rows, &source).unwrap();
    assert_eq!(chosen.id, "exact");
    assert_eq!(chosen.locator.root_id, source.locator.root_id);
    assert_eq!(chosen.locator.toryo_id, source.locator.toryo_id);
    assert!(is_study_sibling(&source, &chosen));
    for field in ["toryo", "root", "path", "id"] {
        let mut changed = chosen.clone();
        match field {
            "toryo" => changed.locator.toryo_id = "other".into(),
            "root" => changed.locator.root_id = "other".into(),
            "path" => changed.locator.relative_path = "elsewhere/notes.study.json".into(),
            _ => changed.id = source.id.clone(),
        }
        assert!(!is_study_sibling(&source, &changed));
    }
}

impl FilesTab {
    pub(crate) fn source_candidate(&self, cx: &gpui_kit::App) -> Option<crate::research::sources::Candidate> {
        let (preview, content) = self.preview.as_ref()?;
        let mut candidate = crate::research::sources::Candidate::new(preview.file.clone()?);
        match content {
            Preview::Reader(reader) => candidate.selection = reader.read(cx).source_selection(cx),
            Preview::Text(_) => {}
            _ => return None,
        }
        Some(candidate)
    }
}

impl FilesTab {
    pub(super) fn desk_reader_busy(&self, cx: &gpui_kit::App) -> bool {
        matches!(&self.preview,Some((_,Preview::Reader(reader))) if reader.read(cx).desk_busy(cx))
    }

    pub(super) fn preview_id(&self) -> Option<String> {
        self.preview
            .as_ref()?
            .0
            .file
            .as_ref()
            .map(|file| file.id.clone())
    }

    pub(super) fn preview_manuscript(&self) -> Option<String> {
        let file = self.preview.as_ref()?.0.file.as_ref()?;
        file.locator
            .relative_path
            .to_ascii_lowercase()
            .ends_with(".tex")
            .then(|| file.id.clone())
    }

    pub(super) fn has_reader(&self) -> bool {
        matches!(self.preview, Some((_, Preview::Reader(_))))
    }

    pub(super) fn desk_action(
        &mut self,
        action: fuzukue_server_protocol::ui::Action,
        args: &fuzukue_server_protocol::ui::Args,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::{Action::*, Status};
        // Navigating away would drop the live annotation/slide editor.
        let reading = self.has_reader();
        match action {
            FolderPath | Breadcrumb if !reading => {
                let Some(folder) = &self.history.current else {
                    return Status::Unavailable;
                };
                let path = if action == FolderPath {
                    let Some(path) = args
                        .query
                        .clone()
                        .filter(|p| folder.is_environment() && is_environment_path(p))
                    else {
                        return Status::Unavailable;
                    };
                    path
                } else {
                    match args.line.unwrap_or(0) {
                        1 => String::new(),
                        n if n >= 2 => {
                            match breadcrumbs(&folder.path).into_iter().nth((n - 2) as usize) {
                                Some((_, path)) => path,
                                None => return Status::OutOfRange,
                            }
                        }
                        _ => return Status::OutOfRange,
                    }
                };
                self.navigate(Some(folder.at(path)), window, cx);
            }
            RootSelect if !reading => {
                let Listing::Roots(roots) = &self.listing else {
                    return Status::Unavailable;
                };
                let mut hits = roots
                    .iter()
                    .filter(|root| root.root_id == fuzukue_server_protocol::ENVIRONMENT_DOCUMENT_ROOT && args.query.as_ref() == Some(&root.name));
                let Some(root) = hits.next().cloned() else {
                    return Status::Stale;
                };
                if hits.next().is_some() {
                    return Status::Unavailable;
                }
                self.navigate(
                    Some(Folder {
                        root,
                        path: String::new(),
                    }),
                    window,
                    cx,
                );
            }
            ColumnToggle | ColumnWidth => {
                let (enabled, width) = match args.query.as_deref() {
                    Some("size") => (&mut self.view.size_column, &mut self.view.size_width),
                    Some("modified") => (
                        &mut self.view.modified_column,
                        &mut self.view.modified_width,
                    ),
                    _ => return Status::Unavailable,
                };
                if action == ColumnToggle {
                    *enabled = !*enabled
                } else {
                    let Some(n @ 64..=400) = args.column else {
                        return Status::OutOfRange;
                    };
                    *width = n as u16;
                }
                cx.notify();
                return if preferences::save(
                    &self.pane.preferences_path(&super::client_state_dir()),
                    &self.view,
                )
                .is_ok()
                {
                    Status::Applied
                } else {
                    Status::Failed
                };
            }
            RowFirst | RowLast | RowNext | RowPrevious if !reading => {
                let direction = match action {
                    RowFirst => "home",
                    RowLast => "end",
                    RowNext => "down",
                    _ => "up",
                };
                return if self.move_selection(direction, cx) {
                    Status::Applied
                } else {
                    Status::Unavailable
                };
            }
            FilesHide if self.preview.is_some() && !self.desk_reader_busy(cx) => {
                self.preview = None;
                self.preview_task = None;
                self.focus.focus(window, cx);
                cx.notify();
                return Status::Applied;
            }
            RowSelect | RowFolder | FilesPreview if !reading => {
                let Some(path) = args.query.as_deref() else {
                    return Status::Unavailable;
                };
                let Listing::Rows(rows) = &self.listing else {
                    return Status::Unavailable;
                };
                let Some(i) = rows.iter().position(|r| r.key.path == path) else {
                    return Status::Stale;
                };
                if matches!(action, RowFolder | FilesPreview) {
                    if self.row_is_folder(i) != (action == RowFolder)
                        || action == FilesPreview && rows[i].key.document_id.is_none()
                    {
                        return Status::Unavailable;
                    }
                    self.activate_row(i, window, cx);
                } else {
                    self.select_row(i, cx);
                    return Status::Applied;
                }
            }
            ReaderText | ReaderRect | StudySelect | MarkNew | MarkColor | PaperScan
            | PaperAbsent | PaperOpen | PaperReturn | PaperLink | PaperToggle | PaperImport
            | SlideQuote | SlideBlank | SlidePage | SlideFrames | SlideUndo | SlideText
            | SlideChange | SlideBox | SlideAdjust | ReaderTerm | ReaderPage | PaperList
            | PaperAdd | PaperHistory | PaperLinks | PaperFigure | PaperDetail | PaperReview
            | SlideImport | SlideEdit | SlideReview | SlideGo | SlideSelect | ReaderPanel
            | ReaderPapers | ReaderSlides | ReaderJump | ReaderNote | NoteDraft | ReaderMark => {
                let Some((_, self::Preview::Reader(reader))) = &self.preview else {
                    return Status::Unavailable;
                };
                return reader.update(cx, |reader, cx| {
                    reader.desk_action(action, args, window, cx)
                });
            }
            FilesRefresh => self.load_listing(cx),
            FilesBack if !reading && !self.history.back.is_empty() => {
                self.travel(false, window, cx)
            }
            FilesForward if !reading && !self.history.forward.is_empty() => {
                self.travel(true, window, cx)
            }
            FilesRoots if !reading => self.navigate(None, window, cx),
            SortName | SortKind | SortSize | SortModified => {
                self.toggle_sort(
                    match action {
                        SortName => Column::Name,
                        SortKind => Column::Kind,
                        SortSize => Column::Size,
                        _ => Column::Modified,
                    },
                    cx,
                );
                return Status::Applied;
            }
            _ => return Status::Unavailable,
        }
        Status::Queued
    }
}

impl Client {
    pub(super) fn desk_other_pane(
        &mut self,
        tab: &Entity<FilesTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::Status::*;
        let source = tab.read(cx);
        let Some((file, preview)) = &source.preview else {
            return Unavailable;
        };
        let other = source.pane.other();
        if other == Pane::Right
            && self
                .files_panes
                .right()
                .is_some_and(|t| t.read(cx).has_reader())
        {
            return Busy;
        }
        if source.desk_reader_busy(cx) {
            return Busy;
        }
        let reader = match preview {
            Preview::Reader(r) => Some(r.clone()),
            Preview::Image(_) | Preview::Text(_) => None,
            _ => return Unavailable,
        };
        let file = file.clone();
        let folder = source
            .history
            .current
            .clone()
            .filter(|_| other == Pane::Main);
        let Some(target) = self.show_files(other, folder, window, cx) else {
            return Busy;
        };
        if reader.is_some() {
            // Keep a single live editor and its reading position.
            tab.update(cx, |source, cx| {
                source.preview = None;
                source.preview_task = None;
                cx.notify()
            });
        }
        target.update(cx, |target, cx| {
            if let Some(reader) = reader {
                target.preview_task = None;
                target.preview = Some((file, Preview::Reader(reader)));
                cx.notify();
                Applied
            } else {
                target.open_preview(file, window, cx);
                Queued
            }
        })
    }
}
