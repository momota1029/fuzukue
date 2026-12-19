use crate::sizes::touch_button;

pub(super) mod diagram;
mod citations;
mod figures;
mod reader;
mod remote;
#[cfg(all(target_os = "linux", feature = "headless-shot"))]
pub(super) mod shot;
mod synctex_navigation;
mod tex;
mod workspace;
mod yumark;
mod yumark_app;
pub(super) use yumark::YumarkDrafts;

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    rc::Rc,
};

use anyhow::Context as _;
use fuzukue_rich_document::{Document, Element, Part};
use gpui_kit::{
    base::{text::TextView, Disableable as _, Selectable as _, StyledExt as _},
    component::{
        button::ButtonVariants as _,
        input::{InputEvent, Textarea, TextareaState},
        ActiveTheme as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, rgb, App, Bounds, Context, Div, Entity, Focusable as _, Hsla, MouseButton, Pixels, Point,
    Role, ScrollHandle, Task, Window,
};

use self::{diagram::Drag, workspace::Workspace};

const WIDE_WIDTH: f32 = 860.;
const INSET: f32 = 20.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pane {
    Body,
    Materials,
}

#[derive(Default)]
struct Geometry {
    blocks: HashMap<usize, (Pane, Bounds<Pixels>)>,
    diagrams: HashMap<usize, Bounds<Pixels>>,
}

type Measurements = Rc<RefCell<Geometry>>;

struct ReturnPoint {
    pane: Pane,
    offset: Point<Pixels>,
    anchor: usize,
    wide: bool,
    tabs: HashMap<String, String>,
    opened_details: HashSet<usize>,
    reader_filters: HashSet<String>,
    comparison_enabled: bool,
    focus: Option<gpui_kit::FocusHandle>,
}

struct Edit {
    id: String,
    expected: String,
    initial_value: String,
    input: Entity<TextareaState>,
    conflict: Option<String>,
}

impl Edit {
    fn is_dirty(&self, cx: &App) -> bool {
        self.input.read(cx).value().as_ref() != self.initial_value
    }

    fn replacement(&self, cx: &App) -> String {
        let mut replacement = self.input.read(cx).value().to_string();
        // The block editor normalizes line endings and can omit the final newline.
        if self.expected.contains("\r\n") {
            replacement = replacement.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        if self.expected.ends_with('\n') && !replacement.ends_with('\n') {
            replacement.push_str(if self.expected.ends_with("\r\n") {
                "\r\n"
            } else {
                "\n"
            });
        }
        replacement
    }
}

enum Origin {
    Remote(Entity<Viewer>),
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    Text { name: String, text: String },
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    Pdf(Entity<gpui_pdf::PdfView>),
}

pub(super) struct Viewer {
    bundled_app: bool,
    path: PathBuf,
    pub(super) horizontal_inset: Pixels,
    workspace: Option<Workspace>,
    remote: Option<remote::Remote>,
    read_only: bool,
    rename_pending: bool,
    document: Document,
    tex_preview: Option<tex::Preview>,
    tex_task: Option<Task<()>>,
    tex_files: HashMap<String, std::sync::Arc<tex::Input>>,
    issues: Vec<String>,
    notice: Option<String>,
    body: ScrollHandle,
    materials: ScrollHandle,
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    origin_scroll: ScrollHandle,
    geometry: Measurements,
    swapped: bool,
    collapsed: bool,
    selected: Option<String>,
    tabs: HashMap<String, String>,
    opened_details: HashSet<usize>,
    outline_open: bool,
    outline_scroll: ScrollHandle,
    outline_focus: Option<gpui_kit::FocusHandle>,
    reader_settings: reader::Settings,
    reader_comments: reader::Comments,
    reader_filters: HashSet<String>,
    comparison: reader::Comparison,
    reader_control_focus: reader::ControlFocusMap,
    highlighted_nodes: HashSet<String>,
    origin_focus: Option<gpui_kit::FocusHandle>,
    reader_focus: Option<gpui_kit::FocusHandle>,
    figures: HashMap<String, figures::Figure>,
    zoomed_figure: Option<usize>,
    pending_restore: Option<(Pane, Point<Pixels>)>,
    origin_offset: Option<Point<Pixels>>,
    pending_jump: Option<usize>,
    return_point: Option<ReturnPoint>,
    focus: Vec<usize>,
    edit: Option<Edit>,
    drag: Option<Drag>,
    origin: Option<Origin>,
    origin_task: Option<Task<()>>,
}

#[derive(Clone, Copy)]
struct Region {
    pane: Pane,
    wide: bool,
    grid: Option<usize>,
    material: bool,
}

impl Viewer {
    pub(crate) fn apps_configured() -> bool {
        yumark_app::configured()
    }

    fn from_source(path: PathBuf, horizontal_inset: Pixels, source: String) -> Self {
        let document = Document::parse(source);
        let opened_details = reader::default_open(&document);
        Self {
            path,
            horizontal_inset,
            bundled_app: false,
            workspace: None,
            remote: None,
            read_only: false,
            rename_pending: false,
            issues: issues(&document),
            document,
            tex_preview: None,
            tex_task: None,
            tex_files: HashMap::new(),
            notice: None,
            body: ScrollHandle::new(),
            materials: ScrollHandle::new(),
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            origin_scroll: ScrollHandle::new(),
            geometry: Measurements::default(),
            swapped: false,
            collapsed: false,
            selected: None,
            tabs: HashMap::new(),
            opened_details,
            outline_open: false,
            outline_scroll: ScrollHandle::new(),
            outline_focus: None,
            reader_settings: Default::default(),
            reader_comments: Default::default(),
            reader_filters: HashSet::new(),
            comparison: Default::default(),
            reader_control_focus: Default::default(),
            highlighted_nodes: HashSet::new(),
            origin_focus: None,
            reader_focus: None,
            figures: HashMap::new(),
            zoomed_figure: None,
            pending_restore: None,
            origin_offset: None,
            pending_jump: None,
            return_point: None,
            focus: Vec::new(),
            edit: None,
            drag: None,
            origin: None,
            origin_task: None,
        }
    }

    #[cfg(any(feature = "dev-relay", all(target_os = "linux", feature = "headless-shot")))]
    pub(super) fn editing_in_progress(&self, window: &mut Window, cx: &mut App) -> bool {
        self.tex_composing(cx) || self.drag.is_some() || self.edit.is_some()
            || self.workspace.as_ref().and_then(Workspace::source_input)
                .is_some_and(|input| crate::composing(input, window, cx))
    }

    pub(super) fn has_unsaved_changes(&self, cx: &App) -> bool {
        self.source_is_dirty(cx) || self.edit.as_ref().is_some_and(|edit| edit.is_dirty(cx))
    }

    pub(super) fn tab_focus(&self, cx: &App) -> Option<gpui_kit::FocusHandle> {
        if let Some(focus) = self.located_source_focus(cx) {
            return Some(focus);
        }
        if self.reading_only() {
            self.reader_focus.clone()
        } else {
            self.edit_focus(cx)
        }
    }

    pub(super) fn edit_focus(&self, cx: &App) -> Option<gpui_kit::FocusHandle> {
        if let Some(focus) = self.app_focus() {
            return Some(focus);
        }
        self.workspace
            .as_ref()
            .and_then(Workspace::source_input)
            .map(|input| input.read(cx).focus_handle(cx))
            .or_else(|| self.tex_focus(cx))
            .or_else(|| {
                self.edit
                    .as_ref()
                    .map(|edit| edit.input.read(cx).focus_handle(cx))
            })
    }

    fn wide(&self, window: &Window) -> bool {
        let available = window.viewport_size().width - self.horizontal_inset;
        !self.read_only && available - self.reference_width(available) >= px(WIDE_WIDTH)
    }

    fn reference_width(&self, available: Pixels) -> Pixels {
        self.workspace
            .as_ref()
            .map_or(px(0.), |workspace| workspace.reference_width(available))
    }

    fn scroll(&self, pane: Pane) -> &ScrollHandle {
        match pane {
            Pane::Body => &self.body,
            Pane::Materials => &self.materials,
        }
    }

    fn jump(&mut self, id: &str, anchor: Option<usize>, window: &Window, cx: &mut Context<Self>) {
        let Some(target) = self.document.by_id(id) else {
            let mut args = fuzukue_i18n::FluentArgs::new();
            args.set("id", id);
            self.notice = Some(self.locale().format("editor-reference-missing", &args));
            cx.notify();
            return;
        };
        if let Some(anchor) = anchor {
            let pane = self
                .geometry
                .borrow()
                .blocks
                .get(&anchor)
                .map_or(Pane::Body, |entry| entry.0);
            self.return_point = Some(ReturnPoint {
                pane,
                offset: self.scroll(pane).offset(),
                anchor,
                wide: self.wide(window),
                tabs: self.tabs.clone(),
                opened_details: self.opened_details.clone(),
                reader_filters: self.reader_filters.clone(),
                comparison_enabled: self.comparison.enabled,
                focus: window.focused(cx),
            });
        }
        let target_start = target.range.start;
        if self.document.elements().iter().any(|container| {
            container.range.contains(&target_start) && !self.reader_matches(container)
        }) {
            self.reader_filters.clear();
            self.comparison.enabled = false;
        }
        for container in self.document.elements() {
            if reader::foldable(container) && container.content_range.contains(&target_start) {
                self.opened_details.insert(container.range.start);
            }
            if let Some(tabs) = self.document.tabs(container) {
                if let Some(tab) = tabs.iter().find(|tab| tab.range.contains(&target_start)) {
                    self.tabs.insert(
                        container.id().unwrap().to_owned(),
                        tab.id().unwrap().to_owned(),
                    );
                }
            }
        }
        self.collapsed = false;
        self.selected = Some(id.into());
        self.pending_jump = Some(if matches!(target.name.as_str(), "node" | "edge") {
            self.document
                .elements()
                .into_iter()
                .find(|element| {
                    element.name == "mechanism" && element.content_range.contains(&target_start)
                })
                .map_or(target_start, |element| element.range.start)
        } else {
            target_start
        });
        self.notice = None;
        cx.notify();
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.return_point.take() {
            self.tabs = previous.tabs;
            self.opened_details = previous.opened_details;
            self.reader_filters = previous.reader_filters;
            self.comparison.enabled = previous.comparison_enabled;
            if let Some(focus) = previous.focus {
                focus.focus(window, cx);
            }
            if previous.wide == self.wide(window) {
                self.pending_restore = Some((previous.pane, previous.offset));
                self.pending_jump = None;
            } else {
                self.pending_jump = Some(previous.anchor);
            }
        }
        self.selected = None;
        cx.notify();
    }

    fn update_document(&mut self, source: String) {
        self.document = Document::parse(source);
        self.tex_preview = None;
        self.tex_task = None;
        self.issues = issues(&self.document);
        self.selected = None;
        self.pending_jump = None;
        self.return_point = None;
        self.opened_details = reader::default_open(&self.document);
        self.reader_filters.clear();
        self.comparison = Default::default();
        self.reader_control_focus.get_mut().clear();
        self.highlighted_nodes.clear();
        self.origin_focus = None;
        self.figures.clear();
        self.zoomed_figure = None;
        self.focus.clear();
    }

    fn edit_block(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading_only() || self.saving() {
            return;
        }
        let Some(element) = self.document.by_id(id) else {
            return;
        };
        let expected = element.raw(&self.document.source).to_owned();
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx);
            input.set_value(expected.clone(), window, cx);
            input
        });
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.hide_comparison();
                cx.notify();
            }
        }).detach();
        input.focus_handle(cx).focus(window, cx);
        self.edit = Some(Edit {
            id: id.into(),
            expected,
            initial_value: input.read(cx).value().to_string(),
            input,
            conflict: None,
        });
        self.notice = None;
        cx.notify();
    }

    fn save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        if self.remote.is_none() {
            self.save_fixture_edit(cx);
            return;
        }
        if self.saving() {
            return;
        }
        let Some(edit) = &self.edit else { return };
        let replacement = edit.replacement(cx);
        match self.document.replace(&edit.id, &edit.expected, &replacement) {
            Ok(text) => self.save_text(text, remote::Save::Block {
                value: edit.input.read(cx).value().to_string(), replacement,
            }, window, cx),
            Err(error) => {
                self.notice = Some(error);
                cx.notify();
            }
        }
    }

    fn scroll_body_line(
        &mut self, event: &gpui_kit::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(down) = super::plain_arrow(event) else { return };
        if !self.reading_only() || self.origin.is_some() || self.edit.is_some()
            || window.has_active_dialog(cx) || window.has_marked_text(cx)
        {
            return;
        }
        self.scroll_preview_line(down,window);
        cx.stop_propagation();
        cx.notify();
    }

    fn scroll_preview_line(&self, down: bool, window: &Window) -> bool {
        let mut offset = self.body.offset();
        let before = offset.y;
        let line = window.line_height();
        offset.y =
            (offset.y + if down { -line } else { line }).clamp(-self.body.max_offset().y, px(0.));
        self.body.set_offset(offset);
        offset.y != before
    }

    fn focus_reader(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reader_focus
            .get_or_insert_with(|| cx.focus_handle())
            .focus(window, cx);
    }

    fn close_origin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.origin_task = None;
        if let Some(offset) = self.origin_offset.take() {
            self.pending_restore = Some((Pane::Body, offset));
        }
        if let Some(focus) = self.origin_focus.take() {
            focus.focus(window, cx);
        }
        match self.origin.take() {
            Some(Origin::Remote(view)) => view.update(cx, |view, cx| view.release_tab(window, cx)),
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            Some(Origin::Pdf(pdf)) => pdf.update(cx, |pdf, cx| pdf.release(window, cx)),
            _ => {}
        }
        cx.notify();
    }

    fn open_origin(&mut self, origin: &str, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        if self.remote.is_none() {
            self.open_fixture_origin(origin, cx);
            return;
        }
        self.close_origin(window, cx);
        self.origin_focus = window.focused(cx);
        self.origin_offset = Some(self.body.offset());
        let remote = self.remote.as_ref().unwrap();
        let mut locator = remote.file.locator.clone();
        let address = remote.address;
        let locale = remote.locale;
        let (relative, fragment) = origin.split_once('#').unwrap_or((origin, ""));
        let relative = relative.to_owned();
        let fragment = fragment.to_owned();
        let origin = origin.to_owned();
        let settings = self.reader_settings;
        let inset = self.horizontal_inset;
        self.notice = None;
        self.origin_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = async {
                locator.relative_path = sibling_path(&locator.relative_path, relative.as_str())
                    .context(locale.text("fuzukue-client-original-invalid-path"))?;
                crate::document_content::DocumentFile::resolve(address, locator).await
            }.await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.origin_task = None;
                match result {
                    Ok(file) => {
                        let view = Self::read_only_file(address, file, locale, Some(fragment), window, cx);
                        view.update(cx, |view, cx| {
                            view.reader_settings = settings;
                            view.horizontal_inset = inset;
                            if view.document.reader().is_some() {
                                view.focus_reader(window, cx);
                            }
                        });
                        this.origin = Some(Origin::Remote(view));
                    }
                    Err(error) => this.notice = Some(format!("{} {origin} ({error})",
                        locale.text("fuzukue-client-original-unavailable"))),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn markdown(&self, range: Range<usize>, anchor: usize, cx: &Context<Self>) -> TextView {
        let view = cx.weak_entity();
        let source = &self.document.source[range.clone()];
        TextView::markdown(format!("rich-markdown-{}", range.start), source.to_owned())
            .when(self.document.reader().is_some(), |text| text.keyboard_links(&self.body))
            .markdown_extensions(crate::math_render::extensions().raw_html(false))
            .on_link_click(move |url, _, window, cx| {
                if let Some(id) = url.strip_prefix('#') {
                    view.update(cx, |view, cx| view.jump(id, Some(anchor), window, cx))
                        .ok();
                } else if let Some(target) = url.strip_prefix("reader:") {
                    view.update(cx, |view, cx| view.open_reader_target(target, anchor, window, cx))
                        .ok();
                } else if reader::html_reference(url) {
                    view.update(cx, |view, cx| {
                        if view.document.reader().is_some() {
                            view.reader_target_unavailable(url, cx);
                        } else {
                            cx.open_url(url);
                        }
                    })
                    .ok();
                } else {
                    cx.open_url(url);
                }
            })
    }

    fn block_id(&self, element: &Element) -> Option<String> {
        element
            .id()
            .filter(|id| self.document.by_id(id).is_some())
            .map(str::to_owned)
    }

    fn part(
        &self,
        part: Part<'_>,
        region: Region,
        anchor: Option<usize>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        match part {
            Part::Element(element) => Some(self.element(element, region, cx)),
            Part::Opaque(range) => Some(raw(&self.document.source[range], cx)),
            Part::Markdown(range) if !self.document.source[range.clone()].trim().is_empty() => {
                let key = range.start;
                let body = div()
                    .min_w_0()
                    .child(self.markdown(range, anchor.unwrap_or(key), cx));
                Some(measure(body, key, region.pane, &self.geometry))
            }
            Part::Markdown(_) => None,
        }
    }

    fn children(&self, element: &Element, region: Region, cx: &Context<Self>) -> Div {
        let mut content = column();
        let mut anchors = Vec::new();
        for part in self.document.parts(element.content_range.clone(), &element.children) {
            if let Part::Element(anchor) = &part {
                if element.name == "reader" && anchor.name == "views" {
                    continue;
                }
                if anchor.name == "anchor" {
                    anchors.push(self.element(anchor, region, cx));
                    continue;
                }
                if !self.reader_matches(anchor) {
                    continue;
                }
            }
            if let Some(child) = self.part(part, region, Some(element.range.start), cx) {
                content = if anchors.is_empty() {
                    content.child(child)
                } else {
                    content.child(div().flex().flex_col().min_w_0()
                        .children(anchors.drain(..)).child(child))
                };
            }
        }
        content.children(anchors)
    }

    fn grid(&self, element: &Element, region: Region, cx: &Context<Self>) -> Div {
        let parts = self
            .document
            .parts(element.content_range.clone(), &element.children);
        let cells = match element.children.as_slice() {
            [left, right]
                if region.wide
                    && !region.material
                    && region.grid.is_none()
                    && left.name == "cell"
                    && right.name == "cell"
                    && parts.into_iter().all(|part| match part {
                        Part::Element(_) => true,
                        Part::Markdown(range) => self.document.source[range].trim().is_empty(),
                        Part::Opaque(_) => false,
                    }) =>
            {
                [left, right]
            }
            _ => return self.children(element, region, cx),
        };
        let [left, right] = grid_weights(attr(element, "columns"));
        let gap = attr(element, "gap")
            .and_then(|value| value.strip_suffix("px"))
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| (0. ..=48.).contains(value))
            .unwrap_or(12.);
        let region = Region {
            grid: Some(element.range.start),
            ..region
        };
        div()
            .flex()
            .items_start()
            .gap(px(gap))
            .child(
                self.element(cells[0], region, cx)
                    .flex_basis(px(0.))
                    .flex_grow(left)
                    .min_w(px(200.)),
            )
            .child(
                self.element(cells[1], region, cx)
                    .flex_basis(px(0.))
                    .flex_grow(right)
                    .min_w(px(180.)),
            )
    }

    fn element(&self, element: &Element, region: Region, cx: &Context<Self>) -> Div {
        if !self.reader_matches(element) {
            return div();
        }
        let key = element.range.start;
        let id = self.block_id(element);
        let selected = id.is_some() && id == self.selected;
        let theme = cx.theme();
        let mut block = match element.name.as_str() {
            "markdown" => {
                let source = attr(element, "origin");
                let verification = attr(element, "verification");
                let mut body = column().gap_2();
                if region.material || source.is_some() || verification.is_some() {
                    body = body
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .bg(theme.background)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(id.as_deref().map(str::to_owned).unwrap_or_else(|| self.locale().text("editor-material").to_owned())),
                                )
                                .when(verification == Some("unverified"), |row| {
                                    row.child(
                                        div()
                                            .text_xs()
                                            .text_color(diagram::evidence_color("unverified", cx))
                                            .child(self.locale().text("editor-conversion-unverified")),
                                    )
                                }),
                        );
                }
                body = body.child(self.children(element, region, cx));
                if let Some(origin) = source {
                    let origin = origin.to_owned();
                    body =
                        body.child(
                            div().flex().child(
                                touch_button(format!("origin-{key}"))
                                    .label(format!("{} · {origin}", self.locale().text("editor-original")))
                                    .outline()
                                    .compact()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_origin(&origin, window, cx)
                                    })),
                            ),
                        );
                }
                if let Some(id) = id.filter(|_| !self.reading_only()) {
                    body = body.child(
                        div().flex().justify_end().child(
                            touch_button(format!("edit-{id}"))
                                .label(self.locale().text("editor-edit-block"))
                                .ghost()
                                .compact()
                                .text_color(theme.muted_foreground)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.edit_block(&id, window, cx)
                                })),
                        ),
                    );
                }
                body
            }
            "tabs" => {
                if let Some(tabs) = self.document.tabs(element) {
                    let tabs_id = element.id().unwrap().to_owned();
                    let active = self
                        .tabs
                        .get(&tabs_id)
                        .and_then(|id| tabs.iter().find(|tab| tab.id() == Some(id)))
                        .unwrap_or(&tabs[0]);
                    let mut buttons = div().flex().flex_wrap().gap(crate::sizes::TARGET_GAP);
                    for tab in tabs {
                        let tab_id = tab.id().unwrap().to_owned();
                        let container_id = tabs_id.clone();
                        let button = touch_button(format!("tab-{tab_id}"))
                            .label(attr(tab, "label").unwrap().to_owned())
                            .selected(tab.id() == active.id())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tabs.insert(container_id.clone(), tab_id.clone());
                                cx.notify();
                            }));
                        buttons = buttons.child(if tab.id() == active.id() {
                            button.outline()
                        } else {
                            button.ghost()
                        });
                    }
                    let mut content = self.children(active, region, cx);
                    if active.id() == self.selected.as_deref() {
                        content = content.border_2().border_color(accent(cx)).rounded_md();
                    }
                    column().gap_2().child(buttons).child(measure(
                        content,
                        active.range.start,
                        region.pane,
                        &self.geometry,
                    ))
                } else {
                    raw(element.raw(&self.document.source), cx)
                }
            }
            "grid" => self.grid(element, region, cx),
            "focus" => self
                .children(element, region, cx)
                .border_l_2()
                .pl_3()
                .border_color(if self.focus.contains(&key) {
                    accent(cx)
                } else {
                    theme.border
                }),
            "sticky" => {
                let grid = attr(element, "within").and_then(|id| self.document.by_id(id));
                let target = attr(element, "target").and_then(|id| self.document.by_id(id));
                let child = self.children(element, region, cx);
                let grid = grid.filter(|grid| {
                    region.grid == Some(grid.range.start)
                        && target.is_some_and(|target| {
                            target.name == "mechanism"
                                && element.content_range.contains(&target.range.start)
                        })
                });
                if let Some(grid) = grid {
                    div().min_w_0().child(Sticky {
                        inner: child.into_any_element(),
                        grid: grid.range.start,
                        geometry: self.geometry.clone(),
                        scroll: self.scroll(region.pane).clone(),
                    })
                } else {
                    child
                }
            }
            "mechanism" => self.mechanism(element, region, cx),
            "section" => self.reader_section(element, region, cx),
            "details" => self.reader_details(element, region, cx),
            "figure" => self.reader_figure(element, region, cx),
            "views" => self.reader_views(element, cx),
            "filters" => self.reader_filter_controls(element, cx),
            "tags" => self.reader_tags(element, cx),
            "anchor" => div(),
            "reader" | "cell" | "materials" => self.children(element, region, cx),
            _ => raw(element.raw(&self.document.source), cx),
        };
        if selected {
            block = block.border_2().border_color(accent(cx)).rounded_md();
        }
        measure(block, key, region.pane, &self.geometry)
    }

    fn sync_layout(&mut self, rendered_jump: Option<usize>, cx: &mut Context<Self>) {
        let geometry = self.geometry.borrow();
        let mut redraw = false;
        if self.origin.is_none() {
            if let Some((pane, offset)) = self.pending_restore.take() {
                self.scroll(pane).set_offset(offset);
                redraw = true;
            }
        }
        if let Some(key) = rendered_jump.filter(|key| self.pending_jump == Some(*key)) {
            self.pending_jump = None;
            if let Some((pane, bounds)) = geometry.blocks.get(&key) {
                let scroll = self.scroll(*pane);
                let mut offset = scroll.offset();
                offset.y = (offset.y + scroll.bounds().top() + px(INSET) - bounds.top())
                    .clamp(-scroll.max_offset().y, px(0.));
                scroll.set_offset(offset);
                redraw = true;
            } else {
                self.notice = Some(self.locale().text("editor-reference-hidden").into());
                redraw = true;
            }
        }

        let mut focus = Vec::new();
        for element in self.document.elements() {
            let key = element.range.start;
            let Some((pane, bounds)) = geometry.blocks.get(&key) else {
                continue;
            };
            let viewport = self.scroll(*pane).bounds();
            match element.name.as_str() {
                "focus" if bounds.bottom() > viewport.top() && bounds.top() < viewport.bottom() => {
                    focus.push(key);
                }
                _ => {}
            }
        }
        drop(geometry);
        if self.focus != focus {
            self.focus = focus;
            redraw = true;
        }
        if redraw {
            cx.notify();
        }
    }

    fn materials_toolbar(&self, wide: bool, cx: &Context<Self>) -> Div {
        let collapsed = self.collapsed;
        div()
            .flex()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .child(div().font_semibold().child(self.locale().text("editor-materials")))
            .child(
                div()
                    .flex()
                    .gap(crate::sizes::TARGET_GAP)
                    .child(
                        touch_button("materials-toggle")
                            .label(if collapsed { self.locale().text("editor-expand") } else { self.locale().text("editor-collapse") })
                            .ghost()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.collapsed = !this.collapsed;
                                cx.notify();
                            })),
                    )
                    .when(wide, |row| {
                        row.child(
                            touch_button("materials-swap")
                                .label(self.locale().text("editor-swap-sides"))
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.swapped = !this.swapped;
                                    cx.notify();
                                })),
                        )
                    }),
            )
    }

    fn content(&self, wide: bool, reader_grid: bool, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let mut body = column().p(px(INSET));
        if self.document.reader().is_some() {
            body = self.reader_body_style(body, cx);
        }
        let mut materials = column().p(px(INSET));
        let mut has_materials = false;

        for part in self
            .document
            .parts(0..self.document.source.len(), &self.document.elements)
        {
            if let Part::Element(element) = &part {
                if element.name == "materials" {
                    let region = Region {
                        pane: if wide { Pane::Materials } else { Pane::Body },
                        wide,
                        grid: None,
                        material: true,
                    };
                    if !has_materials {
                        if !wide {
                            body = body.child(self.materials_toolbar(wide, cx));
                        }
                    }
                    has_materials = true;
                    if !self.collapsed {
                        let mut section = column();
                        if let Some(title) = attr(element, "title") {
                            section = section.child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(title.to_owned()),
                            );
                        }
                        let section = section.child(self.element(element, region, cx));
                        if wide {
                            materials = materials.child(section);
                        } else {
                            body = body.child(section);
                        }
                    }
                    continue;
                }
            }
            let region = Region {
                pane: Pane::Body,
                wide: if self.document.reader().is_some() { reader_grid } else { wide },
                grid: None,
                material: false,
            };
            body = body.children(self.part(part, region, None, cx));
        }
        let body = div()
            .id("rich-body")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .when(self.document.reader().is_some(), |body| {
                body.overflow_x_hidden().restrict_scroll_to_axis()
            })
            .track_scroll(&self.body)
            .when(self.reading_only(), |body| {
                body.focusable().on_key_down(cx.listener(Self::scroll_body_line))
            })
            .when(self.reader_review_toolbar(), |body| {
                body.on_mouse_up(MouseButton::Left, cx.listener(|_, _, window, cx| {
                    let viewer = cx.weak_entity();
                    window.defer(cx, move |window, cx| {
                        viewer.update(cx, |this, cx| this.reader_prepare_comment(window, cx)).ok();
                    });
                }))
            })
            .child(body);
        if !wide || !has_materials {
            return div().flex().flex_1().min_h_0().min_w_0().child(body);
        }
        let materials = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(315.))
            .min_h_0()
            .h_full()
            .bg(theme.muted)
            .child(
                div()
                    .flex_none()
                    .px(px(INSET))
                    .pt(px(INSET))
                    .child(self.materials_toolbar(wide, cx)),
            )
            .child(
                div()
                    .id("rich-materials")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.materials)
                    .child(materials),
            );
        let divider = div().w(px(1.)).h_full().bg(theme.border);
        let row = div().flex().flex_1().min_h_0().min_w_0();
        if self.swapped {
            row.child(materials).child(divider).child(body)
        } else {
            row.child(body).child(divider).child(materials)
        }
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.workspace.is_some() && self.remote.as_ref().is_some_and(|r| r.pdf.is_none()) {
            if let Some(source) = self.located_source(cx) {
                return div().size_full().bg(cx.theme().background).child(source);
            }
        }
        if self.bundled_app {
            // The source is a bundled resource, never a file in the user's project.
            let width = window.viewport_size().width - self.horizontal_inset;
            let w = self.workspace.as_ref().unwrap();
            return div().flex().flex_col().size_full().bg(cx.theme().background)
                .when_some(w.yumark_app.as_ref(), |d, app| {
                    d.child(app.active().pane(w.locale, width, div().id("app-no-source"), cx))
                });
        }
        self.enable_citations(cx);
        let available = window.viewport_size().width - self.horizontal_inset;
        let reference_width = self.reference_width(available);
        let editor_width = available - reference_width;
        let source_editor = self.source_editor(editor_width, window, cx);
        let wide = self.wide(window);
        self.geometry = Measurements::default();
        let theme = cx.theme();
        let file_name = super::tabs::file_name(&self.path);
        let viewer = cx.weak_entity();
        let reader = self.document.reader();
        let reader_wide = self.reader_wide(window);
        if reader.is_some() && (!reader_wide || self.reader_review_toolbar()) && self.outline_focus.is_none() {
            self.outline_focus = Some(cx.focus_handle());
        }
        let reader_grid = window.viewport_size().width - self.horizontal_inset
            - if reader_wide && !self.reader_review_toolbar() { px(215.) } else { px(0.) } >= px(700.);
        let header = div()
            .id("rich-reader-header")
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(theme.border)
            .when(self.origin.is_none() && (reader.is_some() || (self.workspace.is_none() && !self.read_only)), |row| {
                let title = reader
                    .and_then(|reader| attr(reader, "title"))
                    .filter(|title| !title.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or(file_name);
                row.child(
                    div()
                        .id("rich-document-title")
                        .role(Role::Heading)
                        .aria_level(1)
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(title),
                )
            })
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_wrap()
                    .gap_2()
                    .when(reader.is_some() && self.origin.is_none() && (!reader_wide || self.reader_review_toolbar()) && !self.reader_outline().is_empty(), |row| {
                        row.child(self.reader_outline_button(cx))
                    })
                    .when(
                        self.origin.is_none()
                            && reader.is_some_and(|reader| matches!(attr(reader, "controls"), Some("true" | "review"))),
                        |row| row.children(self.reader_controls(cx)).children(self.reader_add_comment_button(cx)),
                    )
                    .when(
                        self.return_point.is_some() && self.origin.is_none(),
                        |row| {
                            row.child(
                                touch_button("rich-back")
                                    .label(self.locale().text("editor-back-to-reference"))
                                    .outline()
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.back(window, cx)),
                                    ),
                            )
                        },
                    )
                    .when(self.origin.is_some() || self.origin_task.is_some(), |row| {
                        row.child(
                            touch_button("close-original")
                                .label(self.locale().text(if reader.is_some() {
                                    "editor-back-to-reference"
                                } else {
                                    "editor-close-original"
                                }))
                                .outline()
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.close_origin(window, cx)
                                    }),
                                ),
                        )
                    }),
            );
        let rendered_jump = self.pending_jump;
        let geometry = self.geometry.clone();
        let mut root = div()
            .when(self.reading_only(), |root| {
                let focus = self.reader_focus.get_or_insert_with(|| cx.focus_handle());
                root.track_focus(focus).on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                    if this.reader_focus.as_ref().is_some_and(|focus| focus.is_focused(window)) {
                        this.scroll_body_line(event, window, cx);
                    }
                    let stroke = &event.keystroke;
                    let modifiers = &stroke.modifiers;
                    if stroke.key != "left" || !modifiers.alt || modifiers.control || modifiers.shift || modifiers.platform {
                        return;
                    }
                    if this.origin.is_some() || this.origin_task.is_some() {
                        this.close_origin(window, cx);
                    } else if this.return_point.is_some() {
                        this.back(window, cx);
                    } else {
                        return;
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }))
            })
            .on_children_prepainted(move |_, window, cx| {
                let viewer = viewer.clone();
                let geometry = geometry.clone();
                window.defer(cx, move |window, cx| {
                    viewer
                        .update(cx, |this, cx| {
                            if Rc::ptr_eq(&this.geometry, &geometry) {
                                this.sync_layout(rendered_jump, cx);
                                this.load_visible_figures(window, cx);
                            }
                        })
                        .ok();
                });
            })
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .when(self.workspace.is_some() && !self.app_in_foreground(), |root| {
                root.child(self.workspace_toolbar(editor_width, cx))
            })
            .when(
                (reader.is_some() && self.origin.is_none())
                    || (reader.is_none() && self.workspace.is_none() && !self.read_only)
                    || self.return_point.is_some()
                    || self.origin.is_some() || self.origin_task.is_some(),
                |root| root.child(header),
            )
            .when(
                self.origin.is_none() && self.reader_review_toolbar() && self.outline_open,
                |root| root.child(self.reader_outline_panel(false, cx)),
            )
            .when_some(
                reader.filter(|_| self.origin.is_none()).and_then(|reader| {
                    reader.children.iter().find(|element| element.name == "views")
                }),
                |root, views| root.child(div().px_3().py_2().border_b_1()
                    .border_color(theme.border).child(self.reader_views(views, cx))),
            );
        for notice in [self.workspace_notice(), self.notice.as_deref()]
            .into_iter()
            .chain(self.remote_notices(self.workspace.is_none() || !self.is_editable_text()))
            .flatten()
        {
            root = root.child(
                div()
                    .px_3()
                    .py_2()
                    .bg(theme.muted)
                    .text_sm()
                    .child(notice.to_owned()),
            );
        }
        if let Some(actions) = self.conflict_actions(cx) {
            root = root.child(actions);
        }
        if source_editor.is_none() && !self.is_tex() && !self.is_source_format() && !self.issues.is_empty() {
            root = root.child(
                div()
                    .id("rich-diagnostics")
                    .max_h(px(100.))
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .bg(theme.muted)
                    .text_sm()
                    .children(self.issues.iter().cloned().map(|issue| div().child(issue))),
            );
        }
        if let Some(body) = self.remote_body(cx) {
            root = root.child(div().flex_1().min_h_0().overflow_hidden().child(body));
        } else if let Some(editor) = source_editor {
            root = if let Some(app) = self.workspace.as_ref().and_then(|w| w.yumark_app.as_ref()) {
                root.child(app.active().pane(self.locale(), editor_width, editor, cx))
            } else if let Some(preview) = self.workspace.as_ref().and_then(|w| w.yumark.as_ref()) {
                // Keep the native input mounted behind the full paper. It owns
                // the only selection, undo history and input method session.
                root.child(div().relative().flex().flex_1().min_h_0().min_w_0()
                    .child(editor.when(preview.paper_only(), |e| {
                        e.flex_none().w(gpui_kit::relative(0.5))
                    }))
                    .child(preview.pane(self.locale(), cx)))
            } else {
                root.child(editor)
            };
        } else if let Some(edit) = &self.edit {
            let mut args = fuzukue_i18n::FluentArgs::new();
            args.set("id", edit.id.as_str());
            let locale = self.locale();
            root = root.child(
                column()
                    .flex_1()
                    .min_h_0()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .child(div().flex().gap_2()
                        .child(div().min_w_0().truncate().font_semibold()
                            .child(locale.format("editor-block-title", &args)))
                        .when(edit.is_dirty(cx), |line| line.child(
                            div().flex_none().text_sm().text_color(theme.muted_foreground)
                                .child(locale.text("editor-unsaved"))
                        )))
                    .when_some(edit.conflict.as_deref(), |panel, diff| {
                        panel.child(
                            div()
                                .id("rich-edit-conflict")
                                .max_h(px(180.))
                                .overflow_y_scroll()
                                .child(raw(diff, cx)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(super::fonts::prose_editor(
                                Textarea::new(&edit.input)
                                    .aria_label(locale.text("editor-edit-block"))
                                    .h_full()
                                    .line_height(gpui_kit::relative(1.75)), 1., cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                touch_button("save-rich-block")
                                    .label(self.locale().text(if self.saving() {
                                        "fuzukue-client-document-saving"
                                    } else {
                                        "fuzukue-client-document-save-block"
                                    }))
                                    .disabled(self.saving() || self.rename_pending)
                                    .primary()
                                    .on_click(cx.listener(|this, _, window, cx| this.save_edit(window, cx))),
                            )
                            .child(
                                touch_button("cancel-rich-edit")
                                    .label(self.locale().text("fuzukue-client-folder-cancel"))
                                    .disabled(self.saving())
                                    .ghost()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.edit = None;
                                        this.notice = None;
                                        this.apply_latest_if_clean(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        } else if let Some(origin) = &self.origin {
            root = root.child(match origin {
                Origin::Remote(view) => div().flex_1().min_h_0().child(view.clone()).into_any_element(),
                #[cfg(all(target_os = "linux", feature = "headless-shot"))]
                Origin::Pdf(view) => div()
                    .flex_1()
                    .min_h_0()
                    .child(view.clone())
                    .into_any_element(),
                #[cfg(all(target_os = "linux", feature = "headless-shot"))]
                Origin::Text { name, text } => div()
                    .id("original-text")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.origin_scroll)
                    .p_4()
                    .child(div().font_semibold().mb_3().child(name.clone()))
                    .child(raw(text, cx))
                    .into_any_element(),
            });
        } else if self.is_tex() {
            root = root.child(self.tex_preview(window, cx));
        } else {
            let content = self.content(wide, reader_grid, cx);
            root = root.child(if reader.is_some() {
                if self.reader_review_toolbar() {
                    content
                } else {
                    self.reader_frame(content, reader_wide, cx)
                }
            } else {
                content
            });
        }

        let document = root
            .when(self.origin.is_none() && self.reader_review_toolbar(), |root| {
                root.children(self.reader_comment_panel(cx))
            })
            .id("rich-document")
            .on_mouse_move(
                cx.listener(|this, event: &gpui_kit::MouseMoveEvent, _, cx| {
                    this.drag_node(event.position, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.finish_drag(window, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.finish_drag(window, cx)),
            );
        div()
            .flex()
            .size_full()
            .when(reference_width == px(0.), |row| row.flex_col())
            .child(div().flex_1().min_w_0().min_h_0().size_full().child(document))
            .children(self.reference_pane(reference_width, cx))
    }
}

fn sibling_path(path: &str, relative: &str) -> Option<String> {
    let (prefix, root_parts) = if path.starts_with("//") {
        ("//", 2) // UNC server and share
    } else if path.starts_with('/') {
        ("/", 0)
    } else if path.as_bytes().get(1..3) == Some(b":/") {
        ("", 1) // Windows drive
    } else {
        ("", 0)
    };
    let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
    let mut parts = parent.split('/').filter(|part| !part.is_empty()).collect::<Vec<_>>();
    for part in relative.split('/') {
        match part {
            "." => {}
            ".." if parts.len() > root_parts => { parts.pop(); }
            ".." | "" => return None,
            _ if part.contains(['\\', '\0']) => return None,
            _ => parts.push(part),
        }
    }
    (parts.len() > root_parts).then(|| format!("{prefix}{}", parts.join("/")))
}

fn original_lines(origin: &str, text: String) -> String {
    let (_, lines) = fuzukue_view::parse_file_ref(origin);
    if let Some(lines) = lines {
        let first = lines.start().saturating_sub(1);
        let count = lines.end().saturating_sub(first);
        text.lines()
            .skip(first)
            .take(count)
            .enumerate()
            .map(|(index, line)| format!("{:>4}  {line}", first + index + 1))
            .collect::<Vec<_>>()
            .join("\n")
    } else {
        text
    }
}

fn issues(document: &Document) -> Vec<String> {
    document
        .diagnostics
        .iter()
        .map(|issue| format!("Line {} · {}", issue.line, issue.message))
        .chain(
            document
                .missing_references()
                .into_iter()
                .map(|(line, id)| format!("Line {line} · Missing reference #{id}")),
        )
        .collect()
}

fn attr<'a>(element: &'a Element, name: &str) -> Option<&'a str> {
    element.attributes.get(name).map(String::as_str)
}

pub(super) fn accent(cx: &App) -> Hsla {
    rgb(if cx.theme().is_dark() {
        0x8cc5ff
    } else {
        0x2368a2
    })
    .into()
}

fn column() -> Div {
    div().flex().flex_col().min_w_0().gap_4()
}

// Record parent bounds before prepainting children, so sticky children use the
// current frame's grid bounds and scroll offset.
struct Measured {
    inner: gpui_kit::AnyElement,
    key: usize,
    pane: Pane,
    geometry: Measurements,
}

struct Sticky {
    inner: gpui_kit::AnyElement,
    grid: usize,
    geometry: Measurements,
    scroll: ScrollHandle,
}

macro_rules! element_wrapper {
    ($name:ident, $prepaint:expr) => {
        impl gpui_kit::IntoElement for $name {
            type Element = Self;
            fn into_element(self) -> Self {
                self
            }
        }

        impl gpui_kit::Element for $name {
            type RequestLayoutState = ();
            type PrepaintState = ();
            fn id(&self) -> Option<gpui_kit::ElementId> {
                None
            }
            fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
                None
            }
            fn request_layout(
                &mut self,
                _: Option<&gpui_kit::GlobalElementId>,
                _: Option<&gpui_kit::InspectorElementId>,
                window: &mut Window,
                cx: &mut App,
            ) -> (gpui_kit::LayoutId, ()) {
                (self.inner.request_layout(window, cx), ())
            }
            fn prepaint(
                &mut self,
                _: Option<&gpui_kit::GlobalElementId>,
                _: Option<&gpui_kit::InspectorElementId>,
                bounds: Bounds<Pixels>,
                _: &mut (),
                window: &mut Window,
                cx: &mut App,
            ) {
                ($prepaint)(self, bounds, window, cx);
            }
            fn paint(
                &mut self,
                _: Option<&gpui_kit::GlobalElementId>,
                _: Option<&gpui_kit::InspectorElementId>,
                _: Bounds<Pixels>,
                _: &mut (),
                _: &mut (),
                window: &mut Window,
                cx: &mut App,
            ) {
                self.inner.paint(window, cx);
            }
        }
    };
}

element_wrapper!(Measured, |this: &mut Measured, bounds, window, cx| {
    this.geometry
        .borrow_mut()
        .blocks
        .insert(this.key, (this.pane, bounds));
    this.inner.prepaint(window, cx);
});

element_wrapper!(Sticky, |this: &mut Sticky,
                          bounds: Bounds<Pixels>,
                          window: &mut Window,
                          cx| {
    let grid = this.geometry.borrow().blocks.get(&this.grid).copied();
    let offset = grid.map_or(px(0.), |(_, grid)| {
        let limit = (grid.bottom() - bounds.bottom()).max(px(0.));
        (this.scroll.bounds().top() + px(INSET) - bounds.top()).clamp(px(0.), limit)
    });
    window.with_element_offset(gpui_kit::point(px(0.), offset), |window| {
        this.inner.prepaint(window, cx);
    });
});

fn measure(content: Div, key: usize, pane: Pane, geometry: &Measurements) -> Div {
    div().min_w_0().child(Measured {
        inner: content.into_any_element(),
        key,
        pane,
        geometry: geometry.clone(),
    })
}

pub(super) fn raw(text: &str, cx: &App) -> Div {
    div()
        .min_w_0()
        .p_2()
        .bg(cx.theme().muted)
        .font_family("monospace")
        .text_sm()
        .children(
            text.lines()
                .map(|line| div().child(if line.is_empty() { " " } else { line }.to_owned())),
        )
}

fn grid_weights(value: Option<&str>) -> [f32; 2] {
    let mut parts = value.unwrap_or("").split_whitespace();
    let valid_weight = |part: &str| {
        part.strip_suffix("fr")?
            .parse::<f32>()
            .ok()
            .filter(|weight| (0.1..=10.).contains(weight))
    };
    match (
        parts.next().and_then(valid_weight),
        parts.next().and_then(valid_weight),
        parts.next(),
    ) {
        (Some(left), Some(right), None) => [left, right],
        _ => [2., 1.],
    }
}
