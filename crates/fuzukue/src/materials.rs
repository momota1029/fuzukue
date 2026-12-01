use std::{path::{Component, Path, PathBuf}, time::Duration};

use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, h_flex, v_flex,
    button::{Button, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit::{ClipboardItem, Context, Div, EntityInputHandler as _, Focusable as _, Pixels, Task, Window, div, prelude::*, px};
use fuzukue_proto::PaperTexEntry;
use serde::{Deserialize, Serialize};

use crate::{RightPane, Workbench, icons::Symbol, settings_file};

const STATE_KEY: &str = "material_tabs_v1";

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Material {
    Pdf { path: String },
    Card { deck: String, id: String },
    Deck { deck: String },
    Tex { path: String },
    File { path: String },
}

impl Material {
    pub(super) fn pdf(path: &str) -> Self {
        Self::Pdf { path: path.into() }
    }

    pub(super) fn tex(path: &str) -> Self {
        Self::Tex { path: path.into() }
    }

    pub(super) fn name(&self) -> &str {
        match self {
            Self::Card { id, .. } => id,
            Self::Deck { deck } => deck.rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or("."),
            Self::Pdf { path } | Self::Tex { path } | Self::File { path } => Path::new(path)
                .file_name().and_then(|name| name.to_str()).unwrap_or(path),
        }
    }

    fn sidebar_key(&self) -> String {
        serde_json::to_string(self).expect("a material identity contains only strings")
    }

    fn location(&self) -> &str {
        match self {
            Self::Card { deck, .. } | Self::Deck { deck } => if deck.is_empty() { "." } else { deck },
            Self::Pdf { path } | Self::Tex { path } | Self::File { path } => path,
        }
    }

}

#[derive(Clone)]
pub(super) struct WorkspaceFileDrag {
    pub(super) path: String,
    pub(super) connection_epoch: u64,
}

impl Render for WorkspaceFileDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = Path::new(&self.path).file_name().and_then(|name| name.to_str()).unwrap_or(&self.path);
        div().max_w(px(220.)).truncate().px_2().py_1().rounded_md().text_sm()
            .border_1().border_color(cx.theme().border).bg(cx.theme().background)
            .text_color(cx.theme().foreground).child(name.to_owned())
    }
}

pub(super) use fuzukue_view::{document_title, plain_document_title};

fn document_material(item: &Material, tabs: &[fuzukue_proto::TabView]) -> Option<Material> {
    let deck = match item {
        Material::Card { deck, .. } => deck.as_str(),
        Material::Pdf { path } => tabs.iter().flat_map(|tab| &tab.papers).find_map(|paper| {
            if let Some(entry) = paper.tex_entries.iter().find(|entry| &entry.pdf == path) {
                return Some(entry.deck.as_str());
            }
            let [deck] = paper.decks.as_slice() else { return None };
            let generated = Path::new(path).strip_prefix(if deck.is_empty() { "." } else { deck })
                .ok().is_some_and(|path| matches!(path.to_str(), Some("build/cards.pdf" | "cards.pdf")));
            (generated || paper.pdfs.contains(path)).then_some(deck.as_str())
        })?,
        _ => return None,
    };
    Some(Material::Deck { deck: deck.into() })
}

pub(super) fn relative_path(path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    Path::new(&path).components().try_fold(Vec::new(), |mut parts, part| {
        match part {
            Component::Normal(part) if !part.to_str()?.contains(':') => parts.push(part.to_str()?),
            Component::CurDir => {}
            _ => return None,
        }
        Some(parts)
    }).filter(|parts| !parts.is_empty()).map(|parts| parts.join("/"))
}

pub(super) fn pdf_quote_location(path: &str, page: usize) -> String {
    let name = Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or(path);
    tr!("material-pdf-location", name = name, page = page + 1)
}

pub(super) fn is_pdf(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

pub(super) fn is_tex(path: &str) -> bool {
    Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("tex"))
}

pub(super) fn sidebar_hidden(window: &Window) -> bool {
    window.viewport_size().width < px(820.)
}

pub(super) fn split_hidden(window: &Window) -> bool {
    window.viewport_size().width < px(700.)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Tab {
    item: Material,
    thread: String,
    title: String,
    #[serde(default)]
    latest: u64,
    #[serde(default)]
    workspace: bool,
    #[serde(default)]
    preview_only: bool,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    proof: bool,
    #[serde(default)]
    card_position: Option<(usize, f32)>,
    #[serde(default)]
    pdf_position: Option<PdfPosition>,
    #[serde(default)]
    tex_line: Option<usize>,
    #[serde(default)]
    from_pdf: Option<PdfOrigin>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct PdfOrigin {
    path: String,
    #[serde(default)]
    page: Option<usize>,
    position: Option<PdfPosition>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct CardQuoteAnchor {
    deck: String,
    card: String,
    proof: bool,
    source: Option<fuzukue_proto::CommentSource>,
    pdf: Option<PdfOrigin>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct PdfPosition {
    page: usize,
    x: f32,
    y: f32,
    zoom: Option<f32>,
    fit_page: bool,
}

impl From<gpui_pdf::ReadingPosition> for PdfPosition {
    fn from(gpui_pdf::ReadingPosition { page, x, y, zoom, fit_page }: gpui_pdf::ReadingPosition) -> Self {
        Self { page, x, y, zoom, fit_page }
    }
}

impl From<PdfPosition> for gpui_pdf::ReadingPosition {
    fn from(PdfPosition { page, x, y, zoom, fit_page }: PdfPosition) -> Self {
        Self { page, x, y, zoom, fit_page }
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Tabs {
    open: Vec<Tab>,
    closed: Vec<Tab>,
    chat: Option<Material>,
    tex: Option<Material>,
    pdf: Option<Material>,
    editing: bool,
    active_thread: String,
    tex_pdf_pinned: bool,
    manuscripts: std::collections::BTreeMap<String, ManuscriptPosition>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct ManuscriptPosition {
    cards: bool,
    bookmark: Option<crate::source_cards::Bookmark>,
}

impl Default for ManuscriptPosition {
    fn default() -> Self {
        Self { cards: true, bookmark: None }
    }
}

pub(super) struct CachedPdf {
    pub(super) workspace: Option<String>,
    pub(super) path: String,
    pub(super) view: gpui_kit::Entity<gpui_pdf::PdfView>,
    pub(super) digest: Option<String>,
    pub(super) refresh: bool,
}

#[derive(Default)]
pub(super) struct Materials {
    key: Option<String>,
    path: Option<PathBuf>,
    tabs: Tabs,
    saved: Tabs,
    save: Option<Task<()>>,
    restore: bool,
    pub(super) narrow_chat: bool,
    pub(super) narrow_tex: bool,
    tex_cards: Option<String>,
    focused_card: bool,
    navigation: u64,
    chat_focus: Option<gpui_kit::WeakFocusHandle>,
}

impl Materials {
    pub(super) fn revisited_manuscript(&self) -> Option<&str> {
        if !self.tabs.editing { return None; }
        let Material::Tex { path } = self.tabs.tex.as_ref()? else { return None };
        Some(path)
    }

    pub(super) fn manuscript_cards_selected(&self, root: &str) -> bool {
        self.tabs.manuscripts.get(root).is_none_or(|position| position.cards)
    }

    pub(super) fn conversation_selected(&self) -> bool {
        !self.tabs.editing && self.tabs.chat.is_none()
    }

    pub(super) fn legacy_closed_materials(&self) -> impl Iterator<Item = String> + '_ {
        self.tabs.closed.iter().filter(|tab| !tab.preview_only).map(|tab| tab.item.sidebar_key())
    }

    pub(super) fn restore_server_open_tabs(&mut self, rows: &std::collections::BTreeMap<String, bool>) {
        self.tabs.open.extend(self.tabs.closed.extract_if(.., |tab| rows.get(&tab.item.sidebar_key()) == Some(&false)));
    }

    fn tab(&self, item: &Material) -> Option<&Tab> {
        self.tabs.open.iter().find(|tab| &tab.item == item)
    }

    fn tab_mut(&mut self, item: &Material) -> Option<&mut Tab> {
        self.tabs.open.iter_mut().find(|tab| &tab.item == item)
    }

    fn open(&mut self, item: Material, thread: &str, title: String) -> &mut Tab {
        let latest = self.opened_sequence().saturating_add(1);
        if let Some(index) = self.tabs.open.iter().position(|tab| tab.item == item) {
            let tab = &mut self.tabs.open[index];
            tab.latest = latest;
            tab.preview_only = false;
            return tab;
        }
        let mut tab = self.tabs.closed.iter().position(|tab| tab.item == item)
            .map(|index| self.tabs.closed.remove(index))
            .unwrap_or_else(|| Tab {
                item, thread: thread.into(), title, latest, workspace: false, preview_only: false,
                pinned: false, proof: false, card_position: None,
                pdf_position: None, tex_line: None, from_pdf: None,
            });
        if !thread.is_empty() {
            tab.thread = thread.into();
        }
        tab.latest = latest;
        tab.preview_only = false;
        self.tabs.open.push(tab);
        self.tabs.open.last_mut().unwrap()
    }

    fn opened_sequence(&self) -> u64 {
        self.tabs.open.iter().chain(&self.tabs.closed).map(|tab| tab.latest).max().unwrap_or(0)
    }

    fn close(&mut self, item: &Material, shared: bool) {
        let Some(index) = self.tabs.open.iter().position(|tab| &tab.item == item) else { return };
        if !shared || self.tabs.open[index].preview_only {
            self.tabs.closed.push(self.tabs.open.remove(index));
            if self.tabs.closed.len() > 24 {
                self.tabs.closed.remove(0);
            }
        }
        // Keep material metadata available for the next server snapshot or reopen.
        let remaining = || self.tabs.open.iter().filter(|tab| &tab.item != item);
        if self.tabs.chat.as_ref() == Some(item) {
            self.tabs.chat = remaining()
                .filter(|tab| !tab.preview_only && !matches!(tab.item, Material::Tex { .. })).max_by_key(|tab| tab.latest)
                .map(|tab| tab.item.clone());
        }
        if self.tabs.pdf.as_ref() == Some(item) {
            self.tabs.pdf = remaining()
                .filter(|tab| matches!(tab.item, Material::Pdf { .. })).max_by_key(|tab| tab.latest)
                .map(|tab| tab.item.clone());
        }
        if self.tabs.tex.as_ref() == Some(item) {
            self.tabs.tex = remaining()
                .filter(|tab| matches!(tab.item, Material::Tex { .. })).max_by_key(|tab| tab.latest)
                .map(|tab| tab.item.clone());
        }
    }

    fn persist(&mut self) {
        self.save = None;
        if self.tabs == self.saved {
            return;
        }
        let (Some(path), Some(key)) = (&self.path, &self.key) else { return };
        let result = settings_file::update(path, |state| {
            let workspaces = state.entry(STATE_KEY).or_insert_with(|| toml::Value::Table(toml::Table::new()));
            if !workspaces.is_table() {
                *workspaces = toml::Value::Table(toml::Table::new());
            }
            workspaces.as_table_mut().unwrap().insert(key.clone(), toml::Value::try_from(&self.tabs)?);
            Ok(true)
        });
        match result {
            Ok(()) => self.saved = self.tabs.clone(),
            Err(error) => eprintln!("material tabs: {error:#}"),
        }
    }
}

impl Workbench {
    pub(super) fn clear_materials(&mut self, cx: &mut Context<Self>) {
        self.flush_materials(cx);
        self.materials = Default::default();
    }

    pub(super) fn shared_material_closed(
        &self, workspace: Option<&str>, item: &Material, decks: &[fuzukue_proto::TabView],
    ) -> bool {
        self.server_material_rows(workspace).is_some_and(|rows| {
            rows.get(&item.sidebar_key()) == Some(&true)
                || document_material(item, decks).is_some_and(|group| rows.get(&group.sidebar_key()) == Some(&true))
        })
    }

    pub(super) fn active_material_closed(&self, item: &Material) -> bool {
        self.shared_material_closed(None, item, &self.tabs)
    }

    fn set_material_rows(&self, workspace: Option<&str>, items: impl IntoIterator<Item = Material>, closed: bool) {
        if self.syncs_sidebar_rows() {
            self.set_server_sidebar_rows(workspace, items.into_iter().map(|item| {
                fuzukue_proto::SidebarRow::Material(item.sidebar_key())
            }).collect(), closed);
        }
    }

    fn reopen_material_row(&self, item: &Material) {
        if self.active_material_closed(item) || self.materials.tabs.closed.iter().any(|tab| &tab.item == item) {
            self.set_material_rows(None, std::iter::once(item.clone()).chain(document_material(item, &self.tabs)), false);
        }
    }

    pub(super) fn apply_server_material_rows(&mut self, cx: &mut Context<Self>) {
        if !self.syncs_sidebar_rows() {
            return;
        }
        if let Some(rows) = self.server_material_rows(None).cloned() {
            self.materials.restore_server_open_tabs(&rows);
            let chat = self.materials.tabs.chat.as_ref().is_some_and(|item| self.active_material_closed(item));
            let tex = self.materials.tabs.tex.as_ref().is_some_and(|item| self.active_material_closed(item));
            let pdf = self.materials.tabs.pdf.as_ref().is_some_and(|item| self.active_material_closed(item));
            if chat || tex || pdf {
                self.capture_material_positions(cx);
            }
            let dirty = self.source.active_path().is_some_and(|path| self.source.material_dirty(path));
            let close_pane = (chat && self.chat_material_pane() || tex && self.tex_screen()) && !dirty;
            if chat && (!self.chat_material_pane() || !dirty) {
                self.materials.tabs.chat = None;
            }
            if tex && (!self.tex_screen() || !dirty) {
                self.materials.tabs.tex = None;
                self.materials.tabs.editing = false;
            }
            if pdf {
                self.materials.tabs.pdf = None;
            }
            if close_pane {
                self.close_right_pane(cx);
            }
            self.schedule_material_save(cx);
        }
        let saved_rows: Vec<_> = self.workspaces.saved.keys().filter_map(|id| {
            self.server_material_rows(Some(id)).map(|rows| (id.clone(), rows.clone()))
        }).collect();
        for (id, rows) in saved_rows {
            self.workspaces.saved.get_mut(&id).unwrap().materials.restore_server_open_tabs(&rows);
        }
    }

    pub(super) fn restore_workspace_materials(&mut self, mut saved: Materials) {
        saved.restore = true;
        self.materials = saved;
    }

    pub(super) fn restore_cached_manuscript(&mut self) {
        if self.materials.tabs.editing && self.tex_document().is_some()
            && self.materials.tabs.tex.as_ref().is_some_and(|item| {
                !self.active_material_closed(item) && self.source.active_path() == Some(item.location())
            })
        {
            self.right = RightPane::Source;
            self.settings_open = false;
        }
    }

    pub(super) fn pending_restored_manuscript(&self) -> Option<&str> {
        if self.materials.restore && self.materials.tabs.editing {
            if let Some(Material::Tex { path }) = &self.materials.tabs.tex {
                return Some(path);
            }
        }
        None
    }

    pub(super) fn has_material_tabs(&self) -> bool {
        self.materials.tabs.open.iter().any(|tab| !self.active_material_closed(&tab.item))
    }

    pub(super) fn leave_tex_screen(&mut self) {
        self.materials.tabs.editing = false;
    }

    pub(super) fn has_tex_material(&self) -> bool {
        self.materials.tabs.tex.is_some()
    }

    pub(super) fn chat_material_pane(&self) -> bool {
        match self.right {
            RightPane::Pdf | RightPane::Read | RightPane::Card => !self.file_peek(),
            RightPane::Source => !self.file_peek() && matches!(self.materials.tabs.chat.as_ref(),
                Some(Material::File { path }) if self.source.active_path() == Some(path)),
            _ => false,
        }
    }

    pub(super) fn single_material_pane(&self, window: &Window) -> bool {
        split_hidden(window) && self.materials.narrow_chat && self.chat_material_pane() && !self.settings_open
    }

    pub(super) fn material_generation(&self) -> u64 {
        self.materials.navigation
    }

    pub(super) fn tex_screen(&self) -> bool {
        self.materials.tabs.editing && self.right == RightPane::Source && !self.settings_open
    }

    pub(super) fn workspace_pdf_selected(&self) -> bool {
        self.right == RightPane::Pdf && self.source.view == crate::source::SourceView::Editor
    }

    pub(super) fn material_pdf_visible(&self) -> bool {
        !self.settings_open && (self.right == RightPane::Pdf
            || (self.document_view_selected() && self.tex_pdf_path().is_some()))
    }

    pub(super) fn material_pdf_loaded(&self, path: &str) -> bool {
        self.materials.tab(&Material::pdf(path)).is_some()
    }

    pub(super) fn retain_tex_pdf_position(&mut self, previous: &str, replacement: &str, cx: &Context<Self>) {
        let position = self.pdf.as_ref().filter(|(path, _)| path == previous)
            .and_then(|(_, view)| view.read(cx).reading_position());
        let Some(position) = position else { return };
        let item = Material::pdf(replacement);
        let new_tab = self.materials.tab(&item).is_none();
        let tab = self.materials.open(item.clone(), &self.active, item.name().into());
        if new_tab {
            tab.preview_only = true;
        }
        tab.pdf_position = Some(position.into());
    }

    pub(super) fn material_pdf_position(&self, path: &str) -> Option<gpui_pdf::ReadingPosition> {
        self.materials.tab(&Material::pdf(path))?.pdf_position.map(Into::into)
    }

    fn schedule_material_save(&mut self, cx: &mut Context<Self>) {
        if self.materials.tabs == self.materials.saved || self.materials.save.is_some()
            || self.materials.key.is_none() || self.materials.path.is_none()
        {
            return;
        }
        self.materials.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update(cx, |this, _| this.materials.persist());
        }));
    }

    pub(super) fn flush_materials(&mut self, cx: &mut Context<Self>) {
        self.capture_material_positions(cx);
        self.materials.persist();
    }

    pub(super) fn manuscript_cards_selected(&self, root: &str) -> bool {
        self.materials.manuscript_cards_selected(root)
    }

    pub(super) fn set_manuscript_cards_selected(&mut self, root: String, cards: bool, cx: &mut Context<Self>) {
        self.materials.tabs.manuscripts.entry(root).or_default().cards = cards;
        self.schedule_material_save(cx);
    }

    pub(super) fn manuscript_bookmark(&self, root: &str) -> Option<crate::source_cards::Bookmark> {
        self.materials.tabs.manuscripts.get(root)?.bookmark.clone()
    }

    pub(super) fn capture_material_positions(&mut self, cx: &mut Context<Self>) {
        if self.materials.restore {
            return;
        }
        if let Some((path, view)) = &self.pdf {
            if let Some(tab) = self.materials.tab_mut(&Material::pdf(path)) {
                if let Some(position) = view.read(cx).reading_position() {
                    tab.pdf_position = Some(position.into());
                }
            }
        }
        if self.right == RightPane::Read {
            if let Some(Material::Card { deck, id }) = self.materials.tabs.chat.clone() {
                if self.deck == deck && self.pending_paper_open.is_none() && self.paper_jump.is_none() {
                    let position = self.read_list.logical_scroll_top();
                    let proof = self.proof_is_open(&id);
                    if let Some(tab) = self.materials.tab_mut(&Material::Card { deck, id }) {
                        tab.card_position = Some((position.item_ix, position.offset_in_item.into()));
                        tab.proof = proof;
                    }
                }
            }
        }
        if let Some((root, bookmark)) = self.source_cards_position() {
            self.materials.tabs.manuscripts.entry(root.to_owned()).or_default().bookmark = Some(bookmark);
        }
        self.save_manuscript_preview(cx);
        for (path, line) in self.source.material_lines(cx) {
            if let Some(tab) = self.materials.tab_mut(&Material::tex(path)) {
                tab.tex_line = Some(line);
            }
        }
        self.schedule_material_save(cx);
    }

    pub(super) fn load_workspace_materials(&mut self, key: &str) {
        if self.materials.key.as_deref() == Some(key) {
            return;
        }
        let path = self.appearance.settings_path().map(|path| path.with_extension("state.toml"));
        let tabs = path.as_deref().and_then(|path| settings_file::read(path).ok())
            .and_then(|state| state.get(STATE_KEY)?.get(key)?.clone().try_into::<Tabs>().ok());
        self.materials.key = Some(key.to_owned());
        self.materials.path = path;
        if let Some(tabs) = tabs.filter(|_| self.materials.tabs.open.is_empty()) {
            self.materials.saved = tabs.clone();
            self.materials.tabs = tabs;
            self.materials.restore = true;
        }
    }

    pub(super) fn sync_materials(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.workspaces.active.clone() {
            self.load_workspace_materials(&key);
        }
        if self.materials.restore && !self.receiving_backlog && self.threads_loaded {
            self.apply_server_material_rows(cx);
            self.materials.restore = false;
            let thread = self.materials.tabs.active_thread.clone();
            if !self.thread_row_closed(None, &thread)
                && self.threads.iter().any(|entry| entry.id == thread && !entry.archived)
            {
                self.select_thread(thread, cx);
            }
            if self.materials.tabs.editing {
                self.switch_material_screen(true, window, cx);
            } else if let Some(item) = self.materials.tabs.chat.clone() {
                if matches!(item, Material::File { .. } | Material::Pdf { .. }) {
                    self.open_sidebar_material(item, window, cx);
                } else {
                    self.activate_material(item, window, cx);
                }
            }
        }
        if !self.active.is_empty() {
            for tab in &mut self.materials.tabs.open {
                if tab.thread.is_empty() && !tab.workspace {
                    tab.thread.clone_from(&self.active);
                }
            }
        }
        if self.threads_loaded && !self.materials.restore {
            self.materials.tabs.active_thread.clone_from(&self.active);
        }
        if self.tex_screen() && !self.materials.tabs.tex_pdf_pinned && self.protocol < fuzukue_proto::TEX_EDITOR_PROTOCOL {
            if let Some(Material::Tex { path }) = self.materials.tabs.tex.clone() {
                self.use_unique_tex_output(&path);
            }
        }
        if self.document_cards_selected() && self.materials.focused_card && self.pending_paper_open.is_none() {
            if let Some(path) = self.paper_pdf_path().filter(|path| self.pdfs.contains(path)) {
                let item = Material::pdf(&path);
                if self.materials.tab(&item).is_none() {
                    self.materials.open(item.clone(), &self.active, item.name().into()).preview_only = true;
                }
                self.materials.tabs.pdf = Some(item);
            }
        }
        self.sync_deferred_source(window, cx);
        self.sync_source_cards(window, cx);
        if self.document_view_selected() && !self.source_cards_visible()
            && self.pdf_path.as_deref() != self.tex_pdf_path()
        {
            if let Some(path) = self.tex_pdf_path().map(str::to_owned) {
                if self.tex_screen() && self.protocol >= fuzukue_proto::TEX_EDITOR_PROTOCOL {
                    let item = Material::pdf(&path);
                    if self.materials.tab(&item).is_none() {
                        self.materials.open(item.clone(), &self.active, item.name().into()).preview_only = true;
                    }
                    self.materials.tabs.pdf = Some(item);
                }
                self.load_pdf(path, Some(window), cx);
            }
        }
        self.capture_material_positions(cx);
    }

    pub(super) fn tex_pdf_path(&self) -> Option<&str> {
        if self.tex_screen() && self.protocol >= fuzukue_proto::TEX_EDITOR_PROTOCOL {
            return self.resolved_tex_pdf();
        }
        let Some(Material::Pdf { path }) = self.materials.tabs.pdf.as_ref() else { return None };
        Some(path)
    }

    pub(super) fn material_navigation_changed(&mut self) {
        self.clear_early_manuscript();
        self.materials.navigation = self.materials.navigation.wrapping_add(1);
        self.materials.tex_cards = None;
        self.materials.focused_card = false;
        self.comment_popup = None;
    }

    pub(super) fn remember_pdf_material(&mut self, path: &str, cx: &mut Context<Self>) {
        self.capture_material_positions(cx);
        self.material_navigation_changed();
        self.pending_paper_open = None;
        self.from_pdf = false;
        self.dismiss_pdf_popup(cx);
        self.settings_open = false;
        let item = Material::pdf(path);
        self.reopen_material_row(&item);
        self.materials.open(item.clone(), &self.active, item.name().into());
        if self.tex_screen() {
            self.materials.tabs.pdf = Some(item);
            self.materials.tabs.tex_pdf_pinned = true;
            self.materials.narrow_tex = true;
        } else {
            if !self.materials.tabs.tex_pdf_pinned || self.materials.tabs.pdf.is_none() {
                self.materials.tabs.pdf = Some(item.clone());
            }
            self.right = RightPane::Pdf;
            self.source.view = crate::source::SourceView::Legacy;
            self.materials.tabs.chat = Some(item);
            self.materials.tabs.editing = false;
            self.materials.narrow_chat = true;
        }
        self.schedule_material_save(cx);
    }

    pub(super) fn remember_paper_pdf_material(&mut self, path: &str, cx: &mut Context<Self>) {
        let item = Material::pdf(path);
        if self.materials.tabs.chat.as_ref() == Some(&item) || self.active_material_closed(&item) {
            return;
        }
        self.capture_material_positions(cx);
        self.material_navigation_changed();
        self.materials.open(item.clone(), &self.active, item.name().into());
        if !self.materials.tabs.tex_pdf_pinned || self.materials.tabs.pdf.is_none() {
            self.materials.tabs.pdf = Some(item.clone());
        }
        self.materials.tabs.chat = Some(item);
        self.materials.narrow_chat = true;
        self.schedule_material_save(cx);
    }

    pub(super) fn remember_tex_material(&mut self, path: &str, reveal: bool, cx: &mut Context<Self>) {
        let item = Material::tex(path);
        if reveal {
            self.reopen_material_row(&item);
        } else if self.active_material_closed(&item) {
            return;
        }
        self.materials.open(item.clone(), &self.active, item.name().into());
        if reveal {
            self.capture_material_positions(cx);
            self.material_navigation_changed();
            self.pending_paper_open = None;
            self.settings_open = false;
            self.materials.tabs.tex = Some(item);
            self.materials.tabs.editing = true;
            if self.protocol < fuzukue_proto::TEX_EDITOR_PROTOCOL {
                self.use_unique_tex_output(path);
            }
            self.materials.narrow_tex = false;
        }
        self.schedule_material_save(cx);
    }

    pub(super) fn remember_source_material(&mut self, path: &str, reveal: bool, cx: &mut Context<Self>) {
        if relative_path(path).as_deref() != Some(path) {
            return;
        }
        let item = Material::File { path: path.into() };
        if reveal {
            self.reopen_material_row(&item);
        } else if self.active_material_closed(&item) {
            return;
        }
        self.materials.open(item.clone(), &self.active, item.name().into());
        if reveal {
            self.material_navigation_changed();
            self.materials.tabs.chat = Some(item);
            self.materials.narrow_chat = true;
        }
        self.schedule_material_save(cx);
    }

    pub(super) fn manuscript_entries(&self) -> impl Iterator<Item = &PaperTexEntry> {
        self.tabs.iter().flat_map(|tab| &tab.papers).flat_map(|paper| &paper.tex_entries)
    }

    fn use_unique_tex_output(&mut self, source: &str) {
        if !self.materials.tabs.tex_pdf_pinned {
            let paired = self.manuscript_entries().find(|entry| entry.tex == source).map(|entry| entry.pdf.clone());
            if let Some(pdf) = paired {
                self.materials.tabs.pdf = self.pdfs.contains(&pdf).then(|| Material::pdf(&pdf));
                if let Some(item) = self.materials.tabs.pdf.clone() {
                    if self.materials.tab(&item).is_none() {
                        self.materials.open(item.clone(), &self.active, item.name().into()).preview_only = true;
                    }
                }
                return;
            }
        }
        if self.materials.tabs.pdf.is_some() {
            return;
        }
        let source = Path::new(source);
        let Some(stem) = source.file_stem() else { return };
        let mut pdfs = self.pdfs.iter().filter(|path| {
            let pdf = Path::new(path);
            pdf.file_stem() == Some(stem) && (pdf.parent() == source.parent()
                || pdf.parent().and_then(Path::parent) == source.parent())
        });
        if let Some(path) = pdfs.next().filter(|_| pdfs.next().is_none()) {
            let item = Material::pdf(path);
            if self.materials.tab(&item).is_none() {
                self.materials.open(item.clone(), &self.active, item.name().into()).preview_only = true;
            }
            self.materials.tabs.pdf = Some(item);
        }
    }

    fn file_material(&self, path: &str) -> Material {
        if is_pdf(path) {
            Material::pdf(path)
        } else if is_tex(path) || (self.protocol >= fuzukue_proto::TEX_EDITOR_PROTOCOL
            && crate::tex_editor::is_tex_input(path))
        {
            Material::tex(path)
        } else {
            Material::File { path: path.into() }
        }
    }

    fn file_paths(&self, path: &str) -> (Option<String>, Option<String>) {
        let root = self.workspaces.current().map(|entry| entry.path.trim_end_matches('/'));
        if path.starts_with('/') {
            let relative = root.and_then(|root| path.strip_prefix(root)?.strip_prefix('/'))
                .and_then(relative_path);
            return (Some(path.to_owned()), relative);
        }
        let relative = relative_path(path);
        let absolute = root.zip(relative.as_deref()).map(|(root, path)| format!("{root}/{path}"));
        (absolute, relative)
    }

    fn file_drag(&self, path: &str) -> Option<WorkspaceFileDrag> {
        Some(WorkspaceFileDrag { path: self.file_paths(path).1?, connection_epoch: self.connection_epoch })
    }

    pub(super) fn file_header_name(
        &self, path: &str, id: &'static str, name: String,
    ) -> gpui_kit::Stateful<Div> {
        div().id(id).min_w_0().truncate().child(name)
            .when_some(self.file_drag(path), |label, drag| {
                label.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
            })
    }

    pub(super) fn file_header_menu(&self, path: &str, cx: &Context<Self>) -> impl IntoElement {
        let (absolute, relative) = self.file_paths(path);
        let inbox = relative.as_ref().filter(|path| fuzukue_proto::is_inbox_upload_path(Path::new(path)))
            .cloned();
        let resolve = inbox.clone().filter(|_| self.file_browser_supported());
        let absolute = absolute.filter(|_| inbox.is_none());
        let item = relative.as_deref().map(|path| self.file_material(path));
        let pinned = item.as_ref().and_then(|item| self.materials.tab(item)).is_some_and(|tab| tab.pinned);
        let view = cx.weak_entity();
        crate::sidebar::row_button("file-header-menu", Symbol::Ellipsis, tr!("editor-file-actions"))
            .dropdown_menu(move |menu, _, _| {
                let absolute = absolute.clone();
                let relative = relative.clone();
                let item = item.clone();
                let can_pin = item.is_some();
                let view = view.clone();
                let copy_view = view.clone();
                let resolve = resolve.clone();
                menu.item(PopupMenuItem::new(tr!("editor-copy-path")).disabled(absolute.is_none() && resolve.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(path) = &resolve {
                            let _ = copy_view.update(cx, |this, _| this.copy_resolved_file_path(path.clone()));
                        } else if let Some(path) = &absolute {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                        }
                    }))
                    .item(PopupMenuItem::new(tr!("editor-copy-relative-path")).disabled(relative.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(path) = &relative {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                            }
                        }))
                    .separator()
                    .item(PopupMenuItem::new(if pinned { tr!("threads-unpin") } else { tr!("editor-pin-tab") })
                        .icon(Symbol::Pin.icon()).disabled(!can_pin)
                        .on_click(move |_, window, cx| {
                            if let Some(item) = &item {
                                let _ = view.update(cx, |this, cx| this.toggle_file_pin(item.clone(), window, cx));
                            }
                        }))
            })
    }

    fn toggle_file_pin(&mut self, item: Material, window: &mut Window, cx: &mut Context<Self>) {
        if self.materials.tab(&item).is_none() {
            self.open_material_file(item.location().to_owned(), None, window, cx);
        }
        let Some(tab) = self.materials.tab_mut(&item) else { return };
        tab.pinned = !tab.pinned;
        if tab.pinned {
            tab.preview_only = false;
            self.reopen_material_row(&item);
        }
        self.schedule_material_save(cx);
        cx.notify();
    }

    pub(super) fn open_material_file(
        &mut self, path: String, lines: Option<std::ops::RangeInclusive<usize>>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let item = relative_path(&path).map(|path| self.file_material(&path));
        if is_pdf(&path) {
            self.open_pdf(path, Some(window), cx);
        } else {
            self.open_source_file(path, lines, window, cx);
        }
        if let Some(item) = item {
            self.assign_material_to_thread(&item, cx);
        }
    }

    pub(super) fn assign_material_to_thread(&mut self, item: &Material, cx: &mut Context<Self>) {
        let Some(tab) = self.materials.tab_mut(item) else { return };
        if !self.active.is_empty() && (tab.thread != self.active || tab.workspace) {
            tab.workspace = false;
            tab.thread.clone_from(&self.active);
            self.sidebar.closed_threads.remove(&self.active);
            self.schedule_material_save(cx);
        }
    }

    pub(super) fn open_card_link(&mut self, target: String, cx: &mut Context<Self>) {
        if let Some((deck, id)) = target.rsplit_once('#') {
            if !id.is_empty() && (deck == "." || relative_path(deck).is_some()) {
                self.open_card_material(deck.into(), id.into(), false, None, cx);
            }
        } else {
            self.open_card_material(self.deck.clone(), target, false, None, cx);
        }
    }

    pub(super) fn open_card_material(
        &mut self, deck: String, id: String, proof: bool, from_pdf: Option<(String, usize)>, cx: &mut Context<Self>,
    ) {
        self.capture_material_positions(cx);
        self.material_navigation_changed();
        let deck = crate::wire_deck(&deck).to_owned();
        let title = (deck == self.deck).then(|| self.cards.iter().find(|card| card.id == id))
            .flatten().filter(|card| !card.title.is_empty()).map(|card| card.title.clone())
            .unwrap_or_else(|| id.clone());
        let item = Material::Card { deck: deck.clone(), id: id.clone() };
        let origin = from_pdf.map(|(path, page)| {
            let position = self.material_pdf_position(&path).map(Into::into);
            PdfOrigin { path, page: Some(page), position }
        });
        self.reopen_material_row(&item);
        let tab = self.materials.open(item.clone(), &self.active, title);
        if let Some(origin) = origin {
            tab.from_pdf = Some(origin);
            tab.proof = proof;
            tab.card_position = None;
        }
        self.materials.tabs.chat = Some(item);
        self.materials.tabs.editing = false;
        self.materials.narrow_chat = true;
        self.open_paper_target(deck, Some(id), false, cx);
        self.schedule_material_save(cx);
    }

    pub(super) fn restore_card_material(&mut self, card: &str) {
        let key = Material::Card { deck: self.deck.clone(), id: card.into() };
        let Some(tab) = self.materials.tab_mut(&key) else { return };
        if let Some(title) = self.cards.iter().find(|entry| entry.id == card).map(|entry| &entry.title) {
            if !title.is_empty() {
                tab.title.clone_from(title);
            }
        }
        if let Some((item_ix, offset)) = tab.card_position {
            if item_ix < self.read_rows.len() && offset.is_finite() {
                self.paper_jump = None;
                self.read_list.scroll_to(gpui_kit::ListOffset { item_ix, offset_in_item: px(offset.max(0.)) });
            }
        }
    }

    pub(super) fn material_card_proof(&self, card: &str) -> bool {
        self.materials.tab(&Material::Card { deck: self.deck.clone(), id: card.into() })
            .is_some_and(|tab| tab.proof)
    }

    pub(super) fn material_card_active(&self, card: &str) -> bool {
        self.materials.tabs.chat.as_ref() == Some(&Material::Card { deck: self.deck.clone(), id: card.into() })
    }

    fn material_pdf_origin(&self) -> Option<&PdfOrigin> {
        let item @ Material::Card { deck, .. } = self.materials.tabs.chat.as_ref()? else { return None };
        if deck != &self.deck || !matches!(self.right, RightPane::Read | RightPane::Card) {
            return None;
        }
        self.materials.tab(item)?.from_pdf.as_ref()
    }

    pub(super) fn material_return_pdf(&self) -> Option<&str> {
        Some(&self.material_pdf_origin()?.path)
    }

    pub(super) fn return_to_material_pdf(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let position = self.material_pdf_origin().filter(|origin| origin.path == path)
            .and_then(|origin| origin.position);
        self.open_pdf(path.clone(), Some(window), cx);
        if let Some(position) = position {
            if let Some(tab) = self.materials.tab_mut(&Material::pdf(&path)) {
                tab.pdf_position = Some(position);
            }
            if let Some((_, view)) = self.pdf.as_ref().filter(|(loaded, _)| loaded == &path) {
                view.update(cx, |pdf, cx| pdf.restore_reading_position(position.into(), cx));
            }
        }
    }

    pub(super) fn activate_material(&mut self, item: Material, window: &mut Window, cx: &mut Context<Self>) {
        match item {
            Material::Pdf { path } => self.open_pdf(path, Some(window), cx),
            Material::Card { deck, id } => self.open_card_material(deck, id, false, None, cx),
            Material::Deck { deck } => self.open_deck_material(deck, cx),
            Material::File { path } => self.open_source_file(path, None, window, cx),
            Material::Tex { path } => {
                let line = self.materials.tab(&Material::tex(&path)).or_else(|| {
                    self.materials.tabs.closed.iter().find(|tab| tab.item == Material::tex(&path))
                }).and_then(|tab| tab.tex_line);
                let lines = (!self.source.has_cached_path(&path)).then_some(line).flatten().map(|line| line..=line);
                self.open_workspace_source(path, lines, window, cx);
            }
        }
    }

    pub(super) fn switch_material_screen(&mut self, editing: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_material_positions(cx);
        self.material_navigation_changed();
        self.settings_open = false;
        if editing && !self.tex_screen() {
            self.materials.chat_focus = window.focused(cx).filter(|focus| {
                *focus == self.input.read(cx).focus_handle(cx)
                    || self.chat_focus.contains_focused(window, cx)
            }).map(|focus| focus.downgrade());
        }
        self.materials.tabs.editing = editing;
        if editing {
            self.right = RightPane::Source;
            if let Some(item) = self.materials.tabs.tex.clone().filter(|item| !self.active_material_closed(item)) {
                self.activate_material(item, window, cx);
            }
            if let Some(Material::Pdf { path }) = self.materials.tabs.pdf.clone().filter(|item| !self.active_material_closed(item)) {
                self.load_pdf(path, Some(window), cx);
            }
        } else {
            self.right = RightPane::None;
            if let Some(item) = self.materials.tabs.chat.clone().filter(|item| !self.active_material_closed(item)) {
                // The two selections are independent. Returning to the chat PDF
                // leaves the editor's PDF selection intact.
                let editor_pdf = self.materials.tabs.pdf.clone();
                self.activate_material(item, window, cx);
                self.materials.tabs.pdf = editor_pdf;
            }
            self.materials.narrow_chat = false;
            if let Some(focus) = self.materials.chat_focus.take().and_then(|focus| focus.upgrade()) {
                focus.focus(window, cx);
            }
        }
        self.schedule_material_save(cx);
        cx.notify();
    }

    pub(super) fn close_source_material(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let item = if is_tex(path) { Material::tex(path) } else { Material::File { path: path.into() } };
        let selected = self.tex_screen() && self.materials.tabs.tex.as_ref() == Some(&item);
        if self.materials.tab(&item).is_some_and(|tab| !tab.preview_only) {
            self.set_material_rows(None, [item.clone()], true);
        }
        self.materials.close(&item, self.syncs_sidebar_rows());
        if selected {
            self.switch_material_screen(true, window, cx);
        }
        self.schedule_material_save(cx);
    }

    pub(super) fn close_material(&mut self, item: Material, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_material_positions(cx);
        if let Material::Tex { path } | Material::File { path } = &item {
            if !crate::tex_editor::is_tex_input(path) && self.source.material_dirty(path) && !self.active_material_closed(&item) {
                self.open_sidebar_material(item.clone(), window, cx);
            }
            if self.close_source_path(path, window, cx) {
                return;
            }
            self.close_source_material(path, window, cx);
            return;
        }
        let editing = self.tex_screen();
        let displayed = if editing { &self.materials.tabs.pdf } else { &self.materials.tabs.chat };
        let selected = (editing || self.chat_material_pane()) && displayed.as_ref() == Some(&item);
        let closing_card = selected && self.document_cards_selected();
        if selected {
            self.material_navigation_changed();
        }
        if self.materials.tab(&item).is_some_and(|tab| !tab.preview_only) {
            self.set_material_rows(None, [item.clone()], true);
        }
        self.materials.close(&item, self.syncs_sidebar_rows());
        if closing_card {
            self.return_to_sidebar_conversation(cx);
        } else if selected {
            let next = if editing { &self.materials.tabs.pdf } else { &self.materials.tabs.chat };
            if let Some(next) = next.clone().filter(|item| !self.settings_open && !self.active_material_closed(item)) {
                self.activate_material(next, window, cx);
            } else if !editing {
                self.close_right_pane(cx);
            }
        }
        if matches!(&item, Material::Pdf { path } if self.pdf_path.as_ref() == Some(path)) {
            self.park_pdf();
            self.pdf_path = None;
            self.pdf_digest = None;
            self.pdf_request += 1;
        }
        self.schedule_material_save(cx);
        cx.notify();
    }

    fn material_owner<'a>(tab: &'a Tab, threads: &[fuzukue_proto::ThreadView], active: &'a str) -> &'a str {
        if tab.workspace {
            ""
        } else if threads.iter().any(|thread| thread.id == tab.thread && !thread.archived) {
            &tab.thread
        } else {
            active
        }
    }

    fn material_label(materials: &Materials, tab: &Tab) -> String {
        let duplicate = materials.tabs.open.iter().any(|other| {
            other.item != tab.item && (other.title == tab.title || other.item.name() == tab.item.name())
        });
        if !duplicate {
            return tab.title.clone();
        }
        let location = match &tab.item {
            Material::Card { .. } | Material::Deck { .. } => tab.item.location(),
            Material::Pdf { path } | Material::Tex { path } | Material::File { path } => {
                path.rsplit_once('/').map_or(".", |(dir, _)| dir)
            }
        };
        format!("{} · {location}", tab.title)
    }

    fn workspace_materials(&self, workspace: Option<&str>) -> Option<(&Materials, &[fuzukue_proto::ThreadView], &str)> {
        if let Some(workspace) = workspace {
            let saved = self.workspaces.saved.get(workspace)?;
            let threads = self.workspaces.sidebar_listings.get(workspace).map_or(&[][..], |list| list.threads.as_slice());
            Some((&saved.materials, threads, saved.materials.tabs.active_thread.as_str()))
        } else {
            let active = if self.threads_loaded { &self.active } else { &self.materials.tabs.active_thread };
            Some((&self.materials, self.active_sidebar_threads(), active))
        }
    }

    pub(super) fn has_sidebar_materials(&self, workspace: Option<&str>, thread: Option<&str>) -> bool {
        self.workspace_materials(workspace).is_some_and(|(materials, threads, active)| {
            let decks = workspace.and_then(|id| self.workspaces.saved.get(id)).map_or(self.tabs.as_slice(), |saved| &saved.tabs);
            materials.tabs.open.iter().any(|tab| {
                !tab.preview_only && !self.shared_material_closed(workspace, &tab.item, decks)
                    && thread.is_none_or(|id| Self::material_owner(tab, threads, active) == id)
            })
        })
    }

    pub(super) fn render_workspace_material_tabs(
        &self, workspace: Option<&str>, thread: &str, width: Pixels, window: &Window, cx: &Context<Self>,
        guide: &crate::sidebar::TreeGuide,
    ) -> Div {
        let Some((materials, threads, active)) = self.workspace_materials(workspace) else { return v_flex() };
        let theme = cx.theme();
        let decks = workspace.and_then(|id| self.workspaces.saved.get(id))
            .map_or(self.tabs.as_slice(), |saved| &saved.tabs);
        let mut shown = std::collections::HashSet::new();
        let selection = if self.tex_screen() || self.tex_card_path().is_some() {
            self.materials.tabs.tex.as_ref()
        } else if self.chat_material_pane() {
            self.materials.tabs.chat.as_ref()
        } else {
            None
        };
        let visible = materials.tabs.open.iter().enumerate()
            .filter(|(_, tab)| !tab.preview_only && !self.shared_material_closed(workspace, &tab.item, decks)
                && Self::material_owner(tab, threads, active) == thread);
        guide.children(!thread.is_empty(), cx)
            .children(visible.clone().filter(|(_, tab)| tab.pinned)
                .chain(visible.filter(|(_, tab)| !tab.pinned))
                .filter_map(|(index, tab)| {
                    let key = document_material(&tab.item, decks).unwrap_or_else(|| tab.item.clone());
                    if !shown.insert(key.clone()) { return None; }
                    let selected = workspace.is_none() && !self.settings_open && selection.is_some_and(|item| {
                        *item == key || document_material(item, decks).as_ref() == Some(&key)
                    });
                    let source = workspace.and_then(|id| self.workspaces.saved.get(id)).map_or(&self.source, |saved| &saved.source);
                    let dirty = matches!(&tab.item, Material::Tex { path } | Material::File { path } if source.material_dirty(path));
                    let open_workspace = workspace.map(str::to_owned);
                    let close_workspace = open_workspace.clone();
                    let close_owner = thread.to_owned();
                    let session = thread.to_owned();
                    let item = key;
                    let drag = match &item {
                        Material::File { path } | Material::Tex { path } | Material::Pdf { path }
                            if workspace.is_none() => self.file_drag(path),
                        _ => None,
                    };
                    let close = item.clone();
                    let label = match &item {
                        Material::Deck { deck } => document_title(decks, deck)
                            .map(plain_document_title)
                            .or_else(|| materials.tab(&item).map(|tab| tab.title.clone()))
                            .unwrap_or_else(|| item.name().to_owned()),
                        _ => Self::material_label(materials, tab),
                    };
                    let indent = if thread.is_empty() { px(0.) } else { crate::sidebar::TREE_CHILD_INDENT };
                    let dirty_space = if dirty { px(12.) } else { px(0.) };
                    let name_width = width - indent - dirty_space - crate::sidebar::SIDEBAR_ROW_INSET
                        - window.rem_size() * 1.5 - px(16.);
                    let tip = format!("{} · {}", label, item.location());
                    let hover_key = format!("material-{}-{thread}-{index}", workspace.unwrap_or_default());
                    let actions = selected || self.sidebar.hovered_tree_row.as_ref() == Some(&hover_key)
                        || self.tree_menu_open(&hover_key);
                    Some(v_flex().id(format!("material-tab-{index}")).relative().min_w_0().rounded_sm()
                        .children(selected.then(|| crate::sidebar::tree_selection(self.workspace_tree_nested() || !thread.is_empty(), theme.muted)))
                        .on_hover(cx.listener(move |this, hovering: &bool, _, cx| {
                            if *hovering { this.sidebar.hovered_tree_row = Some(hover_key.clone()); }
                            else if this.sidebar.hovered_tree_row.as_ref() == Some(&hover_key) { this.sidebar.hovered_tree_row = None; }
                            cx.notify();
                        }))
                        .child(h_flex().relative().min_w_0().items_stretch()
                        .when(self.workspace_tree_nested() || !thread.is_empty(), |row| row.child(guide.branch()))
                        .child(h_flex().id(format!("material-open-{index}")).flex_1().min_w_0()
                            .min_h(crate::sidebar::TREE_ROW_PITCH).self_stretch()
                            .pl(crate::sidebar::SIDEBAR_ROW_INSET).pr_2().gap_2()
                            .line_height(crate::appearance::UI_LINE_HEIGHT)
                            .cursor_pointer().text_sm().items_start()
                            .aria_label(label.clone())
                            .when(!self.sidebar_popup_open(), |row| {
                                row.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            })
                            .child(crate::sidebar::tree_first_line().child(
                                crate::sidebar::sidebar_icon(Symbol::FileText
                                    .tinted(if selected { theme.link } else { theme.muted_foreground }).size(px(15.)))
                                    .id(format!("material-glyph-{index}"))))
                            .child(self.sidebar_title(format!("material-name-{index}"), label.into(), name_width,
                                if actions { crate::sidebar::TREE_ROW_HEIGHT } else { px(0.) }, true, window))
                            .when(dirty, |row| row.child(crate::sidebar::tree_first_line().child(crate::source::editing::dirty_dot(cx))))
                            .when_some(drag, |row, drag| row.on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone())))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_workspace_sidebar_material(open_workspace.clone(), session.clone(), item.clone(), window, cx);
                            }))))
                        .children(actions.then(|| h_flex().justify_end().min_h(crate::sidebar::TREE_ROW_HEIGHT)
                            .absolute().right_0().bottom(crate::sidebar::TREE_ROW_PADDING)
                        .child(crate::sidebar::tree_row_button(format!("material-close-{index}"), Symbol::X, tr!("material-close"), cx)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_workspace_material(close_workspace.clone(), &close_owner, close.clone(), window, cx);
                            }))))))
                }))
    }

    fn close_workspace_material(&mut self, workspace: Option<String>, owner: &str, item: Material, window: &mut Window, cx: &mut Context<Self>) {
        let shared = self.syncs_sidebar_rows();
        if matches!(item, Material::Deck { .. }) {
            self.set_material_rows(workspace.as_deref(), [item.clone()], true);
            let keys = self.workspace_materials(workspace.as_deref()).map(|(materials, threads, active)| {
                let decks = workspace.as_deref().and_then(|id| self.workspaces.saved.get(id))
                    .map_or(self.tabs.as_slice(), |saved| &saved.tabs);
                materials.tabs.open.iter().filter(|tab| {
                    Self::material_owner(tab, threads, active) == owner
                        && (tab.item == item || document_material(&tab.item, decks).as_ref() == Some(&item))
                }).map(|tab| tab.item.clone()).collect::<Vec<_>>()
            }).unwrap_or_default();
            if let Some(saved) = workspace.as_deref().and_then(|id| self.workspaces.saved.get_mut(id)) {
                for key in keys { saved.materials.close(&key, shared); }
                saved.materials.persist();
                cx.notify();
            } else {
                self.capture_material_positions(cx);
                let selected = self.chat_material_pane()
                    && self.materials.tabs.chat.as_ref().is_some_and(|item| keys.contains(item));
                for key in keys { self.materials.close(&key, shared); }
                if selected { self.return_to_sidebar_conversation(cx); }
                self.schedule_material_save(cx);
                cx.notify();
            }
            return;
        }
        if let Some(saved) = workspace.as_deref().and_then(|id| self.workspaces.saved.get(id)) {
            if matches!(&item, Material::Tex { path } | Material::File { path } if saved.source.material_dirty(path)) {
                self.navigate_workspace(workspace, move |this, window, cx| {
                    this.close_material(item, window, cx);
                }, window, cx);
                return;
            }
            self.set_material_rows(workspace.as_deref(), [item.clone()], true);
            let saved = self.workspaces.saved.get_mut(workspace.as_deref().unwrap()).unwrap();
            saved.materials.close(&item, shared);
            saved.materials.persist();
            cx.notify();
        } else {
            self.close_material(item, window, cx);
        }
    }

    pub(super) fn load_background_materials(&self, id: &str) -> Materials {
        let path = self.appearance.settings_path().map(|path| path.with_extension("state.toml"));
        let tabs = path.as_deref().and_then(|path| settings_file::read(path).ok())
            .and_then(|state| state.get(STATE_KEY)?.get(id)?.clone().try_into::<Tabs>().ok())
            .unwrap_or_default();
        Materials { key: Some(id.to_owned()), path, saved: tabs.clone(), tabs, ..Materials::default() }
    }

    pub(super) fn select_sidebar_thread(&mut self, session: String, _window: &mut Window, cx: &mut Context<Self>) {
        self.select_thread(session, cx);
        self.return_to_sidebar_conversation(cx);
    }

    pub(super) fn return_to_sidebar_conversation(&mut self, cx: &mut Context<Self>) {
        self.capture_material_positions(cx);
        self.leave_tex_screen();
        self.materials.tabs.chat = None;
        self.materials.narrow_chat = false;
        self.close_right_pane(cx);
    }

    fn tex_card_target(&self, path: &str) -> Option<(String, Option<String>)> {
        if let Some(entry) = self.manuscript_entries().find(|entry| entry.tex == path) {
            return Some((entry.deck.clone(), None));
        }
        let source = Path::new(path);
        self.cards.iter().find(|card| {
            Path::new(&card.path).parent() == source.parent()
                && matches!(source.file_name().and_then(|name| name.to_str()), Some("statement.tex" | "proof.tex"))
        }).map(|card| (self.deck.clone(), Some(card.id.clone())))
    }

    pub(super) fn document_cards_selected(&self) -> bool {
        !self.settings_open && matches!(self.right, RightPane::Read | RightPane::Card)
            && (self.materials.tex_cards.is_some() || self.materials.focused_card)
    }

    pub(super) fn document_view_selected(&self) -> bool {
        self.tex_screen() || self.document_cards_selected()
    }

    fn open_deck_material(&mut self, deck: String, cx: &mut Context<Self>) {
        let item = Material::Deck { deck: deck.clone() };
        let title = document_title(&self.tabs, &deck).map(plain_document_title)
            .or_else(|| self.materials.tab(&item).map(|tab| tab.title.clone()))
            .unwrap_or_else(|| item.name().to_owned());
        self.open_titled_deck_material(deck, title, cx);
    }

    pub(super) fn open_sidebar_document(&mut self, deck: String, title: String, cx: &mut Context<Self>) {
        let deck = crate::wire_deck(&deck).to_owned();
        self.sidebar.closed_threads.remove(&self.active);
        self.open_titled_deck_material(deck.clone(), title, cx);
        self.assign_material_to_thread(&Material::Deck { deck }, cx);
    }

    fn open_titled_deck_material(&mut self, deck: String, title: String, cx: &mut Context<Self>) {
        self.capture_material_positions(cx);
        self.material_navigation_changed();
        let item = Material::Deck { deck: deck.clone() };
        self.reopen_material_row(&item);
        self.materials.open(item.clone(), &self.active, title);
        self.materials.tabs.chat = Some(item);
        self.materials.tabs.pdf = None;
        self.materials.tabs.editing = false;
        self.materials.narrow_chat = true;
        self.materials.narrow_tex = false;
        self.materials.focused_card = true;
        self.set_paper_pdf(false, cx);
        self.open_paper_target(deck, None, false, cx);
        self.read_list.scroll_to(gpui_kit::ListOffset { item_ix: 0, offset_in_item: px(0.) });
        self.schedule_material_save(cx);
    }

    pub(super) fn open_workspace_sidebar_material(
        &mut self, workspace: Option<String>, session: String, item: Material, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let manuscript = match &item {
            Material::Tex { path } => Some(path.clone()),
            _ => None,
        };
        let thread = (!session.is_empty()).then(|| session.clone());
        self.navigate_workspace_with_manuscript(workspace, manuscript, thread, move |this, window, cx| {
            if !session.is_empty() && this.active != session {
                this.select_thread(session, cx);
            }
            this.sidebar.mobile_open = false;
            this.settings_open = false;
            this.open_sidebar_material(item, window, cx);
        }, window, cx);
    }

    pub(super) fn open_sidebar_material(&mut self, item: Material, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_tex_screen();
        let card = matches!(item, Material::Card { .. });
        match item {
            Material::File { path } => self.open_workspace_source(path, None, window, cx),
            Material::Pdf { path } => {
                if relative_path(&path).is_some() {
                    self.open_pdf(path, Some(window), cx);
                    self.source.view = crate::source::SourceView::Editor;
                }
            }
            item => self.activate_material(item, window, cx),
        }
        if card {
            self.materials.focused_card = true;
            self.materials.tabs.pdf = None;
            self.materials.narrow_tex = false;
        }
    }

    pub(super) fn tex_card_path(&self) -> Option<&str> {
        (!self.settings_open && matches!(self.right, RightPane::Read | RightPane::Card))
            .then_some(self.materials.tex_cards.as_deref()).flatten()
    }

    fn show_tex_cards(&mut self, path: String, cx: &mut Context<Self>) {
        let Some((deck, card)) = self.tex_card_target(&path) else { return };
        self.capture_material_positions(cx);
        self.material_navigation_changed();
        self.leave_tex_screen();
        self.materials.narrow_chat = true;
        self.open_paper_target(deck, card, false, cx);
        self.materials.tex_cards = Some(path);
    }

    pub(super) fn render_tex_header(&self, path: &str, cx: &Context<Self>) -> gpui_kit::Stateful<Div> {
        self.render_document_header(Material::tex(path), Some(path.to_owned()), false, false, cx)
    }

    pub(super) fn render_manuscript_source_controls(&self, cx: &Context<Self>) -> Option<gpui_kit::Stateful<Div>> {
        let item = Material::tex(self.source.active_path()?);
        Some(self.render_document_header(item, None, false, true, cx))
    }

    fn render_document_header(
        &self, item: Material, toggle_path: Option<String>, cards: bool, compact: bool, cx: &Context<Self>,
    ) -> gpui_kit::Stateful<Div> {
        let name = if compact {
            item.name().to_owned()
        } else {
            self.materials.tab(&item).map_or_else(|| item.name().to_owned(), |tab| tab.title.clone())
        };
        let (icon, label) = if cards {
            (Symbol::FilePenLine, tr!("paper-tex-edit"))
        } else {
            (Symbol::Copy, tr!("material-card-view"))
        };
        let mapped = (!cards && self.protocol >= fuzukue_proto::TEX_EDITOR_PROTOCOL)
            .then(|| self.tex_card_destination(cx)).flatten().cloned();
        let use_legacy_toggle = cards || self.protocol < fuzukue_proto::TEX_EDITOR_PROTOCOL;
        h_flex().id(if compact { "manuscript-source-controls" } else { "source-pane-header" })
            .min_w_0().gap_1()
            .when(compact, |header| header.flex_1().occlude())
            .when(!compact, |header| header.h_8().flex_none().px_3()
                .border_b_1().border_color(cx.theme().sidebar_border))
            .child(if matches!(&item, Material::Tex { .. }) {
                self.file_header_name(item.location(), "tex-document-name", name)
            } else {
                div().id("tex-document-name").min_w_0().truncate().child(name)
            }.flex_1().when(!compact, |name| name.text_sm().font_semibold()))
            .when(self.source.material_dirty(item.location()), |header| header.child(crate::source::editing::dirty_dot(cx)))
            .children((!cards && self.protocol >= fuzukue_proto::TEX_EDITOR_PROTOCOL).then(|| {
                Button::new("tex-save").ghost().xsmall().label(tr!("editor-save"))
                    .when(compact, |button| button.compact().flex_none())
                    .disabled(!self.source.material_dirty(item.location()) || self.source.save_in_progress())
                    .on_click(cx.listener(|this, _, _, cx| this.save_source(false, cx)))
            }))
            .children((!cards && self.protocol >= fuzukue_proto::TEX_EDITOR_PROTOCOL && self.resolved_tex_pdf().is_some()).then(|| {
                crate::sidebar::row_button("tex-forward-search", Symbol::FileText, tr!("tex-editor-show-in-pdf"))
                    .when(compact, |button| button.size(px(26.)))
                    .on_click(cx.listener(|this, _, _, cx| this.sync_tex_forward(cx)))
            }))
            .children(mapped.map(|link| {
                let title = if link.title.is_empty() { link.card.clone() } else { link.title.clone() };
                Button::new("tex-card-at-cursor").ghost().xsmall().icon(Symbol::Copy.icon())
                    .when(!compact, |button| button.label(title.clone()))
                    .when(compact, |button| button.compact().flex_none())
                    .tooltip(tr!("tex-editor-card", title = title))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_card_material(link.deck.clone(), link.card.clone(), false, None, cx);
                    }))
            }))
            .children(toggle_path.filter(|_| use_legacy_toggle).map(|path| {
                crate::sidebar::row_button("tex-card-toggle", icon, label)
                    .disabled(!cards && self.tex_card_target(&path).is_none())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if cards {
                            this.activate_material(Material::tex(&path), window, cx);
                        } else {
                            this.show_tex_cards(path.clone(), cx);
                        }
                    }))
            }))
            .when(matches!(&item, Material::Tex { .. }), |header| {
                header.child(self.file_header_menu(item.location(), cx))
            })
            .child(crate::sidebar::row_button("tex-document-close", Symbol::X, tr!("editor-close-tab"))
                .when(compact, |button| button.size(px(26.)))
                .on_click(cx.listener(move |this, _, window, cx| this.close_material(item.clone(), window, cx))))
    }

    pub(super) fn render_document_card_pane(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let header = if let Some(path) = self.tex_card_path() {
            Some(self.render_document_header(Material::tex(path), Some(path.into()), true, false, cx))
        } else if self.document_cards_selected() {
            self.materials.tabs.chat.clone().map(|item| {
                let path = match &item {
                    Material::Card { deck, id } if deck == &self.deck => {
                        self.cards.iter().find(|card| &card.id == id).and_then(|card| {
                            card.files.iter().any(|file| file == "statement.tex")
                                .then(|| Path::new(&card.path).with_file_name("statement.tex").to_string_lossy().into_owned())
                        }).or_else(|| {
                            if self.protocol >= fuzukue_proto::TEX_EDITOR_PROTOCOL { return None; }
                            self.manuscript_entries().filter(|entry| &entry.deck == deck)
                                .find(|entry| Some(entry.pdf.as_str()) == self.tex_pdf_path())
                                .map(|entry| entry.tex.clone())
                        })
                    }
                    _ => None,
                };
                self.render_document_header(item, path, true, false, cx)
            })
        } else {
            None
        };
        v_flex().size_full().min_w_0().min_h_0()
            .children(header)
            .child(div().flex_1().min_h_0().min_w_0().child(if self.right == RightPane::Card {
                self.render_card_detail(window, cx).into_any_element()
            } else {
                self.render_read_pane(window, cx).into_any_element()
            }))
    }

    pub(super) fn mark_workspace_material(&mut self, item: &Material, cx: &mut Context<Self>) {
        if let Some(tab) = self.materials.tab_mut(item) {
            tab.workspace = true;
            tab.thread.clear();
            self.schedule_material_save(cx);
        }
    }

    pub(super) fn tex_build_entry(&self) -> Option<(String, String)> {
        let path = self.materials.tabs.tex.as_ref()?.location();
        let entry = self.manuscript_entries().find(|entry| entry.tex == path)?;
        let root = Path::new(&entry.tex).strip_prefix(Path::new(&entry.deck)).ok()?.to_str()?;
        Some((entry.deck.clone(), root.into()))
    }

    pub(super) fn narrow_tex_preview(&mut self, cx: &mut Context<Self>) {
        self.materials.narrow_tex = !self.materials.narrow_tex;
        cx.notify();
    }

    pub(super) fn draft_card_material(
        &mut self, target: &crate::CommentTarget, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let title = self.cards.iter().find(|card| card.id == target.card)
            .map(|card| card.title.trim()).filter(|title| !title.is_empty())
            .unwrap_or(&target.card);
        let mut location = title.to_owned();
        let pdf = self.material_pdf_origin().cloned();
        if let Some(origin) = &pdf {
            if let Some(page) = origin.page.or(origin.position.map(|position| position.page)) {
                location.push('\n');
                location.push_str(&pdf_quote_location(&origin.path, page));
            }
        }
        if let Some(quote) = target.quote.as_deref() {
            let anchor = CardQuoteAnchor {
                deck: self.deck.clone(),
                card: target.card.clone(),
                proof: target.proof,
                source: target.source.clone(),
                pdf,
            };
            self.insert_material_quote(&location, quote, Some(anchor), window, cx);
        }
    }

    pub(super) fn draft_material_quote(&mut self, location: &str, quote: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.insert_material_quote(location, quote, None, window, cx);
    }

    fn insert_material_quote(
        &mut self,
        location: &str,
        quote: &str,
        anchor: Option<CardQuoteAnchor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::composing(&self.input, window, cx) {
            return;
        }
        if self.tex_screen() {
            self.switch_material_screen(false, window, cx);
        }
        self.materials.narrow_chat = false;
        self.comment_popup = None;
        self.restore_composer_draft(window, cx);
        let draft = self.input.read(cx).value();
        let end = draft.encode_utf16().count();
        let mut addition = String::new();
        if !draft.trim().is_empty() {
            addition.push_str("\n\n");
        }
        let block_start = addition.len();
        addition.push_str(location);
        addition.push('\n');
        for line in quote.trim().lines() {
            addition.push_str("> ");
            addition.push_str(line);
            addition.push('\n');
        }
        addition.push('\n');
        self.input.update(cx, |input, cx| {
            input.replace_text_in_range(Some(end..end), &addition, window, cx);
        });
        let card_quote = anchor.map(|anchor| (addition[block_start..].trim_end().to_owned(), anchor));
        self.record_composer_content(card_quote, cx);
        self.input.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}
