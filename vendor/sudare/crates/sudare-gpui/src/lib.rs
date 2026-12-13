//! An embeddable, source-backed LaTeX editor for GPUI.

use std::rc::Rc;

mod input;
mod layout;
mod math;
mod selectable_math;
pub use selectable_math::{MathBackend, SelectableMath};
pub use sudare_math;
mod projection;
mod theme;

use gpui_kit::{
    App, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, Global,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Render, Rgba, Subscription,
    Window, div, prelude::*, px,
};

pub use sudare_core::{Affinity, EditError, Selection, SourceEdit, SourcePoint, SourceRange};
pub use theme::{CursorColors, Theme};
use sudare_core::{EditBuffer, NodeKind};

use layout::{DocumentElement, DocumentLayout, Geometry};
use input::Composition;

/// Selects approximate typesetting or a verbatim view of the full source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    #[default]
    Mixed,
    Source,
}

/// Controls formula drawing and wrapping in the document view.
#[derive(Clone, Copy, Debug)]
pub struct SudaReOptions {
    /// Typeset supported formulas in mixed view, with a preview when editing one.
    pub math_preview: bool,
    /// Wrap text at the available width.
    pub wrap: bool,
}

impl Default for SudaReOptions {
    fn default() -> Self {
        Self { math_preview: true, wrap: true }
    }
}

struct RegisteredFonts;
impl Global for RegisteredFonts {}

/// A GPUI view that owns its source and reports each effective replacement as a [SourceEdit].
pub struct SudaRe {
    buffer: EditBuffer,
    mode: ViewMode,
    options: SudaReOptions,
    theme: Theme,
    selection: Selection,
    composition: Option<Composition>,
    focus: FocusHandle,
    blur: Option<Subscription>,
    geometry: Option<Geometry>,
    preview_range: Option<SourceRange>,
    dragging: bool,
    desired_x: Option<Pixels>,
}

impl SudaRe {
    /// Creates an editor with its caret before the first source byte.
    pub fn new(source: String, options: SudaReOptions, cx: &mut Context<Self>) -> Self {
        if !cx.has_global::<RegisteredFonts>() {
            math::register_fonts(cx);
            cx.set_global(RegisteredFonts);
        }
        Self {
            buffer: EditBuffer::new(source),
            mode: ViewMode::Mixed,
            options,
            theme: Theme::default(),
            selection: collapsed(SourcePoint::new(0, Affinity::Before)),
            composition: None,
            focus: cx.focus_handle(),
            blur: None,
            geometry: None,
            preview_range: None,
            dragging: false,
            desired_x: None,
        }
    }

    /// Creates a read-only mixed view. The full source is parsed for macro definitions,
    /// while the given byte range controls which part of the document is painted.
    pub fn preview(
        source: String,
        range: SourceRange,
        options: SudaReOptions,
        cx: &mut Context<Self>,
    ) -> Self {
        let range = range.slice(&source).is_some().then_some(range)
            .unwrap_or(SourceRange::new(0, source.len()));
        let mut view = Self::new(source, options, cx);
        view.preview_range = Some(range);
        view
    }

    /// Returns the layout hit and the source span of the painted fragment.
    pub fn source_at(&self, position: gpui_kit::Point<Pixels>) -> Option<(SourcePoint, SourceRange)> {
        let geometry = self.geometry.as_ref()?;
        geometry.layout.as_ref()?.source_at(position - geometry.bounds.origin)
    }

    /// Returns the window bounds of the first painted row for a range.
    pub fn source_bounds(&self, range: SourceRange) -> Option<gpui_kit::Bounds<Pixels>> {
        range.slice(self.source())?;
        let geometry = self.geometry.as_ref()?;
        let mut bounds = geometry.layout.as_ref()?.bounds(
            SourcePoint::new(range.start, Affinity::After), range.end,
        );
        bounds.origin += geometry.bounds.origin;
        Some(bounds)
    }

    /// Returns the authoritative UTF-8 LaTeX source.
    pub fn source(&self) -> &str {
        self.buffer.source()
    }

    /// Returns the source selection, including its direction and boundary affinities.
    pub fn selection(&self) -> Selection {
        self.selection
    }

    /// Changes the presentation while retaining the current source selection.
    pub fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.geometry = None;
            self.desired_x = None;
            cx.notify();
        }
    }

    /// Returns the current editor palette.
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Applies a host palette and refreshes the view while retaining the active edit.
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        if self.theme != theme {
            self.theme = theme;
            self.invalidate_layout();
            cx.notify();
        }
    }

    /// Installs a host document, resets selection and history, and emits no edit event.
    pub fn replace_document(&mut self, source: String, cx: &mut Context<Self>) {
        self.composition = None;
        self.buffer.replace_document(source);
        self.selection = collapsed(SourcePoint::new(0, Affinity::Before));
        self.geometry = None;
        self.dragging = false;
        self.desired_x = None;
        cx.notify();
    }

    /// Applies a byte-range replacement, emitting one event after each effective change.
    pub fn replace_range(
        &mut self,
        range: SourceRange,
        replacement: String,
        cx: &mut Context<Self>,
    ) -> Result<(), EditError> {
        let end = range.start.saturating_add(replacement.len());
        let event = self.buffer.apply(SourceEdit { range, replacement })?;
        self.cancel_composition(cx);
        if let Some(event) = event {
            self.geometry = None;
            cx.emit(event);
        }
        self.set_head(SourcePoint::new(end, Affinity::After), false, cx);
        Ok(())
    }

    fn set_head(&mut self, point: SourcePoint, extend: bool, cx: &mut Context<Self>) {
        let Ok(point) = point.snap_grapheme(self.source()) else {
            return;
        };
        let selection = if extend {
            Selection { head: point, ..self.selection }
        } else {
            collapsed(point)
        };
        self.set_selection(selection, cx);
    }

    fn set_selection(&mut self, selection: Selection, cx: &mut Context<Self>) {
        let previous = self.selection;
        if self.preview_range.is_none() && self.mode == ViewMode::Mixed && self.painted_layout().is_some() && previous != selection {
            let nodes = self.buffer.snapshot().nodes();
            let changes_projection = [previous.head, previous.anchor, selection.head, selection.anchor]
                .into_iter()
                .any(|point| {
                    let index = nodes.partition_point(|node| {
                        node.span.end < point.byte
                            || node.span.end == point.byte && point.affinity == Affinity::After
                    });
                    let Some(node) = nodes.get(index) else { return false };
                    let active = |selection: Selection| projection::active(node.span, selection);
                    active(previous) != active(selection)
                        && (matches!(node.kind, NodeKind::Heading(_))
                            || self.options.math_preview && node.math_has_supported_syntax())
                });
            if changes_projection {
                self.invalidate_layout();
            }
        }
        self.selection = selection;
        self.desired_x = None;
        cx.notify();
    }

    fn move_horizontally(
        &mut self,
        forward: bool,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.selection.range();
        if !extend && range.start != range.end {
            let point = if forward {
                SourcePoint::new(range.end, Affinity::After)
            } else {
                SourcePoint::new(range.start, Affinity::Before)
            };
            self.set_head(point, false, cx);
            return;
        }

        let formula_entry = self.layout_for_navigation(window).and_then(|layout| {
            self.buffer.snapshot().nodes().iter().find_map(|node| {
                let next = projection::math_step(node, self.selection, forward, extend)?;
                layout.has_formula(node.span).then_some(next)
            })
        });
        let point = formula_entry.unwrap_or_else(|| self.adjacent(self.selection.head, forward));
        self.set_head(point, extend, cx);
    }

    fn adjacent(&self, from: SourcePoint, forward: bool) -> SourcePoint {
        if forward {
            from.next_grapheme(self.source()).expect("valid selection")
        } else {
            from.previous_grapheme(self.source()).expect("valid selection")
        }
    }

    fn move_vertically(
        &mut self,
        down: bool,
        extend: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let next = self.layout_for_navigation(window).and_then(|layout| {
            layout.move_vertically(self.selection.head, down, self.desired_x, extend)
        });
        if let Some((point, x)) = next {
            self.set_head(point, extend, cx);
            self.desired_x = Some(x);
        }
    }

    fn delete(&mut self, forward: bool, cx: &mut Context<Self>) {
        let mut range = self.selection.range();
        if range.start == range.end {
            let adjacent = self.adjacent(self.selection.head, forward).byte;
            range = SourceRange::new(range.start.min(adjacent), range.end.max(adjacent));
        }
        self.replace_range(range, String::new(), cx).expect("valid selection");
    }

    fn copy(&self, cx: &mut Context<Self>) {
        let text = self.selection.range().slice(self.source()).unwrap();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        }
    }

    fn history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.cancel_composition(cx) {
            return;
        }
        let event = if redo { self.buffer.redo() } else { self.buffer.undo() };
        if let Some(event) = event {
            self.geometry = None;
            let end = event.range.start + event.replacement.len();
            self.set_head(SourcePoint::new(end, Affinity::After), false, cx);
            cx.emit(event);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        if self.preview_range.is_some() {
            let key = &event.keystroke;
            if (key.modifiers.control || key.modifiers.platform) && key.key == "c" {
                self.copy(cx);
                cx.stop_propagation();
            }
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let extend = modifiers.shift;
        if self.composition.is_some() {
            if key == "escape" || ((modifiers.control || modifiers.platform) && matches!(key, "z" | "y")) {
                self.cancel_composition(cx);
                window.notify_text_input_changed(&self.focus);
                cx.stop_propagation();
            }
            return;
        }
        if (modifiers.control || modifiers.platform) && !modifiers.alt {
            match key {
                "a" => {
                    self.set_selection(Selection {
                        anchor: SourcePoint::new(0, Affinity::Before),
                        head: SourcePoint::new(self.source().len(), Affinity::After),
                    }, cx);
                }
                "c" => self.copy(cx),
                "x" => {
                    if self.selection.range().start != self.selection.range().end {
                        self.copy(cx);
                        self.delete(false, cx);
                    }
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        self.replace_range(self.selection.range(), text, cx)
                            .expect("valid selection");
                    }
                }
                "z" => self.history(extend, cx),
                "y" => self.history(true, cx),
                "home" => self.set_head(SourcePoint::new(0, Affinity::Before), extend, cx),
                "end" => {
                    self.set_head(SourcePoint::new(self.source().len(), Affinity::After), extend, cx);
                }
                _ => return,
            }
        } else if !modifiers.alt && !modifiers.control && !modifiers.platform {
            match key {
                "left" => self.move_horizontally(false, extend, window, cx),
                "right" => self.move_horizontally(true, extend, window, cx),
                "up" => self.move_vertically(false, extend, window, cx),
                "down" => self.move_vertically(true, extend, window, cx),
                "home" | "end" => {
                    if let Some(layout) = self.layout_for_navigation(window) {
                        let caret = layout.bounds(self.selection.head, self.selection.head.byte);
                        let x = if key == "home" { px(-1.) } else { px(f32::MAX) };
                        let point = layout.point_at(gpui_kit::point(x, caret.top()), true);
                        self.set_head(point, extend, cx);
                    }
                }
                "backspace" => self.delete(false, cx),
                "delete" => self.delete(true, cx),
                "enter" | "tab" => {
                    let text = if key == "enter" { "\n" } else { "\t" };
                    self.replace_range(self.selection.range(), text.into(), cx)
                        .expect("valid selection");
                }
                _ => return,
            }
        } else {
            return;
        }
        window.notify_text_input_changed(&self.focus);
        cx.stop_propagation();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.dragging = true;
        if let Some(geometry) = &self.geometry {
            let extend = event.modifiers.shift;
            let point = self.locate(geometry, event.position, extend, window);
            let point = self.composition.as_ref().map_or(point, |mark| mark.to_source(point));
            self.cancel_composition(cx);
            self.set_head(point, extend, cx);
            window.notify_text_selection_changed(&self.focus);
        } else if self.cancel_composition(cx) {
            window.notify_text_input_changed(&self.focus);
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.dragging && event.pressed_button == Some(MouseButton::Left) {
            if let Some(geometry) = &self.geometry {
                let point = self.locate(geometry, event.position, true, window);
                let point = self.composition.as_ref().map_or(point, |mark| mark.to_source(point));
                self.cancel_composition(cx);
                self.set_head(point, true, cx);
                window.notify_text_selection_changed(&self.focus);
            }
        }
    }
}

fn collapsed(point: SourcePoint) -> Selection {
    Selection { anchor: point, head: point }
}

impl Focusable for SudaRe {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<SourceEdit> for SudaRe {}

impl SudaRe {
    fn painted_layout(&self) -> Option<&DocumentLayout> {
        self.geometry.as_ref()?.layout.as_deref()
    }

    fn layout_for_navigation(&self, window: &Window) -> Option<Rc<DocumentLayout>> {
        let geometry = self.geometry.as_ref()?;
        Some(geometry.layout.clone().unwrap_or_else(|| {
            Rc::new(self.measure(geometry.bounds.size.width, window))
        }))
    }

    fn invalidate_layout(&mut self) {
        if let Some(geometry) = &mut self.geometry {
            geometry.layout = None;
        }
    }

    fn measure(&self, width: Pixels, window: &Window) -> DocumentLayout {
        DocumentLayout::new(&self.display_parts(), width, self.options.wrap, self.theme, window)
    }

    fn locate(
        &self,
        geometry: &Geometry,
        position: gpui_kit::Point<Pixels>,
        extend: bool,
        window: &Window,
    ) -> SourcePoint {
        let position = position - geometry.bounds.origin;
        if let Some(layout) = &geometry.layout {
            layout.point_at(position, extend)
        } else {
            self.measure(geometry.bounds.size.width, window).point_at(position, extend)
        }
    }

    fn cursor_color(&self) -> Rgba {
        if self.mode == ViewMode::Source {
            return self.theme.cursor;
        }
        // The preedit takes the style of the first source part it replaces.
        let at = self.composition.as_ref().map_or(self.selection.head, |mark| {
            let range = mark.source_range;
            let affinity = if range.start == range.end { self.selection.head.affinity } else { Affinity::After };
            SourcePoint::new(range.start, affinity)
        });
        self.theme.mixed_cursor(self.buffer.snapshot().nodes(), at)
    }

    fn display_parts(&self) -> Vec<projection::Part> {
        let mut parts = projection::parts(
            self.buffer.snapshot(),
            if self.preview_range.is_some() {
                collapsed(SourcePoint::new(0, Affinity::Before))
            } else {
                self.selection
            },
            self.mode == ViewMode::Mixed,
            self.options.math_preview,
            self.composition.as_ref().map(|mark| mark.source_range),
        );
        if let Some(range) = self.preview_range {
            projection::clip(&mut parts, self.source(), range);
        }
        if let Some(mark) = &self.composition {
            projection::splice(&mut parts, mark, self.selection.head.affinity);
        }
        parts
    }
}

impl Render for SudaRe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.blur.is_none() {
            self.blur = Some(cx.on_blur(&self.focus, window, |view, _, cx| {
                view.cancel_composition(cx);
            }));
        }
        let preview = if self.preview_range.is_none() && self.mode == ViewMode::Mixed && self.options.math_preview {
            projection::open_formula_body(
                self.buffer.snapshot(),
                self.selection,
                self.composition.as_ref().map(|mark| (mark, self.input_text())),
            )
        } else {
            None
        };
        let document = div()
            .id("sudare")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_scroll()
            .p_6()
            .bg(self.theme.background)
            .cursor(CursorStyle::IBeam)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|view, _, _, _| view.dragging = false))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|view, _, _, _| view.dragging = false))
            .child(DocumentElement {
                view: cx.entity(),
                parts: self.display_parts().into(),
                wrap: self.options.wrap,
                theme: self.theme,
            });
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(document)
            .children(preview.map(|body| layout::formula_preview(body, self.theme)))
    }
}
