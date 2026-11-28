use std::{path::{Component, Path, PathBuf}, time::Duration};

use gpui_kit::base::{Disableable as _, StyledExt as _};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, h_flex, v_flex,
    button::{Button, ButtonVariants},
    menu::{DropdownMenu as _, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit::{Context, Div, EntityInputHandler as _, Focusable as _, Task, Window, div, prelude::*, px};
use fuzukue_proto::{ClientMsg, PaperTexEntry};
use serde::{Deserialize, Serialize};

use crate::{RightPane, Workbench, icons::Symbol, settings_file};

const STATE_KEY: &str = "material_tabs_v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum Material {
    Pdf { path: String },
    Card { deck: String, id: String },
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

    fn name(&self) -> &str {
        match self {
            Self::Card { id, .. } => id,
            Self::Pdf { path } | Self::Tex { path } | Self::File { path } => Path::new(path)
                .file_name().and_then(|name| name.to_str()).unwrap_or(path),
        }
    }

    fn location(&self) -> &str {
        match self {
            Self::Card { deck, .. } => if deck.is_empty() { "." } else { deck },
            Self::Pdf { path } | Self::Tex { path } | Self::File { path } => path,
        }
    }

    fn icon(&self) -> Symbol {
        match self {
            Self::Pdf { .. } => Symbol::FileText,
            Self::Card { .. } => Symbol::BookOpen,
            Self::Tex { .. } | Self::File { .. } => Symbol::FilePenLine,
        }
    }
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
    navigation: u64,
    chat_focus: Option<gpui_kit::WeakFocusHandle>,
}

impl Materials {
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
            return tab;
        }
        let mut tab = self.tabs.closed.iter().position(|tab| tab.item == item)
            .map(|index| self.tabs.closed.remove(index))
            .unwrap_or_else(|| Tab {
                item, thread: thread.into(), title, latest, proof: false, card_position: None,
                pdf_position: None, tex_line: None, from_pdf: None,
            });
        if !thread.is_empty() {
            tab.thread = thread.into();
        }
        tab.latest = latest;
        self.tabs.open.push(tab);
        self.tabs.open.last_mut().unwrap()
    }

    fn opened_sequence(&self) -> u64 {
        self.tabs.open.iter().chain(&self.tabs.closed).map(|tab| tab.latest).max().unwrap_or(0)
    }

    fn close(&mut self, item: &Material) {
        let Some(index) = self.tabs.open.iter().position(|tab| &tab.item == item) else { return };
        self.tabs.closed.push(self.tabs.open.remove(index));
        if self.tabs.closed.len() > 24 {
            self.tabs.closed.remove(0);
        }
        if self.tabs.chat.as_ref() == Some(item) {
            self.tabs.chat = self.tabs.open.iter()
                .filter(|tab| !matches!(tab.item, Material::Tex { .. })).max_by_key(|tab| tab.latest)
                .map(|tab| tab.item.clone());
        }
        if self.tabs.pdf.as_ref() == Some(item) {
            self.tabs.pdf = self.tabs.open.iter()
                .filter(|tab| matches!(tab.item, Material::Pdf { .. })).max_by_key(|tab| tab.latest)
                .map(|tab| tab.item.clone());
        }
        if self.tabs.tex.as_ref() == Some(item) {
            self.tabs.tex = self.tabs.open.iter()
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

    pub(super) fn has_material_tabs(&self) -> bool {
        !self.materials.tabs.open.is_empty()
    }

    pub(super) fn leave_tex_screen(&mut self) {
        self.materials.tabs.editing = false;
    }

    pub(super) fn has_tex_material(&self) -> bool {
        self.materials.tabs.tex.is_some()
    }

    pub(super) fn chat_material_pane(&self) -> bool {
        match self.right {
            RightPane::Pdf | RightPane::Read | RightPane::Card => true,
            RightPane::Source => matches!(self.materials.tabs.chat.as_ref(),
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

    pub(super) fn material_pdf_visible(&self) -> bool {
        !self.settings_open && (self.right == RightPane::Pdf
            || (self.tex_screen() && self.materials.tabs.pdf.is_some()))
    }

    pub(super) fn material_pdf_loaded(&self, path: &str) -> bool {
        self.materials.tab(&Material::pdf(path)).is_some()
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
        for (path, line) in self.source.material_lines(cx) {
            if let Some(tab) = self.materials.tab_mut(&Material::tex(path)) {
                tab.tex_line = Some(line);
            }
        }
        self.schedule_material_save(cx);
    }

    pub(super) fn sync_materials(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.workspaces.active.clone() {
            if self.materials.key.as_ref() != Some(&key) {
                let path = self.appearance.settings_path().map(|path| path.with_extension("state.toml"));
                let tabs = path.as_deref().and_then(|path| settings_file::read(path).ok())
                    .and_then(|state| state.get(STATE_KEY)?.get(&key)?.clone().try_into::<Tabs>().ok());
                self.materials.key = Some(key);
                self.materials.path = path;
                if let Some(tabs) = tabs.filter(|_| self.materials.tabs.open.is_empty()) {
                    self.materials.saved = tabs.clone();
                    self.materials.tabs = tabs;
                    self.materials.restore = true;
                }
            }
        }
        if self.materials.restore && !self.receiving_backlog && self.threads_loaded {
            self.materials.restore = false;
            let thread = self.materials.tabs.active_thread.clone();
            if self.threads.iter().any(|entry| entry.id == thread && !entry.archived) {
                self.select_thread(thread, cx);
            }
            if self.materials.tabs.editing {
                self.switch_material_screen(true, window, cx);
            } else if let Some(item) = self.materials.tabs.chat.clone() {
                self.activate_material(item, window, cx);
            }
        }
        if !self.active.is_empty() {
            for tab in &mut self.materials.tabs.open {
                if tab.thread.is_empty() {
                    tab.thread.clone_from(&self.active);
                }
            }
        }
        if self.threads_loaded && !self.materials.restore {
            self.materials.tabs.active_thread.clone_from(&self.active);
        }
        if self.tex_screen() && !self.materials.tabs.tex_pdf_pinned {
            if let Some(Material::Tex { path }) = self.materials.tabs.tex.clone() {
                self.use_unique_tex_output(&path);
            }
        }
        if self.tex_screen() && self.pdf_path.as_deref() != self.tex_pdf_path() {
            if let Some(path) = self.tex_pdf_path().map(str::to_owned) {
                self.load_pdf(path, Some(window), cx);
            }
        }
        self.capture_material_positions(cx);
    }

    pub(super) fn tex_pdf_path(&self) -> Option<&str> {
        let Some(Material::Pdf { path }) = self.materials.tabs.pdf.as_ref() else { return None };
        Some(path)
    }

    pub(super) fn material_navigation_changed(&mut self) {
        self.materials.navigation = self.materials.navigation.wrapping_add(1);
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
            self.materials.tabs.chat = Some(item);
            self.materials.tabs.editing = false;
            self.materials.narrow_chat = true;
        }
        self.schedule_material_save(cx);
    }

    pub(super) fn remember_paper_pdf_material(&mut self, path: &str, cx: &mut Context<Self>) {
        let item = Material::pdf(path);
        if self.materials.tabs.chat.as_ref() == Some(&item) {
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
        self.materials.open(item.clone(), &self.active, item.name().into());
        if reveal {
            self.capture_material_positions(cx);
            self.material_navigation_changed();
            self.pending_paper_open = None;
            self.settings_open = false;
            self.materials.tabs.tex = Some(item);
            self.materials.tabs.editing = true;
            self.use_unique_tex_output(path);
            self.materials.narrow_tex = false;
        }
        self.schedule_material_save(cx);
    }

    pub(super) fn remember_source_material(&mut self, path: &str, reveal: bool, cx: &mut Context<Self>) {
        if relative_path(path).as_deref() != Some(path) {
            return;
        }
        let item = Material::File { path: path.into() };
        self.materials.open(item.clone(), &self.active, item.name().into());
        if reveal {
            self.material_navigation_changed();
            self.materials.tabs.chat = Some(item);
            self.materials.narrow_chat = true;
        }
        self.schedule_material_save(cx);
    }

    fn manuscript_entries(&self) -> impl Iterator<Item = &PaperTexEntry> {
        self.tabs.iter().flat_map(|tab| &tab.papers).flat_map(|paper| &paper.tex_entries)
    }

    fn use_unique_tex_output(&mut self, source: &str) {
        if !self.materials.tabs.tex_pdf_pinned {
            let paired = self.manuscript_entries().find(|entry| entry.tex == source).map(|entry| entry.pdf.clone());
            if let Some(pdf) = paired {
                self.materials.tabs.pdf = self.pdfs.contains(&pdf).then(|| Material::pdf(&pdf));
                if let Some(item) = self.materials.tabs.pdf.clone() {
                    if self.materials.tab(&item).is_none() {
                        self.materials.open(item.clone(), &self.active, item.name().into());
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
            self.materials.open(item.clone(), &self.active, item.name().into());
            self.materials.tabs.pdf = Some(item);
        }
    }

    pub(super) fn open_material_file(
        &mut self, path: String, lines: Option<std::ops::RangeInclusive<usize>>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let item = relative_path(&path).map(|path| {
            if is_pdf(&path) { Material::Pdf { path } }
            else if is_tex(&path) { Material::Tex { path } }
            else { Material::File { path } }
        });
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
        if !self.active.is_empty() && tab.thread != self.active {
            tab.thread.clone_from(&self.active);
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
            Material::File { path } => self.open_source_file(path, None, window, cx),
            Material::Tex { path } => {
                let line = self.materials.tab(&Material::tex(&path)).or_else(|| {
                    self.materials.tabs.closed.iter().find(|tab| tab.item == Material::tex(&path))
                }).and_then(|tab| tab.tex_line);
                let lines = (!self.source.has_open_path(&path)).then_some(line).flatten().map(|line| line..=line);
                self.open_source_file(path, lines, window, cx);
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
            if let Some(item) = self.materials.tabs.tex.clone() {
                self.activate_material(item, window, cx);
            }
            if let Some(Material::Pdf { path }) = self.materials.tabs.pdf.clone() {
                self.load_pdf(path, Some(window), cx);
            }
        } else {
            self.right = RightPane::None;
            if let Some(item) = self.materials.tabs.chat.clone() {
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
        let selected = self.materials.tabs.tex.as_ref() == Some(&item);
        self.materials.close(&item);
        if selected && self.materials.tabs.editing {
            self.switch_material_screen(true, window, cx);
        }
        self.schedule_material_save(cx);
    }

    fn close_material(&mut self, item: Material, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_material_positions(cx);
        if let Material::Tex { path } | Material::File { path } = &item {
            if self.source.material_dirty(path) {
                self.activate_material(item.clone(), window, cx);
            }
            if self.close_source_path(path, window, cx) {
                return;
            }
            self.close_source_material(path, window, cx);
            return;
        }
        let editing = self.tex_screen();
        let displayed = if editing { &self.materials.tabs.pdf } else { &self.materials.tabs.chat };
        let selected = displayed.as_ref() == Some(&item);
        self.material_navigation_changed();
        self.materials.close(&item);
        if selected {
            let next = if editing { &self.materials.tabs.pdf } else { &self.materials.tabs.chat };
            if let Some(next) = next.clone() {
                self.activate_material(next, window, cx);
            } else if !editing {
                self.close_right_pane(cx);
            }
        }
        if matches!(&item, Material::Pdf { path } if self.pdf_path.as_ref() == Some(path)) {
            if let Some((_, pdf)) = self.pdf.take() {
                pdf.update(cx, |pdf, cx| pdf.release(window, cx));
            }
            self.pdf_path = None;
            self.pdf_digest = None;
            self.pdf_request += 1;
        }
        self.schedule_material_save(cx);
        cx.notify();
    }

    fn material_owner<'a>(&'a self, tab: &'a Tab) -> &'a str {
        if self.threads.iter().any(|thread| thread.id == tab.thread && !thread.archived) {
            &tab.thread
        } else {
            &self.active
        }
    }

    fn material_label(&self, tab: &Tab) -> String {
        let duplicate = self.materials.tabs.open.iter().any(|other| {
            other.item != tab.item && (other.title == tab.title || other.item.name() == tab.item.name())
        });
        if !duplicate {
            return tab.title.clone();
        }
        let location = match &tab.item {
            Material::Card { .. } => tab.item.location(),
            Material::Pdf { path } | Material::Tex { path } | Material::File { path } => {
                path.rsplit_once('/').map_or(".", |(dir, _)| dir)
            }
        };
        format!("{} · {location}", tab.title)
    }

    pub(super) fn render_material_tabs(&self, thread: &str, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        v_flex().gap_0p5().ml_4()
            .children(self.materials.tabs.open.iter().enumerate()
                .filter(|(_, tab)| self.material_owner(tab) == thread)
                .map(|(index, tab)| {
                    let editing = self.tex_screen();
                    let selected = if editing {
                        [&self.materials.tabs.tex, &self.materials.tabs.pdf].into_iter().any(|selected| selected.as_ref() == Some(&tab.item))
                    } else {
                        self.materials.tabs.chat.as_ref() == Some(&tab.item)
                            && matches!(self.right, RightPane::Pdf | RightPane::Read | RightPane::Card | RightPane::Source)
                    };
                    let dirty = matches!(&tab.item, Material::Tex { path } | Material::File { path } if self.source.material_dirty(path));
                    let session = thread.to_owned();
                    let item = tab.item.clone();
                    let close = item.clone();
                    let label = self.material_label(tab);
                    let tip = format!("{} · {}", tab.title, tab.item.location());
                    h_flex().id(format!("material-tab-{index}")).min_w_0().mr_2().rounded_sm()
                        .when(selected, |row| row.bg(theme.accent))
                        .child(h_flex().id(format!("material-open-{index}")).flex_1().min_w_0().p_1().gap_1()
                            .cursor_pointer().text_xs().hover(|row| row.bg(theme.accent))
                            .aria_label(label.clone())
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .child(tab.item.icon().tinted(if selected { theme.link } else { theme.muted_foreground }).flex_none())
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .when(dirty, |row| row.child(crate::source::editing::dirty_dot(cx)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.active != session {
                                    this.select_thread(session.clone(), cx);
                                }
                                this.sidebar.mobile_open = false;
                                this.activate_material(item.clone(), window, cx);
                            })))
                        .child(Button::new(format!("material-close-{index}")).ghost().xsmall().icon(Symbol::X.icon())
                            .accessibility_label(tr!("editor-close-tab")).tooltip(tr!("editor-close-tab"))
                            .on_click(cx.listener(move |this, _, window, cx| this.close_material(close.clone(), window, cx))))
                }))
    }

    pub(super) fn render_material_modes(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let narrow = split_hidden(window);
        let title = sidebar_hidden(window).then(|| self.threads.iter().find(|thread| thread.id == self.active))
            .flatten().map(|thread| crate::thread_title(thread).to_owned());
        let editing = self.tex_screen();
        let dual = editing || self.chat_material_pane();
        let single = self.materials.narrow_chat;
        let theme = cx.theme().clone();
        let entity = cx.weak_entity();
        let open: Vec<_> = self.materials.tabs.open.iter().map(|tab| {
            (tab.item.clone(), self.material_label(tab))
        }).collect();
        let closed: Vec<_> = self.materials.tabs.closed.iter().rev().map(|tab| {
            (tab.item.clone(), self.material_label(tab))
        }).collect();
        let current_source = self.materials.tabs.tex.as_ref().map(Material::location);
        let current_entry = self.manuscript_entries().find(|entry| Some(entry.tex.as_str()) == current_source);
        let entry_deck = current_entry.map_or(self.deck.as_str(), |entry| entry.deck.as_str());
        let mut seen = std::collections::BTreeSet::new();
        let entries: Vec<_> = self.manuscript_entries().filter(|entry| entry.deck == entry_deck
            && seen.insert(&entry.tex)).map(|entry| entry.tex.clone()).collect();
        h_flex().flex_1().min_w_0().h_full().gap_1().px_2().overflow_hidden().text_color(theme.foreground)
            .children(sidebar_hidden(window).then(|| {
                Button::new("sidebar-mobile-toggle").ghost().xsmall().icon(Symbol::PanelsTopLeft.icon())
                    .tooltip(tr!("sidebar-navigation")).accessibility_label(tr!("sidebar-navigation"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar.mobile_open = !this.sidebar.mobile_open;
                        cx.notify();
                    }))
            }))
            .child(crate::pill("material-chat-screen", if editing || (narrow && single && dual) {
                tr!("material-chat-return")
            } else {
                tr!("material-chat")
            }, !editing, cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if editing {
                        this.switch_material_screen(false, window, cx);
                    } else if single {
                        this.materials.narrow_chat = false;
                        cx.notify();
                    }
                })))
            .child(crate::pill("material-tex-screen", tr!("material-tex-pdf"), editing, cx)
                .on_click(cx.listener(move |this, _, window, cx| this.switch_material_screen(true, window, cx))))
            .when(editing && !entries.is_empty(), |bar| {
                let picker = cx.weak_entity();
                bar.child(Button::new("manuscript-entries").ghost().xsmall()
                    .label(tr!("material-tex-entry"))
                    .dropdown_menu(move |mut menu, _, _| {
                        for source in &entries {
                            let source = source.clone();
                            let picker = picker.clone();
                            menu = menu.item(PopupMenuItem::new(source.clone()).on_click(move |_, window, cx| {
                                let _ = picker.update(cx, |this, cx| {
                                    this.materials.tabs.tex_pdf_pinned = false;
                                    this.open_source_file(source.clone(), None, window, cx);
                                });
                            }));
                        }
                        menu
                    }))
                    .children(current_entry.and_then(|entry| {
                        let deck = entry.deck.clone();
                        let root = Path::new(&entry.tex).strip_prefix(Path::new(&deck)).ok()?.to_str()?.to_owned();
                        Some(Button::new("build-manuscript-entry").ghost().xsmall()
                            .label(tr!("paper-build-pdf"))
                            .disabled(self.paper_jobs.contains_key(&(deck.clone(), None)))
                            .on_click(cx.listener(move |this, _, _, _| {
                                let _ = this.out.send(ClientMsg::BuildPaper { deck: deck.clone(), entry: Some(root.clone()) });
                            })))
                    }))
            })
            .when(narrow && dual && (editing || !single), |bar| bar.child(
                crate::pill("material-narrow-pane", if editing {
                    if self.materials.narrow_tex { tr!("material-tex") } else { tr!("material-pdf") }
                } else { tr!("material-document") }, false, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.material_navigation_changed();
                    if editing { this.materials.narrow_tex = !this.materials.narrow_tex; }
                    else { this.materials.narrow_chat = !this.materials.narrow_chat; }
                    cx.notify();
                }))
            ))
            .child(div().flex_1().min_w_0().truncate().text_xs().font_semibold()
                .children(title.map(|title| div().id("thread-header-title").truncate().child(title))))
            .child(Button::new("materials-menu").ghost().xsmall().label(tr!("material-documents"))
                .dropdown_menu(move |mut menu, _, _| {
                    for (item, label) in &open {
                        let (item, entity) = (item.clone(), entity.clone());
                        menu = menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                            let _ = entity.update(cx, |this, cx| this.activate_material(item.clone(), window, cx));
                        }));
                    }
                    if !open.is_empty() {
                        menu = menu.separator();
                        for (item, label) in &open {
                            let (item, entity) = (item.clone(), entity.clone());
                            menu = menu.item(PopupMenuItem::new(tr!("material-close", title = label.clone()))
                                .on_click(move |_, window, cx| {
                                    let _ = entity.update(cx, |this, cx| this.close_material(item.clone(), window, cx));
                                }));
                        }
                        if !closed.is_empty() { menu = menu.separator(); }
                    }
                    for (item, label) in &closed {
                        let (item, entity) = (item.clone(), entity.clone());
                        menu = menu.item(PopupMenuItem::new(tr!("material-reopen", title = label.clone()))
                            .on_click(move |_, window, cx| {
                                let _ = entity.update(cx, |this, cx| this.activate_material(item.clone(), window, cx));
                            }));
                    }
                    if !closed.is_empty() || !open.is_empty() { menu = menu.separator(); }
                    let entity = entity.clone();
                    menu.item(PopupMenuItem::new(tr!("material-browse")).on_click(move |_, window, cx| {
                        let _ = entity.update(cx, |this, cx| this.open_file_browser(window, cx));
                    }))
                }))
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
