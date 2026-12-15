use std::{collections::VecDeque, ops::RangeInclusive, path::Path, rc::Rc, sync::Arc, time::Duration};

pub(super) mod card;
pub(super) mod editing;
mod lean;
mod lsp;
mod workspace_image;
mod yulang;

use workspace_image::WorkspaceImage;

use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{
        EditorState, GoToDefinition, GutterDecorationCollection, InputEvent, RangeDecoration, RangeDecorationCollection,
        RangeDecorationStyle, RopeExt as _, ShowCompletions,
    },
    scroll::ScrollableElement as _,
    v_flex, ActiveTheme as _, Sizable as _, WindowExt as _,
};
use gpui_kit::base::Disableable as _;
use gpui_kit::{
    div, prelude::*, px, Context, Entity, Focusable as _, MouseButton,
    RenderImage, SharedString, Subscription, Task, Window,
};
use fuzukue_proto::{ClientMsg, LspStatus, SourceEdit, SourceRange, SourceSaveOutcome, EDITOR_PROTOCOL, LSP_PROTOCOL};
use fuzukue_view::{
    source_file::{self, Kind, PreviewError},
    source_language_with_text,
};
use sha2::{Digest, Sha256};

use super::{icons::Symbol, RightPane, Workbench};
use crate::source_outline::{self, OutlineEntry};

#[derive(Default)]
pub(super) struct SourcePane {
    tabs: Vec<SourceTab>,
    parked: VecDeque<SourceTab>,
    active: Option<u64>,
    next_id: u64,
    outline_open: bool,
    pub(super) view: SourceView,
    lsp_requests: Rc<lsp::Requests>,
    pub(super) tex: crate::tex_editor::TexEditor,
}

struct SourceTab {
    id: u64,
    path: String,
    touched: std::time::Instant,
    _load: Option<Task<()>>,
    load_lines: Option<RangeInclusive<usize>>,
    _watch: Task<()>,
    refresh: Option<Task<()>>,
    focus_on_load: Option<(u64, bool)>,
    error: Option<PreviewError>,
    document: Option<SourceDocument>,
    image: Option<WorkspaceImage>,
    closing: bool,
    return_to_library: bool,
    peek_only: bool,
    lsp_location: Option<lsp_types::Position>,
    reading: Option<lean::Reading>,
    reading_line: Option<usize>,
    center: Option<SourceCenter>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SourceView {
    #[default]
    Legacy,
    Editor,
    Peek,
}

enum SourceOpen {
    Editor,
    Peek,
    Focus { at_line: bool },
    Manuscript,
    SyncedTex(SourceCenter),
    Preview,
    IncomingTexSource,
    Background,
}

#[derive(Clone, Copy)]
pub(super) enum SourceCenter {
    MappedByte(usize),
    SyncTexLine(usize),
}

enum SourcePreview {
    Text(String, &'static str, Vec<OutlineEntry>),
    Image(Arc<RenderImage>),
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

fn prepare_preview(path: &str, bytes: Vec<u8>) -> Result<SourcePreview, PreviewError> {
    match source_file::classify(&bytes)? {
        Kind::Text => {
            let text = String::from_utf8(bytes).map_err(|_| PreviewError::Unsupported)?;
            let language = source_language_with_text(path, &text);
            let outline = source_outline::extract(language, &text);
            Ok(SourcePreview::Text(text, language, outline))
        }
        Kind::Image(format) => {
            let decoded = source_file::decode_image(&bytes, format)?;
            Ok(SourcePreview::Image(crate::image_render::from_rgba(
                decoded.into_rgba8(),
            )))
        }
    }
}

struct SourceDocument {
    editor: Entity<EditorState>,
    _subscription: Subscription,
    _observe: Subscription,
    base: String,
    language: &'static str,
    focus: Option<(SourceRange, String)>,
    outline: Vec<OutlineEntry>,
    outline_task: Option<Task<()>>,
    line_mark: Option<RangeDecorationCollection>,
    dirty: bool,
    edited: bool,
    pending: Option<u64>,
    conflict: Option<Conflict>,
    message: Option<String>,
    lsp: Rc<lsp::Remote>,
    lsp_status: LspStatus,
    lsp_diagnostics: Vec<serde_json::Value>,
    lsp_gutter: Option<GutterDecorationCollection>,
}

struct Conflict {
    latest: String,
    draft: String,
    diff: Option<String>,
}

impl SourcePane {
    pub(crate) fn math_buffers(&self, cx: &gpui_kit::App) -> std::collections::HashMap<String, String> {
        self.tabs.iter().chain(&self.parked)
            .filter(|tab| crate::tex_editor::is_tex_input(&tab.path))
            .filter_map(|tab| Some((tab.path.clone(), tab.document.as_ref()?.local_file(cx))))
            .collect()
    }

    pub(super) fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn tab_mut(&mut self, id: u64) -> Option<&mut SourceTab> {
        self.tabs.iter_mut().chain(&mut self.parked).find(|tab| tab.id == id)
    }

    fn document_mut(&mut self, id: u64) -> Option<&mut SourceDocument> {
        self.tab_mut(id)?.document.as_mut()
    }

    fn clean_tex_tabs(&self) -> impl Iterator<Item = &SourceTab> {
        self.tabs.iter().chain(&self.parked).filter(|tab| {
            crate::tex_editor::is_tex_input(&tab.path)
                && tab.document.as_ref().is_some_and(|doc| !doc.dirty && doc.pending.is_none())
        })
    }

    fn evict_cached_tex(&mut self, id: u64) {
        let tab = self.parked.iter().position(|tab| tab.id == id).and_then(|index| self.parked.remove(index))
            .or_else(|| self.tabs.iter().position(|tab| tab.id == id).map(|index| self.tabs.remove(index)));
        if self.active == Some(id) {
            self.active = None;
        }
        if let Some(doc) = tab.and_then(|tab| tab.document) {
            doc.lsp.close();
        }
    }

    fn active_tab(&self) -> Option<&SourceTab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.active)
    }

    pub(super) fn active_id(&self) -> Option<u64> {
        self.active
    }

    pub(super) fn active_editor(&self) -> Option<&Entity<EditorState>> {
        Some(&self.active_tab()?.document.as_ref()?.editor)
    }

    #[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
    pub(super) fn caret_for_test(&self, cx: &gpui_kit::App) -> Option<(u32, gpui_kit::Pixels)> {
        let editor = self.active_tab()?.document.as_ref()?.editor.read(cx);
        Some((editor.cursor_position().line, editor.scroll_offset().x))
    }

    pub(super) fn has_unsaved(&self) -> bool {
        self.tabs.iter().chain(&self.parked)
            .filter_map(|tab| tab.document.as_ref())
            .any(|doc| doc.dirty || doc.pending.is_some())
    }

    pub(super) fn save_in_progress(&self) -> bool {
        self.tabs.iter().any(|tab| tab.document.as_ref().is_some_and(|doc| doc.pending.is_some()))
    }

    pub(super) fn material_lines<'a>(&'a self, cx: &'a gpui_kit::App) -> impl Iterator<Item = (&'a str, usize)> + 'a {
        self.tabs.iter().filter_map(move |tab| {
            if !crate::tex_editor::is_tex_input(&tab.path) { return None; }
            let document = tab.document.as_ref()?;
            let editor = document.editor.read(cx);
            let first = document.focus.as_ref().map_or(0, |(range, _)| {
                document.base.as_bytes()[..range.start].iter().filter(|byte| **byte == b'\n').count()
            });
            Some((tab.path.as_str(), first + editor.cursor_position().line as usize + 1))
        })
    }

    pub(super) fn material_dirty(&self, path: &str) -> bool {
        self.tabs.iter().any(|tab| tab.path == path && tab.document.as_ref().is_some_and(|doc| doc.dirty))
    }

    pub(super) fn center_line(&self, cx: &gpui_kit::App) -> Option<(String, usize, gpui_kit::base::input::Rope)> {
        let tab = self.active_tab()?;
        let doc = tab.document.as_ref()?;
        let editor = doc.editor.read(cx);
        let line = editor.viewport_center_line()?;
        if doc.dirty || doc.focus.is_some() {
            let base = gpui_kit::base::input::Rope::from(doc.base.as_str());
            let first = doc.focus.as_ref().map_or(0, |(range, _)| base.offset_to_point(range.start).row);
            let saved = doc.visible_base();
            let line = if doc.dirty {
                corresponding_line(&editor.text().to_string(), saved, line)
            } else {
                line
            };
            Some((tab.path.clone(), first + line, base))
        } else {
            Some((tab.path.clone(), line, editor.text().clone()))
        }
    }

    pub(super) fn active_path(&self) -> Option<&str> {
        self.active_tab().map(|tab| tab.path.as_str())
    }

    pub(super) fn has_active_image(&self) -> bool {
        self.active_tab().is_some_and(|tab| tab.image.is_some())
    }

    pub(super) fn has_open_path(&self, path: &str) -> bool {
        self.tabs.iter().any(|tab| tab.path == path)
    }

    pub(super) fn has_cached_path(&self, path: &str) -> bool {
        self.has_open_path(path) || self.parked.iter().any(|tab| tab.path == path)
    }

    fn stop_lsp(&self) {
        self.lsp_requests.clear();
        for doc in self.tabs.iter().chain(&self.parked).filter_map(|tab| tab.document.as_ref()) {
            doc.lsp.offline();
        }
    }

    pub(super) fn clear(&mut self, window: &mut Window) {
        self.stop_lsp();
        for tab in self.tabs.drain(..) {
            if let Some(image) = tab.image {
                let _ = window.drop_image(image.render);
            }
        }
        self.view = SourceView::Legacy;
        self.active = None;
        self.tex = Default::default();
    }
}

impl SourceDocument {
    fn edit(&self, path: &str, cx: &gpui_kit::App) -> SourceEdit {
        let (base, range, text) = if let Some(conflict) = &self.conflict {
            (&conflict.latest, None, conflict.draft.clone())
        } else {
            (
                &self.base,
                self.focus.as_ref().map(|(range, _)| *range),
                self.editor.read(cx).text().to_string(),
            )
        };
        SourceEdit {
            path: path.into(),
            base_hash: format!("{:x}", Sha256::digest(base)),
            range,
            text,
        }
    }

    fn local_file(&self, cx: &gpui_kit::App) -> String {
        let text = self.editor.read(cx).text().to_string();
        let Some((range, _)) = &self.focus else {
            return text;
        };
        let mut draft = self.base.clone();
        draft.replace_range(range.start..range.end, &text);
        draft
    }

    fn visible_base(&self) -> &str {
        match &self.focus {
            Some((range, _)) => &self.base[range.start..range.end],
            None => &self.base,
        }
    }
}

// TeX source stays literal in the line-numbered editor; manuscript cards
// and other editors retain their own math rendering.
fn source_supports_math(language: &str) -> bool {
    language == "markdown"
}

impl Workbench {
    pub(super) fn refresh_source_math(&self, path: &str, cx: &mut Context<Self>) {
        let doc = self.source.tabs.iter().chain(&self.source.parked)
            .find(|tab| tab.path == path).and_then(|tab| tab.document.as_ref());
        let Some(doc) = doc.filter(|doc| source_supports_math(doc.language)) else { return };
        let document = doc.local_file(cx);
        let prefix = doc.focus.as_ref().map_or("", |(range, _)| &document[..range.start]);
        self.install_editor_math(&doc.editor, doc.language, path, &document, prefix, false, cx);
    }

    pub(super) fn release_source_peek(&mut self, except: Option<&str>, window: &mut Window) {
        let active = &mut self.source.active;
        for tab in self.source.tabs.extract_if(.., |tab| tab.peek_only && Some(tab.path.as_str()) != except) {
            if *active == Some(tab.id) {
                *active = None;
            }
            if let Some(doc) = tab.document {
                doc.lsp.close();
            }
            if let Some(image) = tab.image {
                let _ = window.drop_image(image.render);
            }
        }
    }

    pub(super) fn open_memo_file(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.open_source_file(path, None, window, cx);
        if let Some(tab) = self.source.active.and_then(|id| self.source.tab_mut(id)) {
            tab.return_to_library = true;
        }
    }

    pub(super) fn open_source_file(
        &mut self,
        path: String,
        lines: Option<RangeInclusive<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = SourceOpen::Focus { at_line: lines.is_some() };
        self.load_source_file(path, lines, mode, window, cx);
    }

    pub(super) fn open_synced_tex(
        &mut self,
        path: String,
        center: SourceCenter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = crate::materials::relative_path(&path) else { return };
        if matches!(center, SourceCenter::SyncTexLine(_)) {
            self.freeze_source_arrival(cx);
        }
        self.source.tex.linked_root = self.tex_screen().then(|| self.tex_document().cloned())
            .flatten().map(|document| (path.clone(), document));
        self.load_source_file(path, None, SourceOpen::SyncedTex(center), window, cx);
    }

    pub(super) fn open_created_source(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        // New files are empty text, even when the suffix normally selects a viewer.
        self.load_source_file(path.clone(), None, SourceOpen::Editor, window, cx);
        let item = if crate::materials::is_tex(&path) {
            crate::materials::Material::tex(&path)
        } else {
            crate::materials::Material::File { path }
        };
        self.mark_workspace_material(&item, cx);
    }

    pub(super) fn open_workspace_source(
        &mut self, path: String, lines: Option<RangeInclusive<usize>>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let mode = if crate::materials::is_tex(&path) { SourceOpen::Manuscript } else { SourceOpen::Editor };
        self.load_source_file(path, lines, mode, window, cx);
    }

    pub(super) fn open_source_peek(
        &mut self, path: String, lines: Option<RangeInclusive<usize>>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        self.load_source_file(path, lines, SourceOpen::Peek, window, cx);
    }

    pub(super) fn source_editor_view(&self) -> bool {
        self.right == RightPane::Source && self.source.view == SourceView::Editor
    }

    pub(super) fn file_peek(&self) -> bool {
        matches!(self.right, RightPane::Source | RightPane::Pdf) && self.source.view == SourceView::Peek
    }

    pub(super) fn promote_file_peek(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right == RightPane::Pdf {
            if let Some(path) = self.pdf_path.clone() {
                self.open_sidebar_material(crate::materials::Material::pdf(&path), window, cx);
            }
        } else if let Some(path) = self.source.active_path().map(str::to_owned) {
            self.open_workspace_source(path, None, window, cx);
        }
    }

    pub(super) fn preview_source_file(
        &mut self,
        path: String,
        lines: Option<RangeInclusive<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = if crate::tex_editor::is_tex_input(&path) {
            crate::materials::Material::tex(&path)
        } else {
            crate::materials::Material::File { path: path.clone() }
        };
        if self.active_material_closed(&item) {
            return;
        }
        // An incoming request may show a source without interrupting typing.
        // Keep other focused controls in place and load a tab in the background.
        let composer_focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let mode = if crate::materials::is_tex(&path) || window.focused(cx).is_none()
            || composer_focused
            || self.chat_focus.contains_focused(window, cx)
            || self.view_focus.is_focused(window)
        {
            SourceOpen::Preview
        } else {
            SourceOpen::Background
        };
        self.load_source_file(path, lines, mode, window, cx);
    }

    pub(super) fn open_thread_tex_source(
        &mut self,
        path: String,
        lines: Option<RangeInclusive<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = crate::materials::relative_path(&path).filter(|path| crate::materials::is_tex(path)) else {
            return;
        };
        let item = crate::materials::Material::tex(&path);
        self.load_source_file(path, lines, SourceOpen::IncomingTexSource, window, cx);
        self.assign_material_to_thread(&item, cx);
    }

    fn load_source_file(
        &mut self,
        path: String,
        lines: Option<RangeInclusive<usize>>,
        mode: SourceOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tex = crate::materials::is_tex(&path)
            || (self.protocol >= fuzukue_proto::TEX_EDITOR_PROTOCOL && crate::tex_editor::is_tex_input(&path));
        let mode = if tex && matches!(mode, SourceOpen::Peek | SourceOpen::Editor) {
            SourceOpen::Focus { at_line: lines.is_some() && matches!(mode, SourceOpen::Peek) }
        } else {
            mode
        };
        let reveal = !matches!(mode, SourceOpen::Background);
        let defer_source = matches!(mode, SourceOpen::Manuscript)
            && crate::source_cards::source_cards_available(self.protocol);
        let center = match mode {
            SourceOpen::SyncedTex(center) => Some(center),
            _ => None,
        };
        let path = if matches!(mode, SourceOpen::Peek) {
            self.leave_tex_screen();
            self.material_navigation_changed();
            self.pending_paper_open = None;
            path
        } else if tex {
            let Some(path) = crate::materials::relative_path(&path) else { return };
            if reveal && !self.tex_screen() {
                self.source_cards.remember_origin(self.active.clone());
            }
            if reveal && center.is_none() {
                self.source.tex.linked_root = None;
            }
            self.remember_tex_material(&path, reveal, cx);
            if reveal {
                self.resolve_tex_source(path.clone(), None);
            }
            path
        } else {
            if reveal {
                self.leave_tex_screen();
            }
            self.remember_source_material(&path, reveal, cx);
            path
        };
        if reveal {
            self.source.tex.line_open = center.is_some()
                || matches!(mode, SourceOpen::Focus { at_line: true } | SourceOpen::IncomingTexSource);
            self.release_source_peek(Some(&path), window);
            self.settings_open = false;
            self.source.view = match mode {
                SourceOpen::Editor => SourceView::Editor,
                SourceOpen::Peek => SourceView::Peek,
                _ => SourceView::Legacy,
            };
            self.right = RightPane::Source;
        }
        if let Some(index) = self.source.parked.iter().position(|tab| tab.path == path) {
            let tab = self.source.parked.remove(index).unwrap();
            self.source.tabs.push(tab);
        }
        if let Some(tab) = self
            .source
            .tabs
            .iter()
            .find(|tab| tab.path == path && tab.error.is_none())
        {
            let id = tab.id;
            let load = tab._load.is_none() && !defer_source;
            self.source.tab_mut(id).unwrap().touched = std::time::Instant::now();
            if load {
                if lines.is_some() {
                    self.source.tab_mut(id).unwrap().load_lines = lines.clone();
                }
                self.begin_source_load(id, window, cx);
            }
            if !matches!(mode, SourceOpen::Peek) {
                self.source.tab_mut(id).unwrap().peek_only = false;
            }
            if reveal {
                self.source.tab_mut(id).unwrap().center = center;
            }
            match mode {
                SourceOpen::Focus { .. } | SourceOpen::Manuscript | SourceOpen::Editor | SourceOpen::SyncedTex(_) => self.select_source(id, window, cx),
                SourceOpen::Preview | SourceOpen::Peek | SourceOpen::IncomingTexSource => self.source.active = Some(id),
                SourceOpen::Background => return,
            }
            if lines.is_some() || center.is_some() {
                if let Some(tab) = self.source.tab_mut(id) {
                    tab.reading = None;
                    tab.reading_line = None;
                }
                self.leave_source_node(id, window, cx);
            }
            if let (Some(lines), Some(doc)) = (lines, self.source.document_mut(id)) {
                if doc.focus.is_none() {
                    if let Some(mark) = doc.line_mark.take() {
                        mark.dispose(cx);
                    }
                    doc.line_mark = Some(jump_lines(&doc.editor, lines, window, cx));
                }
            }
            self.apply_source_center(id, window, cx);
            return;
        }
        self.source.tabs.retain(|tab| tab.path != path);
        if self.source.tabs.is_empty() {
            self.source.outline_open = true;
        }
        let id = self.source.id();
        self.source.tabs.push(SourceTab {
            id,
            path,
            touched: std::time::Instant::now(),
            _load: None,
            load_lines: lines,
            _watch: Task::ready(()),
            refresh: None,
            focus_on_load: matches!(mode, SourceOpen::Focus { .. } | SourceOpen::Manuscript | SourceOpen::Editor | SourceOpen::SyncedTex(_))
                .then(|| (window.focus_revision(), window.is_window_active())),
            error: None,
            document: None,
            image: None,
            closing: false,
            return_to_library: false,
            peek_only: matches!(mode, SourceOpen::Peek),
            lsp_location: None,
            reading: None,
            reading_line: None,
            center,
        });
        if reveal {
            self.source.active = Some(id);
        }
        if !defer_source {
            self.begin_source_load(id, window, cx);
        }
        cx.notify();
    }

    pub(super) fn sync_deferred_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right != RightPane::Source || self.settings_open || self.source_cards_visible() {
            return;
        }
        let Some(tab) = self.source.active_tab().filter(|tab| tab._load.is_none()) else { return };
        if !self.tex_screen() || !self.tex_resolution_pending(&tab.path) {
            self.begin_source_load(tab.id, window, cx);
        }
    }

    fn begin_source_load(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.source.tab_mut(id).filter(|tab| tab._load.is_none()) else { return };
        let lines = tab.load_lines.take();
        let path = tab.path.clone();
        let http = self.http.clone();
        let request_path = path.clone();
        let editor_route = self.protocol >= EDITOR_PROTOCOL;
        let load = cx.spawn_in(window, async move |this, cx| {
            let started = crate::switch_timing::enabled().then(std::time::Instant::now);
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bytes = http.fetch_preview(&request_path, editor_route)?;
                    prepare_preview(&request_path, bytes)
                })
                .await;
            if let Some(started) = started {
                crate::switch_timing::phase("source_http_and_prepare", started);
            }
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(SourcePreview::Text(base, language, outline)) => {
                        this.install_source_document(
                            id, base, language, outline, lines, window, cx,
                        );
                        this.trim_manuscript_sources();
                    }
                    Ok(SourcePreview::Image(render)) => {
                        if let Some(tab) = this.source.tab_mut(id) {
                            tab.image = Some(WorkspaceImage::new(render));
                        }
                    }
                    Err(error) => {
                        if let Some(tab) = this.source.tab_mut(id) {
                            tab.error = Some(error);
                        }
                    }
                }
                cx.notify();
            });
        });
        let watch = self.watch_source_file(id, &path, window, cx);
        let tab = self.source.tab_mut(id).unwrap();
        tab._load = Some(load);
        tab._watch = watch;
    }

    fn source_in_foreground(&self, id: u64) -> bool {
        self.right == RightPane::Source && self.source.active == Some(id)
            && !self.settings_open && !self.source_cards_visible()
    }

    fn watch_source_file(&self, id: u64, path: &str, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let editor_route = self.protocol >= EDITOR_PROTOCOL;
        let watch_http = self.http.clone();
        let watch_path = path.to_owned();
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let snapshot = match this.update_in(cx, |this, _, _| {
                let foreground = this.source_in_foreground(id);
                this.source.tab_mut(id).and_then(|tab| {
                    tab.document.as_ref().filter(|doc| doc.pending.is_none()
                        && (foreground || doc.dirty || !crate::tex_editor::is_tex_input(&tab.path)))
                        .map(|doc| doc.base.clone())
                })
            }) {
                Ok(Some(base)) => base,
                Ok(None) => continue,
                Err(_) => break,
            };
            let http = watch_http.clone();
            let path = watch_path.clone();
            let result = cx.background_executor().spawn(async move {
                http.fetch_preview(&path, editor_route)
            }).await;
            if let Ok(bytes) = result {
                if matches!(source_file::classify(&bytes), Ok(Kind::Text)) {
                    let Ok(latest) = String::from_utf8(bytes) else { continue };
                    if this.update_in(cx, |this, window, cx| {
                        this.refresh_source_from_disk(id, &snapshot, latest, window, cx);
                    }).is_err() {
                        break;
                    }
                }
            }
        })
    }

    pub(super) fn suspend_source(&mut self, cx: &mut Context<Self>) -> SourcePane {
        self.source_disconnected(cx);
        let mut source = std::mem::take(&mut self.source);
        self.source.next_id = source.next_id;
        source.tabs.retain(|tab| tab._load.is_none() || tab.document.is_some() || tab.image.is_some() || tab.error.is_some());
        for tab in source.tabs.iter_mut().chain(&mut source.parked) {
            tab._watch = Task::ready(());
            tab.refresh = None;
            tab.focus_on_load = None;
            if let Some(doc) = &mut tab.document {
                doc.outline_task = None;
            }
        }
        source
    }

    pub(super) fn restore_source(&mut self, mut saved: SourcePane, window: &mut Window, cx: &mut Context<Self>) {
        saved.next_id = saved.next_id.max(self.source.next_id);
        for tab in saved.tabs.iter_mut().chain(&mut saved.parked) {
            if let Some(doc) = &tab.document {
                tab._watch = self.watch_source_file(tab.id, &tab.path, window, cx);
                if self.protocol >= LSP_PROTOCOL {
                    doc.lsp.open(&tab.path, doc.local_file(cx));
                }
            }
        }
        self.source = saved;
        self.trim_manuscript_sources();
        let paths: Vec<_> = self.source.tabs.iter().chain(&self.source.parked)
            .filter(|tab| crate::tex_editor::is_tex_input(&tab.path))
            .map(|tab| tab.path.clone()).collect();
        for path in paths {
            self.refresh_watched_source(&path, window, cx);
        }
    }

    fn install_source_document(
        &mut self,
        id: u64,
        base: String,
        language: &'static str,
        outline: Vec<OutlineEntry>,
        lines: Option<RangeInclusive<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self.source.active == Some(id) && self.right == RightPane::Source;
        let manuscript = active && self.source_cards_visible();
        let Some(tab) = self.source.tab_mut(id) else { return };
        let focus = tab.focus_on_load.take() == Some((window.focus_revision(), window.is_window_active()));
        let path = tab.path.clone();
        let remote = Rc::new(lsp::Remote::new(id, language, self.out.clone(), self.source.lsp_requests.clone()));
        let (editor, subscription, observe) = Self::make_source_editor(id, language, &base, &remote, window, cx);
        if source_supports_math(language) {
            self.install_editor_math(&editor, language, &path, &base, "", false, cx);
        }
        let mut line_mark = None;
        if let Some(lines) = lines {
            if active {
                line_mark = Some(jump_lines(&editor, lines, window, cx));
            }
        } else if active && focus && !self.settings_open && !window.has_active_dialog(cx) {
            let composer_had_focus = self.input.read(cx).focus_handle(cx).is_focused(window);
            if manuscript {
                self.paper_focus.focus(window, cx);
            } else {
                editor.update(cx, |editor, cx| editor.focus(window, cx));
            }
            if composer_had_focus {
                self.expected_composer_blur = Some(window.focus_revision());
            }
        }
        let Some(tab) = self.source.tab_mut(id) else {
            return;
        };
        tab.error = None;
        if self.protocol >= LSP_PROTOCOL {
            remote.open(&tab.path, base.clone());
        }
        let doc = SourceDocument {
            editor,
            _subscription: subscription,
            _observe: observe,
            language,
            base,
            outline,
            focus: None,
            outline_task: None,
            line_mark,
            dirty: false,
            edited: false,
            pending: None,
            conflict: None,
            message: None,
            lsp: remote,
            lsp_status: LspStatus::Unavailable,
            lsp_diagnostics: Vec::new(),
            lsp_gutter: None,
        };
        if active {
            lsp::jump_lsp(&doc, tab.lsp_location.take(), window, cx);
        }
        tab.document = Some(doc);
        if let Some(line) = tab.reading_line.take() {
            self.show_lean_reading(id, Some(line), cx);
        }
        if active {
            self.apply_source_center(id, window, cx);
        }
    }

    pub(super) fn apply_source_center(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.source.active_id() != Some(id) || !self.tex_screen() || self.source_cards_visible() {
            return false;
        }
        let Some(tab) = self.source.tab_mut(id) else { return false };
        let Some(doc) = &mut tab.document else { return false };
        let Some(center) = tab.center.take() else { return false };
        let saved_line = match center {
            SourceCenter::MappedByte(offset) => {
                let offset = offset.min(doc.base.len());
                doc.base.as_bytes()[..offset].iter().filter(|byte| **byte == b'\n').count()
            }
            SourceCenter::SyncTexLine(line) => line.saturating_sub(1),
        };
        let editor = doc.editor.read(cx);
        let line = if doc.dirty {
            corresponding_line(&doc.base, &editor.text().to_string(), saved_line)
        } else {
            saved_line
        }.min(editor.text().lines_len().saturating_sub(1));
        if let Some(mark) = doc.line_mark.take() {
            mark.dispose(cx);
        }
        match center {
            SourceCenter::MappedByte(_) => {
                doc.editor.update(cx, |editor, cx| {
                    let position = editor.text().offset_to_position(editor.text().line_start_offset(line));
                    editor.unfold_at(position, cx);
                    editor.set_cursor_position(position, window, cx);
                });
            }
            SourceCenter::SyncTexLine(_) => {
                let line = line + 1;
                doc.line_mark = Some(jump_lines(&doc.editor, line..=line, window, cx));
            }
        }
        doc.editor.update(cx, |editor, cx| editor.center_on_line(line, cx));
        if matches!(center, SourceCenter::MappedByte(_)) {
            self.request_tex_forward(saved_line + 1, false);
        }
        true
    }

    #[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
    pub(super) fn complete_source_image_for_test(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.source.active else { return };
        if let Some(tab) = self.source.tab_mut(id) {
            tab._load = Some(Task::ready(()));
            tab.error = None;
            let image = image::RgbaImage::new(32, 24);
            tab.image = Some(WorkspaceImage::new(crate::image_render::from_rgba(image)));
            cx.notify();
        }
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn complete_source_load_for_shot(
        &mut self,
        id: u64,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.source.tab_mut(id) else {
            return;
        };
        let path = tab.path.clone();
        // Replacing the pending task cancels the test's intentionally unserved HTTP request.
        tab._load = Some(Task::ready(()));
        let language = source_language_with_text(&path, text);
        let outline = source_outline::extract(language, text);
        self.install_source_document(id, text.to_owned(), language, outline, None, window, cx);
        self.trim_manuscript_sources();
    }

    fn make_source_editor(
        id: u64,
        language: &'static str,
        text: &str,
        remote: &Rc<lsp::Remote>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<EditorState>, Subscription, Subscription) {
        let workbench = cx.entity().downgrade();
        let editor = cx.new(|cx| {
            let mut state = editing::editor_state(language, text, window, cx);
            remote.install(&mut state, workbench);
            state
        });
        let subscription = cx.subscribe_in(
            &editor,
            window,
            move |this, editor, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.source_changed(id, &editor, window, cx);
                }
            },
        );
        let observe = cx.observe(&editor, |_, _, cx| cx.notify());
        (editor, subscription, observe)
    }

    fn source_changed(
        &mut self,
        id: u64,
        editor: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.source.document_mut(id) else {
            return;
        };
        if doc.editor != *editor {
            return;
        }
        let text = editor.read(cx).text().to_string();
        doc.dirty = editing::is_dirty(doc.visible_base(), editor.read(cx).text());
        doc.edited |= doc.dirty;
        if doc.lsp.sync(doc.local_file(cx), false) || doc.dirty {
            doc.lsp_diagnostics.clear();
            if let Some(gutter) = &doc.lsp_gutter { gutter.clear(cx); }
        }
        if doc.focus.is_none() {
            let language = doc.language;
            doc.outline_task = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let outline = cx
                    .background_executor()
                    .spawn(async move { source_outline::extract(language, &text) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(doc) = this.source.document_mut(id) {
                        if doc.focus.is_none() {
                            doc.outline = outline;
                            doc.outline_task = None;
                            cx.notify();
                        }
                    }
                });
            }));
        }
        cx.notify();
    }

    pub(super) fn select_source(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.source.active = Some(id);
        if self.source_cards_visible() {
            self.paper_focus.focus(window, cx);
            cx.notify();
            return;
        }
        if let Some(tab) = self.source.tab_mut(id) {
            if let Some(doc) = &tab.document {
                doc.editor.update(cx, |editor, cx| editor.focus(window, cx));
            } else {
                tab.focus_on_load = Some((window.focus_revision(), window.is_window_active()));
            }
        }
        cx.notify();
    }

    pub(super) fn close_source_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_peek() {
            self.release_source_peek(None, window);
            self.close_right_pane(cx);
        } else if let Some(tab) = self.source.active_tab().filter(|tab| self.source_editor_view() || tab.return_to_library) {
            self.close_source(tab.id, false, window, cx);
        } else {
            self.close_right_pane(cx);
        }
    }

    pub(super) fn close_source_path(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(id) = self.source.tabs.iter().find(|tab| tab.path == path).map(|tab| tab.id) else {
            return false;
        };
        self.close_source_tab(id, false, true, window, cx);
        true
    }

    fn close_source(
        &mut self,
        id: u64,
        discard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_source_tab(id, discard, false, window, cx);
    }

    fn close_source_tab(
        &mut self,
        id: u64,
        discard: bool,
        preserve_draft: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.source.tabs.iter().position(|tab| tab.id == id) else {
            return;
        };
        let tab = &self.source.tabs[index];
        let active = self.source.active == Some(id);
        let visible = self.right == RightPane::Source && !self.settings_open;
        let return_to_conversation = self.tex_card_path() == Some(tab.path.as_str())
            || (active && visible && (self.tex_screen() || self.source_editor_view() || tab.image.is_some()));
        let park = crate::tex_editor::is_tex_input(&self.source.tabs[index].path) && !discard;
        let tab = &mut self.source.tabs[index];
        if let Some(doc) = &tab.document {
            if doc.pending.is_some() {
                return;
            }
            if doc.dirty && !discard && !(park && preserve_draft) {
                tab.closing = true;
                self.source.active = Some(id);
                cx.notify();
                return;
            }
            if !park {
                doc.lsp.close();
            }
            if !park && doc.edited && self.protocol >= EDITOR_PROTOCOL {
                let _ = self.out.send(ClientMsg::EditorClosed {
                    path: tab.path.clone(),
                });
            }
        }
        self.capture_material_positions(cx);
        let mut tab = self.source.tabs.remove(index);
        let path = tab.path.clone();
        let return_to_library = tab.return_to_library;
        if park && tab.document.is_some() {
            tab.focus_on_load = None;
            self.source.parked.push_back(tab);
        } else if let Some(image) = tab.image {
            let _ = window.drop_image(image.render);
        }
        if return_to_conversation {
            self.source.active = None;
            self.return_to_sidebar_conversation(cx);
        } else if active {
            let next = self.source.tabs.get(index).or_else(|| self.source.tabs.last()).map(|tab| tab.id);
            self.source.active = next;
            if let Some(next) = next.filter(|_| visible) {
                self.select_source(next, window, cx);
            } else if next.is_none() && self.right == RightPane::Source {
                self.close_right_pane(cx);
            }
            if visible && return_to_library && matches!(self.right, RightPane::Source | RightPane::None) {
                self.right = RightPane::Library;
                self.reset_library_search(false, cx);
            }
        }
        self.close_source_material(&path, window, cx);
        self.trim_manuscript_sources();
        cx.notify();
    }

    pub(super) fn keep_draft_copy(&self, name: &str, draft: String, cx: &mut Context<Self>) {
        let copy = crate::draft_copy::keep(name, draft, crate::i18n::current(), cx);
        cx.spawn(async move |this, cx| {
            let message = copy.await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(message.into());
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn save_source(&mut self, overwrite: bool, cx: &mut Context<Self>) {
        if self.protocol < EDITOR_PROTOCOL {
            return;
        }
        let Some(id) = self.source.active else { return };
        let request = self.source.id();
        let Some(tab) = self.source.tab_mut(id) else {
            return;
        };
        let Some(doc) = &mut tab.document else { return };
        if !doc.dirty || doc.pending.is_some() || doc.conflict.is_some() != overwrite {
            return;
        }
        let edit = doc.edit(&tab.path, cx);
        match self.out.send(ClientMsg::SaveSource { request, edit }) {
            Ok(()) => {
                doc.pending = Some(request);
                doc.message = None;
                doc.editor
                    .update(cx, |editor, cx| editor.set_readonly(true, cx));
            }
            Err(error) => doc.message = Some(error.to_string()),
        }
        cx.notify();
    }

    pub(super) fn source_disconnected(&mut self, cx: &mut Context<Self>) {
        self.source.stop_lsp();
        self.source.tex.disconnect();
        for doc in self
            .source
            .tabs
            .iter_mut()
            .filter_map(|tab| tab.document.as_mut())
        {
            doc.lsp_status = LspStatus::Unavailable;
            doc.lsp_diagnostics.clear();
            if doc.lsp_gutter.is_some() { doc.paint_lsp_diagnostics(cx); }
            if doc.pending.take().is_some() {
                if doc.conflict.is_none() {
                    doc.editor
                        .update(cx, |editor, cx| editor.set_readonly(false, cx));
                }
                doc.message = Some(tr!("editor-connection-lost-before-the-save-result-arrived").into());
            }
        }
    }

    pub(super) fn on_source_saved(
        &mut self,
        request: u64,
        outcome: SourceSaveOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.source.tabs.iter_mut().find(|tab| {
            tab.document
                .as_ref()
                .is_some_and(|doc| doc.pending == Some(request))
        }) else {
            return;
        };
        let Some(doc) = tab.document.as_mut() else {
            return;
        };
        doc.pending = None;
        match outcome {
            SourceSaveOutcome::Saved { text, range } => {
                let focus = doc.focus.take().and_then(|(_, name)| {
                    range
                        .filter(|range| text.get(range.start..range.end).is_some())
                        .map(|range| (range, name))
                });
                Self::reset_source(doc, &tab.path, text, focus, window, cx);
                doc.lsp.sync(doc.base.clone(), true);
                doc.message = None;
                tab.closing = false;
                let path = tab.path.clone();
                if tab.return_to_library {
                    let id = tab.id;
                    self.close_source(id, false, window, cx);
                } else if self.tex_screen() && self.source.active_path() == Some(&path) {
                    self.refresh_tex_source(path);
                }
            }
            SourceSaveOutcome::Conflict { latest } => {
                let draft = doc
                    .conflict
                    .take()
                    .map_or_else(|| doc.local_file(cx), |conflict| conflict.draft);
                doc.conflict = Some(Conflict { latest, draft, diff: None });
            }
            SourceSaveOutcome::Error { message } => {
                if doc.conflict.is_none() {
                    doc.editor
                        .update(cx, |editor, cx| editor.set_readonly(false, cx));
                }
                doc.message = Some(message);
            }
        }
        cx.notify();
    }

    fn trim_manuscript_sources(&mut self) {
        const LIMIT: usize = 3 * crate::source_cards::MANUSCRIPT_CACHE_LIMIT;
        loop {
            let current = self.source.clean_tex_tabs();
            let saved = self.workspaces.saved.values().flat_map(|saved| saved.source.clean_tex_tabs());
            if current.count() + saved.count() <= LIMIT {
                break;
            }
            let current = self.source.clean_tex_tabs().filter(|tab| self.source.active != Some(tab.id))
                .min_by_key(|tab| tab.touched).map(|tab| (tab.touched, tab.id));
            let saved = self.workspaces.saved.values_mut().filter_map(|saved| {
                let (used, id) = saved.source.clean_tex_tabs().min_by_key(|tab| tab.touched)
                    .map(|tab| (tab.touched, tab.id))?;
                Some((used, id, &mut saved.source))
            }).min_by_key(|(used, _, _)| *used);
            match (current, saved) {
                (Some((now, id)), Some((then, _, _))) if now < then => self.source.evict_cached_tex(id),
                (_, Some((_, id, source))) => source.evict_cached_tex(id),
                (Some((_, id)), None) => self.source.evict_cached_tex(id),
                (None, None) => break,
            }
        }
    }

    pub(super) fn refresh_watched_source(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.source.tabs.iter().chain(&self.source.parked)
            .find(|tab| tab.path == path) else { return };
        let Some(doc) = &tab.document else { return };
        let id = tab.id;
        if crate::tex_editor::is_tex_input(path) && !doc.dirty && !self.source_in_foreground(id) {
            return;
        }
        let snapshot = doc.base.clone();
        let request_path = path.to_owned();
        let http = self.http.clone();
        let editor_route = self.protocol >= EDITOR_PROTOCOL;
        self.source.tab_mut(id).unwrap().refresh = Some(cx.spawn_in(window, async move |this, cx| {
            let latest = cx.background_executor().spawn(async move {
                let bytes = http.fetch_preview(&request_path, editor_route).ok()?;
                if !matches!(source_file::classify(&bytes), Ok(Kind::Text)) {
                    return None;
                }
                String::from_utf8(bytes).ok()
            }).await;
            if let Some(latest) = latest {
                let _ = this.update_in(cx, |this, window, cx| {
                    this.refresh_source_from_disk(id, &snapshot, latest, window, cx);
                });
            }
        }));
    }

    pub(super) fn refresh_source_from_disk(
        &mut self, id: u64, snapshot: &str, latest: String,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.source.tab_mut(id) else { return };
        let Some(doc) = tab.document.as_mut() else { return };
        if doc.pending.is_some() || doc.base != snapshot { return; }
        // An explicit overwrite must target the version offered for comparison.
        // The server will return a fresh conflict if the file changes again.
        if doc.conflict.is_none() && doc.base != latest {
            let dirty = editing::is_dirty(doc.visible_base(), doc.editor.read(cx).text());
            if dirty {
                doc.dirty = true;
                let draft = doc.local_file(cx);
                doc.conflict = Some(Conflict { latest, draft, diff: None });
                doc.editor.update(cx, |editor, cx| editor.set_readonly(true, cx));
            } else {
                let focus = doc.focus.as_ref().and_then(|(_, name)| {
                    let language = source_language_with_text(&tab.path, &latest);
                    let mut matches = source_outline::extract(language, &latest).into_iter()
                        .filter(|entry| entry.editable && entry.name == *name);
                    let entry = matches.next()?;
                    matches.next().is_none().then_some((
                        SourceRange { start: entry.bytes.start, end: entry.bytes.end },
                        entry.name,
                    ))
                });
                Self::reset_source(doc, &tab.path, latest, focus, window, cx);
                doc.lsp.sync(doc.base.clone(), false);
            }
            cx.notify();
        }
    }

    fn reset_source(
        doc: &mut SourceDocument,
        path: &str,
        base: String,
        focus: Option<(SourceRange, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        doc.base = base;
        doc.focus = focus;
        doc.lsp.project(&doc.base, doc.focus.as_ref().map(|(range, _)| range.start..range.end));
        doc.conflict = None;
        doc.dirty = false;
        let language = source_language_with_text(path, &doc.base);
        doc.outline_task = None;
        doc.outline = if doc.focus.is_none() {
            source_outline::extract(language, &doc.base)
        } else {
            Vec::new()
        };
        doc.editor.update(cx, |editor, cx| {
            editor.set_readonly(false, cx);
            if doc.language != language {
                editor.set_highlighter(language, cx);
                editor.set_editing_rules(editing::editing_rules(language));
                editor.set_tab_size(editing::tab_size(language), cx);
            }
            if editor.text().to_string() != doc.visible_base() {
                let position = editor.cursor_position();
                let scroll = editor.scroll_offset();
                editor.set_value(doc.visible_base(), window, cx);
                let offset = editor.text().position_to_offset(&position);
                editor.set_selected_range(offset..offset, cx);
                editor.set_scroll_offset(scroll, cx);
            }
        });
        doc.language = language;
    }

    fn reload_source_conflict(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.source.active else { return };
        let Some(tab) = self.source.tab_mut(id) else {
            return;
        };
        let Some(doc) = tab.document.as_mut() else {
            return;
        };
        if doc.pending.is_some() {
            return;
        }
        let Some(conflict) = doc.conflict.take() else {
            return;
        };
        Self::reset_source(doc, &tab.path, conflict.latest, None, window, cx);
        doc.lsp.sync(doc.base.clone(), false);
        doc.message = None;
        doc.editor.update(cx, |editor, cx| editor.focus(window, cx));
        let path = tab.path.clone();
        self.refresh_watched_source(&path, window, cx);
        cx.notify();
    }

    fn focus_source_node(
        &mut self,
        id: u64,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.source.tab_mut(id) else { return };
        let path = tab.path.clone();
        let Some(doc) = &mut tab.document else { return };
        if self.protocol < EDITOR_PROTOCOL
            || doc.focus.is_some()
            || doc.outline_task.is_some()
            || doc.dirty
            || doc.pending.is_some()
            || doc.conflict.is_some()
        {
            return;
        }
        let Some(entry) = doc.outline.get(index) else {
            return;
        };
        if !entry.editable {
            return;
        }
        let range = SourceRange {
            start: entry.bytes.start,
            end: entry.bytes.end,
        };
        let Some(text) = doc.base.get(range.start..range.end) else {
            return;
        };
        doc.lsp.project(&doc.base, Some(range.start..range.end));
        let (editor, subscription, observe) = Self::make_source_editor(id, doc.language, text, &doc.lsp, window, cx);
        // Keep the enclosing workbench from taking focus on the same mouse press.
        window.prevent_default();
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        doc.editor = editor.clone();
        doc._subscription = subscription;
        doc._observe = observe;
        doc.line_mark = None;
        let math_context = source_supports_math(doc.language)
            .then(|| (doc.language, doc.base.clone(), range.start));
        doc.focus = Some((range, entry.name.clone()));
        doc.lsp_gutter = None;
        if !doc.lsp_diagnostics.is_empty() { doc.paint_lsp_diagnostics(cx); }
        doc.outline_task = None;
        if let Some((language, base, start)) = math_context {
            self.install_editor_math(&editor, language, &path, &base, &base[..start], false, cx);
        }
        cx.notify();
    }

    fn leave_source_node(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.source.tab_mut(id) else { return };
        let path = tab.path.clone();
        let Some(doc) = &mut tab.document else { return };
        if doc.dirty || doc.pending.is_some() || doc.conflict.is_some() {
            return;
        }
        let Some((range, _)) = doc.focus.take() else {
            return;
        };
        doc.lsp.project(&doc.base, None);
        let (editor, subscription, observe) =
            Self::make_source_editor(id, doc.language, &doc.base, &doc.lsp, window, cx);
        jump_offset(&editor, range.start, window, cx);
        window.prevent_default();
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        doc.editor = editor.clone();
        doc._subscription = subscription;
        doc._observe = observe;
        doc.line_mark = None;
        let math_context = source_supports_math(doc.language)
            .then(|| (doc.language, doc.base.clone()));
        doc.outline = source_outline::extract(doc.language, &doc.base);
        doc.lsp_gutter = None;
        if !doc.lsp_diagnostics.is_empty() { doc.paint_lsp_diagnostics(cx); }
        if let Some((language, base)) = math_context {
            self.install_editor_math(&editor, language, &path, &base, "", false, cx);
        }
        cx.notify();
    }

    pub(super) fn draft_tex_material(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.source.active_tab() else { return };
        let Some(document) = &tab.document else { return };
        if super::composing(&document.editor, window, cx) {
            return;
        }
        let editor = document.editor.read(cx);
        let line = editor.cursor_position().line as usize + 1;
        let quote = editor.selected_text().to_string();
        let location = format!("[[file:{}#L{line}]]", tab.path);
        self.draft_material_quote(&location, &quote, window, cx);
    }

    pub(super) fn workspace_markdown_selected(&self) -> bool {
        self.source_editor_view() && self.source.active_path()
            .is_some_and(|path| fuzukue_view::source_language(path) == "markdown")
    }

    pub(super) fn render_workspace_markdown(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = window
            .use_keyed_state("workspace-markdown-scroll", cx, |_, _| gpui_kit::ScrollHandle::new())
            .read(cx)
            .clone();
        let content = div().id("workspace-markdown-preview").size_full().min_w_0().min_h_0()
            .overflow_y_scroll().track_scroll(&scroll)
            .children(self.source.active_tab().and_then(|tab| {
                let doc = tab.document.as_ref()?;
                let text = doc.local_file(cx);
                Some(self.appearance.style_reading(div().w_full().px_4().py_4()).child(
                    crate::TextView::markdown(gpui_kit::SharedString::from(format!("workspace-markdown-{}", tab.id)), text)
                        .markdown_extensions(crate::math::extensions())
                        .selectable(true)
                        .on_link_click(self.markdown_link_handler()),
                ))
            }));
        div().relative().size_full().min_w_0().min_h_0().child(content)
            .vertical_scrollbar(&scroll)
    }

    pub(super) fn file_peek_header(&self, path: &str, cx: &Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        h_flex().id("file-peek-header").h_8().min_w_0().flex_none().px_3().gap_2()
            .border_b_1().border_color(cx.theme().sidebar_border)
            .child(self.file_header_name(path, "file-peek-name", file_name(path)).flex_1().text_sm())
            .child(self.file_header_menu(path, cx))
            .child(Button::new("file-peek-open-editor").ghost().xsmall().compact().flex_none()
                .label(tr!("editor-open-in-editor"))
                .on_click(cx.listener(|this, _, window, cx| this.promote_file_peek(window, cx))))
    }

    pub(super) fn render_source_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::pane_resize::PANE_INSET;
        let theme = cx.theme().clone();
        let editable = self.protocol >= EDITOR_PROTOCOL;
        let active = self.source.active_tab();
        let peek = self.file_peek();
        let full_area = self.source_editor_view();
        let mut pane = v_flex()
            .id("source-pane")
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .children(active.filter(|_| !self.manuscript_modes_available()).map(|tab| {
                if peek {
                    self.file_peek_header(&tab.path, cx)
                } else if self.tex_screen() {
                    self.render_tex_header(&tab.path, cx)
                } else if full_area {
                    let id = tab.id;
                    h_flex().id("source-pane-header").h_8().min_w_0().flex_none().px_3().gap_1()
                        .border_b_1().border_color(theme.sidebar_border)
                        .child(self.file_header_name(&tab.path, "source-editor-name", file_name(&tab.path)).flex_1().text_sm())
                        .children(tab.document.as_ref().filter(|doc| doc.dirty).map(|_| editing::dirty_dot(cx)))
                        .child(self.file_header_menu(&tab.path, cx))
                        .child(crate::sidebar::row_button("close-source", Symbol::X, tr!("editor-close-tab"))
                            .on_click(cx.listener(move |this, _, window, cx| this.close_source(id, false, window, cx))))
                } else {
                    let id = tab.id;
                    h_flex().id("source-pane-header").h_8().min_w_0().flex_none().px(PANE_INSET)
                        .gap_2().border_b_1().border_color(theme.sidebar_border)
                        .child(div().flex_1().min_w_0().child(self.render_file_header(&tab.path, "source-file-breadcrumb", cx)))
                        .child(crate::sidebar::row_button("close-source", Symbol::X, tr!("editor-close-tab"))
                            .on_click(cx.listener(move |this, _, window, cx| this.close_source(id, false, window, cx))))
                }
            }))
            .capture_key_down(
                cx.listener(|this, ev: &gpui_kit::KeyDownEvent, window, cx| {
                    if this.file_peek() { return; }
                    let mods = ev.keystroke.modifiers;
                    if this.protocol >= LSP_PROTOCOL && ev.keystroke.key == "f12" && !mods.control && !mods.alt && !mods.shift && !mods.platform {
                        window.dispatch_action(Box::new(GoToDefinition), cx);
                        cx.stop_propagation();
                    } else if this.protocol >= LSP_PROTOCOL && ev.keystroke.key == "space"
                        && mods.control && !mods.alt && !mods.shift && !mods.platform
                    {
                        window.dispatch_action(Box::new(ShowCompletions), cx);
                        cx.stop_propagation();
                    } else if editing::is_save_key(ev) {
                        let composing = this
                            .source
                            .active_tab()
                            .and_then(|tab| tab.document.as_ref())
                            .is_some_and(|doc| super::focused_composition(&doc.editor, window, cx));
                        if !composing {
                            this.save_source(false, cx);
                        }

                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(cx.listener(|this, _: &gpui_kit::base::input::Escape, window, cx| {
                if this.source.active_tab().and_then(|tab| tab.document.as_ref())
                    .is_some_and(|doc| super::focused_composition(&doc.editor, window, cx))
                {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &gpui_kit::base::input::Escape, window, cx| {
                if let Some(tab) = this.source.active_tab() {
                    let id = tab.id;
                    if this.file_peek() {
                        this.close_source_view(window, cx);
                    } else if tab.closing {
                        this.source.tab_mut(id).unwrap().closing = false;
                        cx.notify();
                    } else {
                        this.close_source(id, false, window, cx);
                    }
                    cx.stop_propagation();
                }
            }));
        let Some(tab) = self.source.active_tab() else {
            return pane;
        };
        if let Some(image) = self.render_workspace_image(cx) {
            return pane.child(div().flex_1().min_h_0().child(image));
        }
        let id = tab.id;
        let doc = tab.document.as_ref();
        let saving = doc.is_some_and(|d| d.pending.is_some());
        let header = h_flex()
            .px(PANE_INSET)
            .py_1()
            .gap_2()
            .border_b_1()
            .border_color(theme.sidebar_border)
            .when_some(doc.filter(|doc| {
                doc.lsp_status != LspStatus::Unavailable
                    || (doc.language == "yulang" && self.protocol >= LSP_PROTOCOL)
            }), |header, doc| {
                let (label, color) = match doc.lsp_status {
                    LspStatus::Unavailable => (tr!("editor-lsp-yulang-unavailable"), theme.muted_foreground),
                    LspStatus::Starting => (tr!("editor-lsp-starting"), theme.muted_foreground),
                    LspStatus::Running => (tr!("editor-lsp-running"), theme.link),
                    LspStatus::Failed => (tr!("editor-lsp-failed"), theme.danger),
                    LspStatus::Idle => (tr!("editor-lsp-idle"), theme.muted_foreground),
                };
                header.child(div().id("source-lsp-status").whitespace_nowrap().text_xs().text_color(color).child(label))
            });

        let header = header
            .child(
                source_button(
                    "source-outline-toggle",
                    tr!("editor-outline"),
                    doc.is_some_and(|d| d.focus.is_none()),
                    cx,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.source.outline_open = !this.source.outline_open;
                        cx.notify();
                    }),
                ),
            )
            .children(doc.filter(|doc| doc.dirty).map(|_| div().id("source-dirty").child(editing::dirty_dot(cx))))
            .child(
                Button::new("source-save").ghost().xsmall()
                    .label(if saving { tr!("editor-saving") } else { tr!("editor-save") })
                    .tooltip(editing::save_shortcut(cx))
                    .disabled(!editable || !doc.is_some_and(|d| d.dirty && !saving && d.conflict.is_none()))
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.source.active_tab().and_then(|tab| tab.document.as_ref())
                            .is_some_and(|doc| super::focused_composition(&doc.editor, window, cx))
                        {
                            this.save_source(false, cx);
                        }
                    })),
            )
            .child(
                Button::new("source-stop-editing").ghost().xsmall()
                    .label(tr!("editor-stop-editing"))
                    .tooltip(tr!("editor-stop-editing-shortcut"))
                    .disabled(saving)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_source(id, false, window, cx);
                    })),
            );
        let header = header.children(self.cards.iter().find(|card| card.path == tab.path)
            .and_then(|card| self.card_editor_history_button(format!("source-history-{id}"), card, cx.weak_entity())));
        let header = header.when(
            self.protocol >= fuzukue_proto::LITERATE_LEAN_PROTOCOL
                && doc.is_some_and(|d| d.language == "lean"),
            |header| {
                header.child(
                    source_button("literate-lean-toggle", if tab.reading.is_some() {
                        tr!("literate-lean-source")
                    } else { tr!("literate-lean-reading") }, true, cx)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                            this.toggle_lean_reading(id, window, cx);
                        })),
                )
            },
        );
        if !self.tex_screen() && !full_area && !peek {
            pane = pane.child(header);
        }
        let Some(doc) = doc else {
            let message = tab.error.map_or_else(
                || tr!("editor-loading"),
                |error| tr!(error.message_key()),
            );
            return pane.child(
                div()
                    .id(if tab.error.is_some() { "source-preview-error" } else { "source-loading" })
                    .p_4()
                    .text_sm()
                    .child(message),
            );
        };

        if peek {
            return pane.child(div().id("source-editor").flex_1().min_h_0().w_full().child(
                editing::surface(&doc.editor, &self.appearance, doc.language, tr!("editor-source-editor"), true),
            ));
        }

        if tab.closing {
            pane = pane.child(
                h_flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .text_sm()
                    .child(tr!("editor-unsaved-changes"))
                    .child(
                        source_button("source-discard", tr!("editor-discard-changes-and-close"), !saving, cx)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.close_source(id, true, window, cx)
                                }),
                            ),
                    )
                    .child(
                        source_button("source-keep", tr!("editor-cancel"), true, cx).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                if let Some(tab) = this.source.tab_mut(id) {
                                    tab.closing = false;
                                }
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }

        if let Some(message) = &doc.message {
            pane = pane.child(div().px_2().py_1().text_xs().child(message.clone()));
        }
        if let Some(conflict) = &doc.conflict {
            pane = pane.child(editing::conflict_banner([
                Button::new("source-reload").ghost().xsmall().label(tr!("editor-reload"))
                    .disabled(saving)
                    .on_click(cx.listener(|this, _, window, cx| this.reload_source_conflict(window, cx))),
                Button::new("source-view-diff").ghost().xsmall()
                    .label(if conflict.diff.is_some() { tr!("editor-hide-diff") } else { tr!("editor-view-diff") })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(conflict) = this.source.document_mut(id).and_then(|doc| doc.conflict.as_mut()) {
                            conflict.diff = if conflict.diff.is_some() { None } else {
                                Some(editing::conflict_diff(&conflict.latest, &conflict.draft))
                            };
                            cx.notify();
                        }
                    })),
                Button::new("source-copy").ghost().xsmall().label(tr!("editor-keep-copy"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(tab) = this.source.active_tab().filter(|tab| tab.id == id) {
                            if let Some(conflict) = tab.document.as_ref().and_then(|doc| doc.conflict.as_ref()) {
                                this.keep_draft_copy(&tab.path, conflict.draft.clone(), cx);
                            }
                        }
                    })),
                Button::new("source-overwrite").ghost().xsmall().label(tr!("editor-overwrite"))
                    .disabled(saving)
                    .on_click(cx.listener(|this, _, _, cx| this.save_source(true, cx))),
            ], conflict.diff.clone(), cx));
        }
        if let Some(reading) = &tab.reading {
            return pane.child(self.render_lean_reading(tab, reading, cx));
        }
        if let Some((_, name)) = &doc.focus {
            pane = pane.child(
                h_flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.sidebar_border)
                    .child(
                        source_button("source-whole", tr!("editor-whole-file"), !doc.dirty && !saving, cx)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.leave_source_node(id, window, cx)
                                }),
                            ),
                    )
                    .child(div().text_sm().truncate().child(name.clone())),
            );
        } else if !self.tex_screen() && !full_area && self.source.outline_open && !doc.outline.is_empty() {
            let ready = doc.outline_task.is_none();
            pane = pane.child(
                v_flex()
                    .w_full()
                    .flex_none()
                    .max_h(px(156.))
                    .overflow_y_scrollbar()
                    .id("source-outline")
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.sidebar_border)
                    .children(doc.outline.iter().enumerate().map(|(index, entry)| {
                        let start = entry.bytes.start;
                        h_flex()
                            .gap_2()
                            .pl(px(8. * entry.depth.min(8) as f32))
                            .child(
                                div().flex_1().min_w_0().child(
                                    source_button(
                                        format!("source-jump-{index}"),
                                        &entry.name,
                                        ready,
                                        cx,
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            if let Some(doc) = this
                                                .source
                                                .document_mut(id)
                                                .filter(|doc| doc.outline_task.is_none())
                                            {
                                                jump_offset(&doc.editor, start, window, cx);
                                            }
                                        }),
                                    ),
                                ),
                            )
                            .when(entry.editable && editable, |d| {
                                d.child(
                                    source_button(
                                        format!("source-focus-{index}"),
                                        tr!("editor-edit-range"),
                                        !doc.dirty && !saving,
                                        cx,
                                    )
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, window, cx| {
                                            this.focus_source_node(id, index, window, cx)
                                        }),
                                    ),
                                )
                            })
                    })),
            );
        }

        let path = Path::new(&tab.path);
        let refs: Vec<_> = self
            .cards
            .iter()
            .filter(|card| {
                card.files
                    .iter()
                    .any(|file| !file.is_empty() && path.starts_with(Path::new(file)))
                    || card.tex.iter().any(|file| path == Path::new(file))
            })
            .collect();
        if !full_area && !refs.is_empty() && doc.focus.is_none() {
            pane = pane.child(
                h_flex()
                    .id("source-refs")
                    // Keep the scroll wrapper at the row's natural height.
                    .h_auto()
                    .overflow_x_scrollbar()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(tr!("editor-referenced-card"))
                    .children(refs.into_iter().map(|card| {
                        let id = card.id.clone();
                        let label = if card.title.is_empty() {
                            &card.id
                        } else {
                            &card.title
                        };
                        source_button(format!("source-ref-{id}"), label, true, cx).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| this.select(id.clone(), cx)),
                        )
                    })),
            );
        }
        pane.child(
            div()
                .id("source-editor")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .w_full()
                .child(
                    editing::surface(
                        &doc.editor, &self.appearance, doc.language,
                        tr!("editor-source-editor"), !editable || saving || doc.conflict.is_some(),
                    ),
                ),
        ).when(!self.tex_screen(), |pane| {
            pane.child(editing::status(&doc.editor, doc.language, doc.dirty, saving, cx))
        })
    }
}

fn source_button(
    id: impl Into<SharedString>,
    label: &str,
    enabled: bool,
    cx: &Context<Workbench>,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let theme = cx.theme();
    div()
        .id(id.into())
        .px_1()
        .rounded_sm()
        .text_xs()
        .truncate()
        .when(enabled, |d| {
            d.cursor_pointer().hover(|d| d.bg(theme.secondary))
        })
        .when(!enabled, |d| d.text_color(theme.muted_foreground))
        .child(label.to_owned())
}

// The manuscript map and SyncTeX refer to saved text. Keep unchanged lines
// aligned across local insertions and deletions, using a boundary for replaced text.
fn corresponding_line(from: &str, to: &str, line: usize) -> usize {
    let diff = similar::TextDiff::configure()
        .timeout(std::time::Duration::from_millis(100))
        .diff_lines(from, to);
    let mut ends = (0, 0);
    for op in diff.ops() {
        let old = op.old_range();
        let new = op.new_range();
        if old.contains(&line) {
            return new.start + (line - old.start).min(new.len().saturating_sub(1));
        }
        ends = (old.end, new.end);
    }
    ends.1 + line.saturating_sub(ends.0)
}

fn jump_lines(
    editor: &Entity<EditorState>,
    lines: RangeInclusive<usize>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) -> RangeDecorationCollection {
    editor.update(cx, |state, cx| {
        let last_row = state.text().lines_len().saturating_sub(1);
        let first = lines.start().saturating_sub(1).min(last_row);
        let last = lines.end().saturating_sub(1).min(last_row);
        let bytes = state.text().line_start_offset(first)..state.text().line_end_offset(last);
        let position = state.text().offset_to_position(bytes.start);
        let mark = state.create_range_decorations_collection(
            vec![RangeDecoration::new(bytes).with_style(RangeDecorationStyle::Fill)],
            cx,
        );
        state.unfold_at(position, cx);
        state.set_cursor_position(position, window, cx);
        // Cursor movement locates the row in the display map, including folds.
        mark
    })
}

fn jump_offset(
    editor: &Entity<EditorState>,
    offset: usize,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) {
    editor.update(cx, |state, cx| {
        let position = state.text().offset_to_position(offset);
        state.unfold_at(position, cx);
        state.set_cursor_position(position, window, cx);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
    use std::io::Cursor;

    #[test]
    fn sync_uses_the_corresponding_line_after_local_insertions_and_deletions() {
        let saved = "opening\nremoved\npassage\nending\n";
        let local = "new\ntext\nopening\npassage\nending\n";
        assert_eq!(corresponding_line(saved, local, 2), 3);
        assert_eq!(corresponding_line(local, saved, 3), 2);
        assert_eq!(corresponding_line(saved, local, 1), 3);
        assert_eq!(corresponding_line(saved, local, 4), 5);
    }

    #[test]
    fn prepares_workspace_image_for_gpui() {
        let pixels = RgbaImage::from_pixel(2, 3, Rgba([20, 40, 60, 255]));
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(pixels)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let Ok(SourcePreview::Image(image)) = prepare_preview("target/sheet.png", png.into_inner()) else {
            panic!("expected an image preview");
        };
        assert_eq!(image.size(0).width.0, 2);
        assert_eq!(image.size(0).height.0, 3);
        assert_eq!(&image.as_bytes(0).unwrap()[..4], &[60, 40, 20, 255]);
    }

    #[test]
    fn prepares_workspace_text_and_rejects_binary() {
        let text = "fn example() {}\n";
        assert!(matches!(
            prepare_preview("example.rs", text.as_bytes().to_vec()),
            Ok(SourcePreview::Text(base, "rust", _)) if base == text
        ));
        assert!(matches!(
            prepare_preview("binary.dat", vec![0, 0xff]),
            Err(PreviewError::Unsupported)
        ));
    }
}
