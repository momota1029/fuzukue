//! An embeddable, source-backed LaTeX editor for GPUI.

use std::{
    cell::{OnceCell, RefCell},
    rc::Rc,
};

mod slides;
pub use slides::Beamer;
mod input;
mod layout;
mod math;
#[cfg(any(test, feature = "math-audit"))]
pub mod profile;
mod selectable_math;
pub use selectable_math::{MathBackend, SelectableMath};
pub use sudare_math;
mod projection;
mod theme;

use gpui_kit::{
    App, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, Global, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, Rgba, Subscription,
    Window, div, prelude::*, px,
};

pub use sudare_core::{Affinity, EditError, Selection, SourceEdit, SourcePoint, SourceRange};
use sudare_core::{EditBuffer, NodeKind};
pub use theme::{CursorColors, Theme};

use input::Composition;
use layout::{DocumentElement, DocumentLayout, Geometry};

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
        Self {
            math_preview: true,
            wrap: true,
        }
    }
}

struct RegisteredFonts;
impl Global for RegisteredFonts {}

/// The origin of a proposed change to a host-backed manuscript.
#[derive(Clone, Copy, Debug)]
pub enum EditAction {
    Replace(Affinity),
    Undo,
    Redo,
}

type AcceptEdit = Box<dyn Fn(&str, &SourceEdit, EditAction, &mut Context<SudaRe>) -> bool>;

struct Press {
    position: Point<Pixels>,
    candidate: Option<(SourcePoint, SourceRange)>,
}

/// Position of a completed manuscript selection, relative to the viewport.
/// Emitted only when the position changes or the selection goes away.
#[derive(Clone, Copy, PartialEq)]
pub struct SelectionBounds(pub Option<gpui_kit::Bounds<Pixels>>);

/// Visible source offsets and the centers of their painted rows, relative
/// to the scroll viewport. Hosts can decorate the margin without editing TeX.
#[derive(Default, Clone, PartialEq)]
pub struct MarginRows(pub Vec<(usize, Pixels)>);

/// A GPUI view that owns its source and reports each effective replacement as a [SourceEdit].
pub struct SudaRe {
    chapters: bool,
    manuscript_parts: OnceCell<Vec<projection::Part>>,
    beamer: Option<Beamer>,
    deck: Option<Rc<slides::Deck>>,
    slide_snapshot: Option<sudare_core::Snapshot>,
    selected_unit: Option<usize>,
    drag: Option<layout::Drag>,
    structural: bool,
    buffer: EditBuffer,
    mode: ViewMode,
    options: SudaReOptions,
    theme: Theme,
    selection: Selection,
    composition: Option<Composition>,
    focus: FocusHandle,
    scroll: gpui_kit::ScrollHandle,
    reveal_caret: bool,
    selection_bounds: SelectionBounds,
    margin_offsets: Vec<usize>,
    margin_rows: MarginRows,
    blur: Option<Subscription>,
    geometry: Option<Geometry>,
    layouts: RefCell<layout::LayoutCache>,
    visible_range: Option<SourceRange>,
    read_only: bool,
    accept_edit: Option<AcceptEdit>,
    // Only confirmed gestures populate this. A selection never opens a manuscript node.
    open_formula: Option<SourceRange>,
    press: Option<Press>,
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
            chapters: false,
            manuscript_parts: OnceCell::new(),
            beamer: None,
            deck: None,
            slide_snapshot: None,
            selected_unit: None,
            drag: None,
            structural: false,
            buffer: EditBuffer::new(source),
            mode: ViewMode::Mixed,
            options,
            theme: Theme::default(),
            selection: collapsed(SourcePoint::new(0, Affinity::Before)),
            composition: None,
            focus: cx.focus_handle(),
            scroll: gpui_kit::ScrollHandle::new(),
            reveal_caret: false,
            selection_bounds: SelectionBounds(None),
            margin_offsets: Vec::new(),
            margin_rows: MarginRows::default(),
            blur: None,
            geometry: None,
            layouts: RefCell::default(),
            visible_range: None,
            read_only: false,
            accept_edit: None,
            open_formula: None,
            press: None,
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
        let range = range
            .slice(&source)
            .is_some()
            .then_some(range)
            .unwrap_or(SourceRange::new(0, source.len()));
        let mut view = Self::new(source, options, cx);
        // At the top of a manuscript the first painted byte may be inside a
        // heading (including a generated title). Home and initial input belong
        // in the title, never in its hidden command prefix.
        let mut range = range;
        if let Some(title) = view
            .buffer
            .snapshot()
            .nodes()
            .iter()
            .find(|node| node.span.start == range.start)
            .and_then(|node| node.heading_title())
            .filter(|title| title.end <= range.end)
        {
            range.start = title.start;
        }
        view.visible_range = Some(range);
        view.selection = collapsed(SourcePoint::new(range.start, Affinity::After));
        view.read_only = true;
        view
    }

    /// Edits the visible part of a host-backed mixed document. The host must accept
    /// each validated, effective edit synchronously, including undo and redo.
    pub fn manuscript(
        source: String,
        range: SourceRange,
        options: SudaReOptions,
        accept: impl Fn(&str, &SourceEdit, EditAction, &mut Context<Self>) -> bool + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::preview(source, range, options, cx);
        view.read_only = false;
        view.accept_edit = Some(Box::new(accept));
        view
    }

    pub fn active_formula(&self) -> Option<SourceRange> {
        self.open_formula
    }

    /// Headless inspection of a closed, editable manuscript after layout.
    /// A projected math candidate can still have fallen back during rendering.
    #[cfg(feature = "math-audit")]
    pub fn audit_manuscript(&self) -> Option<impl Iterator<Item = (SourceRange, &'static str, &str)>> {
        let layout = self.painted_layout()?;
        self.accept_edit.as_ref()?;
        if self.mode != ViewMode::Mixed || self.is_composing() || self.active_formula().is_some() {
            return None;
        }
        Some(self.manuscript_parts().iter().map(|part| {
            let (kind, text) = match &part.kind {
                projection::PartKind::Math { body, .. } => {
                    let kind = if layout.has_formula(part.span) { "math" } else { "failed" };
                    (kind, body.as_str())
                }
                projection::PartKind::Text(_) => ("text", ""),
                projection::PartKind::Generated(_) => ("generated", part.text.as_str()),
            };
            (part.span, kind, text)
        }))
    }

    /// Use book/report counters when the host has masked the document class.
    pub fn with_chapter_numbering(mut self, enabled: bool) -> Self {
        self.chapters = enabled;
        self.invalidate_layout();
        self.manuscript_parts.take();
        self
    }

    pub fn chapter_numbering(&self) -> bool {
        self.chapters
    }

    fn manuscript_parts(&self) -> &[projection::Part] {
        self.manuscript_parts.get_or_init(|| {
            let mut parts = projection::manuscript(
                self.buffer.snapshot(), self.chapters, self.options.math_preview,
            );
            projection::clip(&mut parts, self.source(), self.visible());
            parts
        })
    }

    // Projected text and closed formulas are indivisible. Arrow keys, deletion
    // and platform selections must never index the source by the painted length.
    fn atomic_span(&self, at: usize) -> Option<SourceRange> {
        if self.visible_range.is_none() || self.beamer.is_some() || self.mode != ViewMode::Mixed {
            return None;
        }
        let parts = self.manuscript_parts();
        let part = parts.get(parts.partition_point(|p| p.span.end <= at))?;
        if part.span.start > at || self.open_formula == Some(part.span) {
            return None;
        }
        match &part.kind {
            projection::PartKind::Generated(_) => Some(part.span),
            // A candidate rejected by RaTeX remains editable source. Between
            // an edit and the next paint, keep its caret inside the formula.
            projection::PartKind::Math { body, .. } => self
                .painted_layout()
                .map_or_else(
                    || ratex_parser::parse(body).is_ok(),
                    |layout| layout.has_formula(part.span),
                )
                .then_some(part.span),
            _ => None,
        }
    }

    pub fn set_margin_offsets(&mut self, offsets: Vec<usize>, cx: &mut Context<Self>) {
        if self.margin_offsets != offsets {
            self.margin_offsets = offsets;
            cx.notify();
        }
    }

    pub fn margin_rows(&self) -> &MarginRows {
        &self.margin_rows
    }

    pub fn is_composing(&self) -> bool {
        self.composition.is_some()
    }

    fn projection_snapshot(&self) -> &sudare_core::Snapshot {
        self.slide_snapshot.as_ref().unwrap_or(self.buffer.snapshot())
    }

    fn visible(&self) -> SourceRange {
        self.visible_range
            .unwrap_or(SourceRange::new(0, self.source().len()))
    }

    /// Returns the layout hit and the source span of the painted fragment.
    pub fn source_at(&self, position: gpui_kit::Point<Pixels>) -> Option<(SourcePoint, SourceRange)> {
        let geometry = self.geometry.as_ref()?;
        geometry
            .layout
            .as_ref()?
            .source_at(position - geometry.bounds.origin)
    }

    /// Returns the window bounds of the first painted row for a range.
    pub fn source_bounds(&self, range: SourceRange) -> Option<gpui_kit::Bounds<Pixels>> {
        range.slice(self.source())?;
        let geometry = self.geometry.as_ref()?;
        let mut bounds = geometry
            .layout
            .as_ref()?
            .bounds(SourcePoint::new(range.start, Affinity::After), range.end);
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

    /// Select an existing passage and bring its beginning into view without
    /// editing the buffer or opening a typeset formula.
    pub fn reveal_selection(&mut self, range: SourceRange, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let visible = self.visible();
        if self.is_composing() || self.press.is_some() || self.beamer.is_some()
            || range.start < visible.start || range.end > visible.end
            || range.start >= range.end || range.slice(self.source()).is_none()
        {
            return false;
        }
        self.close_formula(cx);
        self.set_selection(Selection {
            anchor: SourcePoint::new(range.end, Affinity::Before),
            head: SourcePoint::new(range.start, Affinity::After),
        }, cx);
        self.reveal_caret = true;
        window.focus(&self.focus, cx);
        window.notify_text_selection_changed(&self.focus);
        true
    }

    /// The same viewport used by wheel input and manuscript navigation.
    pub fn scroll_handle(&self) -> &gpui_kit::ScrollHandle {
        &self.scroll
    }

    /// Restore a collapsed caret and viewport in a newly opened, verified
    /// projection. This does not request focus or create an undo entry.
    pub fn restore_position(&mut self, byte: usize, offset: gpui_kit::Point<Pixels>, cx: &mut Context<Self>) {
        let visible = self.visible();
        if self.is_composing() || self.press.is_some() || self.open_formula.is_some()
            || !(visible.start..=visible.end).contains(&byte) || !self.source().is_char_boundary(byte)
        {
            return;
        }
        self.set_head(SourcePoint::new(byte, Affinity::After), false, cx);
        self.reveal_caret = false;
        self.scroll.set_offset(offset);
        cx.notify();
    }

    /// Restore a manuscript position after the host rebuilt the projection.
    /// Reuse only a selection in an unchanged prefix or suffix, without
    /// carrying over composition, pending gestures or edits from the old map.
    pub fn resume_from(&mut self, previous: &gpui_kit::Entity<Self>, cx: &mut Context<Self>) {
        let previous = previous.read(cx);
        if self.beamer.is_some() || previous.beamer.is_some() {
            return;
        }
        let mut selection = previous.selection;
        let range = selection.range();
        let old = previous.source();
        let new = self.source();
        if !new.starts_with(&old[..range.end]) {
            if !new.ends_with(&old[range.start..]) {
                return;
            }
            for point in [&mut selection.head, &mut selection.anchor] {
                point.byte = new.len() - (old.len() - point.byte);
            }
        }
        self.scroll.set_offset(previous.scroll.offset());
        self.set_selection(selection, cx);
    }

    /// Changes the presentation while retaining the current source selection.
    pub fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.invalidate_layout();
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
        *self.layouts.get_mut() = layout::LayoutCache::default();
        self.manuscript_parts.take();
        self.selection = collapsed(SourcePoint::new(0, Affinity::Before));
        self.geometry = None;
        self.press = None;
        self.open_formula = None;
        if self.visible_range.is_some() {
            self.visible_range = Some(SourceRange::new(0, self.source().len()));
        }
        self.refresh_deck();
        self.desired_x = None;
        cx.notify();
    }

    fn accepts(&self, edit: &SourceEdit, action: EditAction, cx: &mut Context<Self>) -> bool {
        let visible = self.visible();
        !self.read_only
            && edit.range.start >= visible.start
            && edit.range.end <= visible.end
            && (self.structural
                || !matches!(action, EditAction::Replace(_))
                || self.deck.as_ref().is_none_or(|deck| {
                    deck.0
                        .iter()
                        .flat_map(slides::Unit::visible)
                        .any(|s| s.start <= edit.range.start && s.end >= edit.range.end)
                }))
            && self
                .accept_edit
                .as_ref()
                .is_none_or(|accept| accept(self.source(), edit, action, cx))
    }

    fn changed(&mut self, event: SourceEdit, cx: &mut Context<Self>) {
        self.manuscript_parts.take();
        let delta = event.replacement.len() as isize - (event.range.end - event.range.start) as isize;
        if let Some(range) = &mut self.visible_range {
            range.end = range.end.saturating_add_signed(delta);
        }
        self.refresh_deck();
        self.open_formula = self.open_formula.and_then(|span| {
            if event.range.start < span.start || event.range.end > span.end {
                return None;
            }
            let end = span.end.saturating_add_signed(delta);
            let updated = SourceRange::new(span.start, end);
            // A partially typed command can temporarily prevent rendering a
            // delimited formula. Its original syntax node still owns the edit.
            if self.projection_snapshot().nodes().iter().any(|node| {
                node.span == updated && node.math_spans().is_some()
            }) {
                return Some(updated);
            }
            // Rows and formulas inside a theorem are owned by the projection.
            (self.beamer.is_none() && self.manuscript_parts().iter().any(|part| {
                part.span == updated && matches!(part.kind, projection::PartKind::Math { .. })
            })).then_some(updated)
        });
        self.press = None;
        self.reflow_layout();
        let end = event.range.start + event.replacement.len();
        self.set_head(SourcePoint::new(end, Affinity::After), false, cx);
        self.reveal_caret = self.accept_edit.is_some() && self.beamer.is_none();
        cx.emit(event);
    }

    /// Returns false when the host declines the change. Rejection leaves history intact.
    pub fn replace_range(
        &mut self,
        range: SourceRange,
        replacement: String,
        cx: &mut Context<Self>,
    ) -> Result<bool, EditError> {
        let Some(original) = range.slice(self.source()) else {
            return Err(if range.start > range.end || range.end > self.source().len() {
                EditError::InvalidRange
            } else {
                EditError::InvalidCharBoundary
            });
        };
        let edit = SourceEdit { range, replacement };
        if original != edit.replacement
            && !self.accepts(&edit, EditAction::Replace(self.selection.head.affinity), cx)
        {
            self.cancel_composition(cx);
            return Ok(false);
        }
        self.cancel_composition(cx);
        if let Some(event) = self.buffer.apply(edit)? {
            self.changed(event, cx);
        } else {
            self.set_head(SourcePoint::new(range.end, Affinity::After), false, cx);
        }
        Ok(true)
    }

    fn close_formula(&mut self, cx: &mut Context<Self>) {
        if let Some(span) = self.open_formula.take() {
            let at = self.selection.head.byte;
            if self.selection.anchor.byte == at && span.start < at && at < span.end {
                self.selection = collapsed(SourcePoint::new(span.end, Affinity::After));
            }
            self.reflow_layout();
            cx.notify();
        }
    }

    fn set_head(&mut self, point: SourcePoint, extend: bool, cx: &mut Context<Self>) {
        let Ok(point) = point.snap_grapheme(self.source()) else {
            return;
        };
        let selection = if extend {
            Selection {
                head: point,
                ..self.selection
            }
        } else {
            collapsed(point)
        };
        self.set_selection(selection, cx);
    }

    fn set_selection(&mut self, selection: Selection, cx: &mut Context<Self>) {
        let visible = self.visible();
        let clamp = |point: SourcePoint| SourcePoint {
            byte: point.byte.clamp(visible.start, visible.end),
            ..point
        };
        let mut selection = Selection {
            head: clamp(selection.head),
            anchor: clamp(selection.anchor),
        };
        if let Some(deck) = &self.deck
            && selection.head.byte == selection.anchor.byte
        {
            let at = selection.head.byte;
            if let Some(s) = deck
                .0
                .iter()
                .flat_map(slides::Unit::visible)
                .min_by_key(|s| at.abs_diff(at.clamp(s.start, s.end)))
            {
                if at < s.start || at > s.end {
                    selection = collapsed(SourcePoint::new(at.clamp(s.start, s.end), Affinity::After));
                }
            }
        }
        if self.visible_range.is_some() && selection.head.byte == selection.anchor.byte {
            // An undo or a platform selection can leave the caret in the
            // interior of a closed formula. Never type into invisible TeX.
            let at = selection.head.byte;
            let nodes = self.projection_snapshot().nodes();
            if let Some(span) = self.atomic_span(at) && span.start < at {
                selection = collapsed(clamp(SourcePoint::new(span.end, Affinity::After)));
            } else if let Some(node) = nodes.get(nodes.partition_point(|node| node.span.end <= at))
                && node.span.start < at
                && Some(node.span) != self.open_formula
                && node.math_has_supported_syntax()
                && self
                    .painted_layout()
                    .is_none_or(|layout| layout.has_formula(node.span))
            {
                selection = collapsed(clamp(SourcePoint::new(node.span.end, Affinity::After)));
            }
        }
        if self.open_formula.is_some_and(|span| {
            selection.range().start < span.start
                || selection.range().end > span.end
                || (selection.anchor.byte == selection.head.byte
                    && !projection::contains(span, selection.head))
        }) {
            self.close_formula(cx);
        }
        let previous = self.selection;
        if self.visible_range.is_none()
            && self.mode == ViewMode::Mixed
            && previous != selection
        {
            let nodes = self.projection_snapshot().nodes();
            let changes_projection = [previous.head, previous.anchor, selection.head, selection.anchor]
                .into_iter()
                .any(|point| {
                    let index = nodes.partition_point(|node| {
                        node.span.end < point.byte
                            || node.span.end == point.byte && point.affinity == Affinity::After
                    });
                    let Some(node) = nodes.get(index) else {
                        return false;
                    };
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

    fn move_horizontally(&mut self, forward: bool, extend: bool, window: &Window, cx: &mut Context<Self>) {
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
            self.projection_snapshot().nodes().iter().find_map(|node| {
                let next = projection::math_step(
                    node,
                    self.selection,
                    forward,
                    extend || self.visible_range.is_some(),
                )?;
                layout.has_formula(node.span).then_some(next)
            })
        });
        let point = formula_entry.unwrap_or_else(|| self.adjacent(self.selection.head, forward));
        self.set_head(point, extend, cx);
    }

    fn adjacent(&self, from: SourcePoint, forward: bool) -> SourcePoint {
        if let Some(deck) = &self.deck {
            let mut previous = None;
            for span in deck.0.iter().flat_map(slides::Unit::visible) {
                if !forward && from.byte == span.start {
                    return SourcePoint::new(previous.unwrap_or(from.byte), Affinity::Before);
                }
                if forward && from.byte < span.start {
                    return SourcePoint::new(span.start, Affinity::After);
                }
                if from.byte < span.end {
                    break;
                }
                previous = Some(span.end);
            }
        }
        if self.visible_range.is_some() {
            let at = if forward { from.byte } else { from.byte.saturating_sub(1) };
            if let Some(span) = self.atomic_span(at) {
                return if forward {
                    SourcePoint::new(span.end, Affinity::After)
                } else {
                    SourcePoint::new(span.start, Affinity::Before)
                };
            }
            if let Some(node) = self.projection_snapshot().nodes().iter().find(|node| {
                (if forward { node.span.start } else { node.span.end }) == from.byte
                    && node.math_has_supported_syntax()
                    && Some(node.span) != self.open_formula
                    && self
                        .painted_layout()
                        .is_none_or(|layout| layout.has_formula(node.span))
            }) {
                return if forward {
                    SourcePoint::new(node.span.end, Affinity::After)
                } else {
                    SourcePoint::new(node.span.start, Affinity::Before)
                };
            }
        }
        if forward {
            from.next_grapheme(self.source()).expect("valid selection")
        } else {
            from.previous_grapheme(self.source()).expect("valid selection")
        }
    }

    fn move_vertically(&mut self, down: bool, extend: bool, window: &Window, cx: &mut Context<Self>) {
        let next = self.layout_for_navigation(window).and_then(|layout| {
            layout.move_vertically(
                self.selection.head,
                down,
                self.desired_x,
                extend || self.visible_range.is_some(),
            )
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
        self.replace_range(range, String::new(), cx)
            .expect("valid selection");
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
        let Some(edit) = self.buffer.history_edit(redo) else {
            return;
        };
        if !self.accepts(edit, if redo { EditAction::Redo } else { EditAction::Undo }, cx) {
            return;
        }
        let event = if redo {
            self.buffer.redo()
        } else {
            self.buffer.undo()
        };
        if let Some(event) = event {
            self.changed(event, cx);
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            return;
        }
        self.drag = None;
        self.selected_unit = None;
        self.press = None;
        if self.read_only {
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
        let manuscript = self.accept_edit.is_some() && self.beamer.is_none();
        if (modifiers.control || modifiers.platform) && !modifiers.alt {
            match key {
                "a" => {
                    self.set_selection(
                        Selection {
                            anchor: SourcePoint::new(0, Affinity::Before),
                            head: SourcePoint::new(self.source().len(), Affinity::After),
                        },
                        cx,
                    );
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
                "escape" if self.open_formula.is_some() => self.close_formula(cx),
                "left" => self.move_horizontally(false, extend, window, cx),
                "right" => self.move_horizontally(true, extend, window, cx),
                "up" => self.move_vertically(false, extend, window, cx),
                "down" => self.move_vertically(true, extend, window, cx),
                "pageup" | "pagedown" if manuscript && !extend => {
                    let mut offset = self.scroll.offset();
                    let page = self.scroll.bounds().size.height * 0.9;
                    offset.y += if key == "pagedown" { -page } else { page };
                    offset.y = offset.y.clamp(-self.scroll.max_offset().y, px(0.));
                    self.scroll.set_offset(offset);
                    cx.notify();
                }
                "home" | "end" => {
                    if let Some(layout) = self.layout_for_navigation(window) {
                        let point = layout.line_edge(self.selection.head, key == "end");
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
        if manuscript && matches!(key, "left" | "right" | "up" | "down" | "home" | "end") {
            self.reveal_caret = true;
        }
        window.notify_text_input_changed(&self.focus);
        cx.stop_propagation();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.press = None;
        self.drag = None;
        if event.modifiers.number_of_modifiers() == 0 && self.start_slide(event.position, cx) {
            return;
        }
        let Some(geometry) = &self.geometry else { return };
        let extend = event.modifiers.shift;
        let point = self.locate(
            geometry,
            event.position,
            extend || self.visible_range.is_some(),
            window,
        );
        let point = self
            .composition
            .as_ref()
            .map_or(point, |mark| mark.to_source(point));
        let candidate = if self.accept_edit.is_some()
            && self.composition.is_none()
            && event.click_count == 1
            && event.modifiers.number_of_modifiers() == 0
        {
            self.source_at(event.position).filter(|(_, span)| {
                self.painted_layout()
                    .is_some_and(|layout| layout.has_formula(*span))
            })
        } else {
            None
        };
        self.cancel_composition(cx);
        self.set_head(point, extend, cx);
        self.press = Some(Press {
            position: event.position,
            candidate,
        });
        window.notify_text_selection_changed(&self.focus);
    }

    fn extend_to(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(geometry) = &self.geometry else { return };
        let point = self.locate(geometry, position, true, window);
        self.set_head(point, true, cx);
        window.notify_text_selection_changed(&self.focus);
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some(d) = &mut self.drag
            && let Some(g) = &self.geometry
        {
            d.now = event.position - g.bounds.origin;
            cx.notify();
            return;
        }
        let Some(press) = &mut self.press else { return };
        // A drag can return to its origin, even with an empty final selection.
        if event.position != press.position || event.modifiers.number_of_modifiers() != 0 {
            press.candidate = None;
        }
        self.extend_to(event.position, window, cx);
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.finish_slide(event.position, cx) {
            return;
        }
        let Some(press) = self.press.take() else { return };
        if self.selection.head.byte != self.selection.anchor.byte {
            cx.notify();
        }
        let delta = event.position - press.position;
        if delta.x.abs() > px(3.) || delta.y.abs() > px(3.) {
            self.extend_to(event.position, window, cx);
            return;
        }
        // GPUI delivers a recognized tap as a mouse down/up pair. Long presses
        // are claimed separately and never enter this path.
        if let Some((inside, span)) = press.candidate
            && event.modifiers.number_of_modifiers() == 0
            && event.click_count == 1
            && self.selection.head.byte == self.selection.anchor.byte
            && (event.position == press.position
                || self
                    .source_at(event.position)
                    .is_some_and(|hit| hit == (inside, span)))
        {
            self.open_formula = Some(span);
            self.reflow_layout();
            self.set_head(inside, false, cx);
            window.notify_text_input_changed(&self.focus);
        }
    }

    fn long_press(&mut self, event: &gpui_kit::LongPressEvent, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::TouchPhase;
        if event.phase == TouchPhase::Started {
            self.press = None;
            if self.start_slide(event.start_position, cx) {
                window.capture_long_press(&cx.entity());
                window.prevent_default();
                window.focus(&self.focus, cx);
                return;
            }
            let Some((_, span)) = self.source_at(event.start_position) else {
                return;
            };
            window.capture_long_press(&cx.entity());
            window.prevent_default();
            window.focus(&self.focus, cx);
            let original = |point| {
                self.composition
                    .as_ref()
                    .map_or(point, |mark| mark.to_source(point))
            };
            let selection = Selection {
                anchor: original(SourcePoint::new(span.start, Affinity::After)),
                head: original(SourcePoint::new(span.end, Affinity::Before)),
            };
            self.cancel_composition(cx);
            self.set_selection(selection, cx);
            window.notify_text_selection_changed(&self.focus);
        } else if self.drag.is_some() && window.has_long_press_capture(&cx.entity()) {
            match event.phase {
                TouchPhase::Moved => {
                    if let (Some(d), Some(g)) = (&mut self.drag, &self.geometry) {
                        d.now = event.position - g.bounds.origin;
                        cx.notify()
                    }
                }
                TouchPhase::Ended => {
                    self.finish_slide(event.position, cx);
                }
                _ => {
                    self.drag = None;
                    cx.notify()
                }
            }
        } else if window.has_long_press_capture(&cx.entity())
            && matches!(event.phase, TouchPhase::Moved | TouchPhase::Ended)
            && event.position != event.start_position
        {
            self.extend_to(event.position, window, cx);
        }
    }
}

fn collapsed(point: SourcePoint) -> Selection {
    Selection {
        anchor: point,
        head: point,
    }
}

impl Focusable for SudaRe {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EventEmitter<SourceEdit> for SudaRe {}
impl EventEmitter<SelectionBounds> for SudaRe {}
impl EventEmitter<MarginRows> for SudaRe {}

impl SudaRe {
    fn painted_layout(&self) -> Option<&DocumentLayout> {
        self.geometry.as_ref()?.layout.as_deref()
    }

    fn layout_for_navigation(&self, window: &Window) -> Option<Rc<DocumentLayout>> {
        let geometry = self.geometry.as_ref()?;
        Some(self.measure(geometry.bounds.size.width, window))
    }

    fn invalidate_layout(&mut self) {
        self.layouts.get_mut().invalidate();
        self.reflow_layout();
    }

    fn reflow_layout(&mut self) {
        self.layouts.get_mut().edit();
        if let Some(geometry) = &mut self.geometry {
            geometry.layout = None;
        }
    }

    fn locate(
        &self,
        geometry: &Geometry,
        position: gpui_kit::Point<Pixels>,
        extend: bool,
        window: &Window,
    ) -> SourcePoint {
        let position = position - geometry.bounds.origin;
        self.measure(geometry.bounds.size.width, window)
            .point_at(position, extend)
    }

    fn cursor_color(&self) -> Rgba {
        if self.mode == ViewMode::Source {
            return self.theme.cursor;
        }
        // The preedit takes the style of the first source part it replaces.
        let at = self.composition.as_ref().map_or(self.selection.head, |mark| {
            let range = mark.source_range;
            let affinity = if range.start == range.end {
                self.selection.head.affinity
            } else {
                Affinity::After
            };
            SourcePoint::new(range.start, affinity)
        });
        self.theme.mixed_cursor(self.projection_snapshot().nodes(), at)
    }

    fn display_parts(&self) -> Vec<projection::Part> {
        let mixed = self.mode == ViewMode::Mixed;
        let mut parts = if mixed && self.visible_range.is_some() && self.beamer.is_none() {
            let mut parts = self.manuscript_parts().to_vec();
            for part in &mut parts {
                let composing = self.composition.as_ref().is_some_and(|mark| {
                    let range = mark.source_range;
                    range.start < part.span.end && part.span.start < range.end
                });
                if self.open_formula == Some(part.span)
                    || composing && !matches!(part.kind, projection::PartKind::Text(_))
                {
                    part.text = part.span.slice(self.source()).unwrap().to_owned();
                    part.kind = projection::PartKind::Text(projection::TextStyle::Source);
                }
            }
            parts
        } else if let Some(range) = self.visible_range {
            let mut parts = projection::project(
                self.projection_snapshot(),
                mixed,
                self.options.math_preview,
                |span| Some(span) == self.open_formula,
            );
            projection::clip(&mut parts, self.source(), range);
            parts
        } else {
            projection::parts(
                self.projection_snapshot(),
                self.selection,
                mixed,
                self.options.math_preview,
                self.composition.as_ref().map(|mark| mark.source_range),
            )
        };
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
                view.drag = None;
                view.press = None;
                view.cancel_composition(cx);
                view.close_formula(cx);
            }));
        }
        let preview =
            if self.visible_range.is_none() && self.mode == ViewMode::Mixed && self.options.math_preview {
                projection::open_formula_body(
                    self.projection_snapshot(),
                    self.selection,
                    self.composition.as_ref().map(|mark| (mark, self.input_text())),
                )
            } else {
                None
            };
        let controls = self.beamer.as_ref().filter(|_| self.deck.is_some() && !self.read_only);
        let toolbar = controls.map(|cfg| {
            let enabled = self
                .selected_unit
                .is_some_and(|i| self.deck.as_ref().is_some_and(|deck| deck.0[i].can_float()))
                && cfg.absolute;
            div()
                .flex()
                .items_center()
                .min_h(px(44.))
                .flex_shrink_0()
                .gap_2()
                .text_sm()
                .text_color(self.theme.text)
                .child(
                    div()
                        .id("beamer-free")
                        .min_h(px(44.))
                        .min_w(px(44.))
                        .px_3()
                        .flex()
                        .items_center()
                        .bg(if enabled {
                            self.theme.selection
                        } else {
                            self.theme.preview_background
                        })
                        .child(cfg.convert.clone())
                        .when(enabled, |el| {
                            el.cursor_pointer().on_click(cx.listener(|view, _, window, cx| {
                                if let Some(edit) = view.conversion() {
                                    view.apply_slide(edit, cx);
                                    window.focus(&view.focus, cx)
                                }
                            }))
                        }),
                )
                .child(cfg.hint.clone())
        });
        let page = div()
            .id("sudare")
            .size_full()
            .overflow_scroll()
            .track_scroll(&self.scroll)
            .bg(self.theme.background)
            .cursor(CursorStyle::IBeam)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, cx| {
                    view.press = None;
                    view.drag = None;
                    cx.notify()
                }),
            );
        let document = DocumentElement {
            view: cx.entity(),
            page: Some(page),
            manuscript: self.visible_range.is_some() && self.beamer.is_none(),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .children(toolbar)
            .child(document)
            .children(preview.map(|body| layout::formula_preview(body, self.theme)))
    }
}

impl SudaRe {
    /// Select an editable projection, using the same source spans and formula
    /// state as pointer navigation. No synthetic keys or implicit replacement.
    pub fn edit_manuscript_part(
        &mut self,
        index: usize,
        math: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.read_only
            || self.accept_edit.is_none()
            || self.is_composing()
            || self.press.is_some()
            || self.beamer.is_some()
        {
            return false;
        }
        let Some(span) = self
            .manuscript_parts()
            .iter()
            .filter(|part| match &part.kind {
                projection::PartKind::Math { .. } => math,
                projection::PartKind::Text(_) => {
                    !math
                        && part
                            .span
                            .slice(self.source())
                            .is_some_and(|s| !s.trim().is_empty())
                }
                _ => false,
            })
            .nth(index)
            .map(|part| part.span)
        else {
            return false;
        };
        if !self.reveal_selection(span, window, cx) {
            return false;
        }
        if math {
            self.open_formula = Some(span);
            self.reflow_layout();
            self.set_head(SourcePoint::new(span.start, Affinity::After), false, cx);
            window.notify_text_input_changed(&self.focus);
        }
        true
    }
}
