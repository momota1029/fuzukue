mod location;
pub(crate) mod slide_editor;
mod view;

use std::{net::SocketAddr, path::PathBuf, sync::Arc};

use filer_core::{sort_entries, Column, ColumnPrefs, EntryKind, SortState};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{
    is_environment_path, DocumentLocator, DocumentRoot, MAX_DOCUMENT_VIEW_BYTES, MAX_FILE_BYTES,
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    AppContext as _, Context, Entity, FocusHandle, RenderImage, ScrollHandle, ScrollStrategy, Task,
    UniformListScrollHandle, WeakEntity, Window,
};
use serde::{Deserialize, Serialize};

use self::location::{Folder, Row};
use super::{
    document_browser::document_roots_with_legacy,
    document_content::{Content, DocumentFile, Media, ReadResponseError},
    fonts::FontChoice,
    preferences, Client, RightArea,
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
    font: FontChoice,
}

impl Default for ViewPreferences {
    fn default() -> Self {
        Self {
            size_column: true,
            modified_column: true,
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
            ..ColumnPrefs::default()
        }
    }
}

#[derive(Default)]
pub(super) struct FilesPanes {
    main: Option<Entity<FilesTab>>,
    right: Option<Entity<FilesTab>>,
    pub main_active: bool,
}

impl FilesPanes {
    pub(super) fn slide_draft(&self, cx: &gpui_kit::App) -> bool {
        [self.main(), self.right()].into_iter().flatten().any(|tab| tab.read(cx).protect_slides(cx))
    }

    pub(super) fn slide_busy(&self, cx: &gpui_kit::App) -> bool {
        [self.main(), self.right()].into_iter().flatten().any(|tab| {
            tab.read(cx).slides.as_ref().is_some_and(|s| s.read(cx).busy)
        })
    }

    pub(super) fn slide_focused(&self, window: &Window, cx: &gpui_kit::App) -> bool {
        [self.main(), self.right()].into_iter().flatten().any(|tab| {
            tab.read(cx).slides.as_ref().is_some_and(|s| s.read(cx).focus.contains_focused(window, cx))
        })
    }

    pub(super) fn main(&self) -> Option<&Entity<FilesTab>> {
        self.main.as_ref()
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
        self.open_files(Pane::Right, window, cx);
        if let Some(tab) = self.files_panes.right() {
            let name = file.locator.relative_path.rsplit('/').next().unwrap_or_default();
            let preview = PreviewFile {
                name: format!("{name} · {}", file.locator.toryo_id),
                file: Some(file),
                size: None,
            };
            tab.update(cx, |tab, cx| tab.open_preview(preview, cx));
        }
    }

    pub(super) fn open_folder_overview(&mut self, root: DocumentRoot, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_files(Pane::Main, window, cx);
        if let Some(tab) = self.files_panes.main() {
            tab.update(cx, |tab, cx| tab.navigate(Some(Folder { root, path }), window, cx));
        }
    }

    pub(super) fn refresh_file_listings(&self, cx: &mut Context<Self>) {
        for tab in [self.files_panes.main(), self.files_panes.right()].into_iter().flatten() {
            tab.update(cx, |tab, cx| tab.load_listing(cx));
        }
    }

    pub(super) fn open_files(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_request.is_some() {
            return;
        }
        let entity = match pane {
            Pane::Main => &mut self.files_panes.main,
            Pane::Right => &mut self.files_panes.right,
        };
        let tab = entity
            .get_or_insert_with(|| {
                let client = cx.weak_entity();
                cx.new(|cx| FilesTab::new(client, pane, self.address, self.locale, window, cx))
            })
            .clone();
        match pane {
            Pane::Main => {
                self.activating = None;
                self.files_panes.main_active = true;
                self.sidebar_search.visible = false;
                self.clear_conversation();
                if self.right_area == Some(RightArea::History) {
                    self.select_right_area(None, cx);
                }
            }
            Pane::Right => self.select_right_area(Some(RightArea::Files), cx),
        }
        tab.read(cx).focus.clone().focus(window, cx);
        cx.notify();
    }

    pub(super) fn close_files(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        let tab = match pane {
            Pane::Main => self.files_panes.main(),
            Pane::Right => self.files_panes.right(),
        };
        if let Some(workspace) = tab.and_then(|tab| tab.read(cx).slides.clone()) {
            if workspace.read(cx).protected() {
                workspace.update(cx, |editor, cx| editor.exit(window, cx));
                return;
            }
        }
        match pane {
            Pane::Main => {
                self.files_panes.main = None;
                if std::mem::take(&mut self.files_panes.main_active) {
                    if let Some(index) = self.active_tab {
                        self.focus_tab(index, window, cx);
                    } else {
                        self.tab_focus.focus(window, cx);
                    }
                }
            }
            Pane::Right => {
                self.files_panes.right = None;
                self.select_right_area(None, cx);
                self.tab_focus.focus(window, cx);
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
}

enum Preview {
    Loading,
    Text(gpui_kit::SharedString),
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
    folder: Option<Folder>,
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
    row_scroll: UniformListScrollHandle,
    preview_scroll: ScrollHandle,
    slides: Option<Entity<slide_editor::Workspace>>,
    slide_task: Option<Task<()>>,
    slide_error: Option<String>,
}

impl FilesTab {
    fn new(
        client: WeakEntity<Client>,
        pane: Pane,
        address: SocketAddr,
        locale: Locale,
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
        let mut tab = Self {
            client,
            pane,
            address,
            locale,
            path_input,
            folder: None,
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
            row_scroll: UniformListScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            slides: None,
            slide_task: None,
            slide_error: None,
        };
        tab.load_listing(cx);
        tab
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
        let path = folder.as_ref().map_or("", |folder| folder.path.as_str());
        self.path_input
            .update(cx, |input, cx| input.set_value(path, window, cx));
        self.folder = folder;
        self.selected = None;
        self.preview = None;
        self.preview_task = None;
        self.invalid_path = false;
        self.row_scroll = UniformListScrollHandle::new();
        self.focus.focus(window, cx);
        self.load_listing(cx);
    }

    fn open_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = &self.folder else { return };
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
        let folder = self.folder.clone();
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

    fn activate_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Listing::Rows(rows) = &self.listing else {
            return;
        };
        let (Some(row), Some(folder)) = (rows.get(index), &self.folder) else {
            return;
        };
        if row.kind == EntryKind::Folder {
            self.navigate(Some(folder.at(row.key.path.clone())), window, cx);
            return;
        }
        if row.name.to_ascii_lowercase().ends_with(".slides.json") {
            self.open_slide_row(index, cx);
            return;
        }
        let file = row.key.document_id.as_ref().map(|id| DocumentFile {
            id: id.clone(),
            locator: DocumentLocator {
                toryo_id: folder.root.toryo_id.clone(),
                root_id: folder.root.root_id.clone(),
                relative_path: row.key.path.clone(),
            },
        });
        // The plain preview cannot display a PDF or a study's linked panes.
        if let Some(document) = file.as_ref().filter(|file| {
            let path = &file.locator.relative_path;
            path.ends_with(".study.md")
                || matches!(file.media(), Media::Pdf)
        }) {
            let id = document.id.clone();
            let _ = self.client.update(cx, |client, cx| client.open_document_id(id, window, cx));
            return;
        }
        self.open_preview(
            PreviewFile {
                name: row.name.clone(),
                file,
                size: row.size,
            },
            cx,
        );
    }

    fn open_preview(&mut self, preview: PreviewFile, cx: &mut Context<Self>) {
        self.preview_task = None;
        self.preview_scroll = ScrollHandle::new();
        self.preview = Some((preview.clone(), Preview::Loading));
        let address = self.address;
        let locale = self.locale;
        let renderer = cx.svg_renderer();
        self.preview_task = Some(cx.spawn(async move |view, cx| {
            let state = preview.read(address, locale, renderer).await;
            let _ = view.update(cx, |this, cx| {
                if let Some((_, preview)) = &mut this.preview {
                    *preview = state;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.invalid_path = false;
        self.load_listing(cx);
        if let Some((file, _)) = &self.preview {
            let file = file.clone();
            self.open_preview(file, cx);
        }
    }

    fn toggle_sort(&mut self, column: Column, cx: &mut Context<Self>) {
        self.sort = self.sort.toggled(column);
        self.sort_rows();
        cx.notify();
    }

    fn open_in_other_pane(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((file, _)) = &self.preview else {
            return;
        };
        let other = self.pane.other();
        let _ = self.client.update(cx, |client, cx| {
            client.open_files(other, window, cx);
            let tab = match other {
                Pane::Main => client.files_panes.main(),
                Pane::Right => client.files_panes.right(),
            };
            if let Some(tab) = tab {
                tab.update(cx, |tab, cx| tab.open_preview(file.clone(), cx));
            }
        });
    }
}

impl PreviewFile {
    async fn read(
        self,
        address: SocketAddr,
        locale: Locale,
        renderer: gpui_kit::SvgRenderer,
    ) -> Preview {
        let Some(file) = self.file else {
            return Preview::Unavailable;
        };
        let limit = match file.media() {
            Media::Pdf => return Preview::Unsupported,
            Media::Text => MAX_DOCUMENT_VIEW_BYTES as u64,
            Media::Image(_) => MAX_FILE_BYTES,
        };
        match file.read(address, locale, renderer).await {
            Ok(Content::Text(snapshot)) => Preview::Text(snapshot.text.into()),
            Ok(Content::Image { data, .. }) => Preview::Image(data),
            Ok(Content::Pdf { .. }) => Preview::Unsupported,
            Err(error) => match error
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
            },
        }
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
