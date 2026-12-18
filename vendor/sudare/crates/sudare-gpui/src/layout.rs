mod reflow;
mod slides;
mod table;
#[cfg(test)]
mod tests;
pub(crate) use slides::Drag;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Bounds, Div, Element, ElementId, ElementInputHandler, Entity, Font,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Point, Rgba, ShapedLine,
    Size, Stateful, Style, TextAlign, TextRun, Window, WindowId, canvas, div, fill, font, point,
    prelude::*, px, relative, size,
};
use sudare_core::{Affinity, HeadingLevel, MathSpans, Selection, Side, SourcePoint, SourceRange};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    SudaRe, Theme,
    math::{Formula, GlyphFonts, MathCache},
    projection::{Block, Part, PartKind, TextStyle},
};

const BODY_SIZE: f32 = 18.;
const ROW_GAP: f32 = 5.;

pub(crate) fn formula_preview(body: String, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .h(px(54.))
        .px_6()
        .gap_4()
        .items_center()
        .bg(theme.preview_background)
        .border_t_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_none()
                .text_sm()
                .text_color(theme.preview_text)
                .child("Formula preview"),
        )
        .child(
            div().flex_1().size_full().overflow_hidden().child(
                canvas(
                    move |_, window, _| {
                        Formula::new(
                            &body,
                            17.,
                            theme.formula_ink,
                            false,
                            window,
                            &mut GlyphFonts::default(),
                        )
                    },
                    |bounds, formula, window, cx| {
                        if let Some(formula) = formula {
                            let top = ((bounds.size.height - formula.size.height) / 2.).max(px(0.));
                            formula.paint(bounds.origin + point(px(0.), top), window, cx);
                        }
                    },
                )
                .size_full(),
            ),
        )
}

// Invalidation immediately detaches painted geometry. An edit can keep the
// last measurement as input to reflow, never as a valid layout or hit target.
#[derive(Default)]
pub(crate) struct LayoutCache {
    context: Option<LayoutContext>,
    measured: Option<Measurement>,
    dirty: bool,
    math: MathCache,
}

struct Measurement {
    width: Pixels,
    layout: Rc<DocumentLayout>,
    plan: Option<reflow::Plan>,
}

#[derive(PartialEq)]
struct LayoutContext {
    window: WindowId,
    font: Font,
    font_generation: usize,
    scale: f32,
    rem: Pixels,
    theme: Theme,
    wrap: bool,
}

impl LayoutCache {
    pub fn invalidate(&mut self) {
        self.measured = None;
    }

    pub fn edit(&mut self) {
        self.dirty = true;
    }
}

impl SudaRe {
    pub(crate) fn measure(&self, width: Pixels, window: &Window) -> Rc<DocumentLayout> {
        // Event handlers run outside the page's inherited text style.
        let font = self
            .layouts
            .borrow()
            .context
            .as_ref()
            .filter(|c| c.window == window.window_handle().window_id())
            .map_or_else(|| window.text_style().font(), |c| c.font.clone());
        self.layout_with_font(width, window, font)
    }

    fn layout_with_font(&self, width: Pixels, window: &Window, font: Font) -> Rc<DocumentLayout> {
        let mut cache = self.layouts.borrow_mut();
        let context = LayoutContext {
            window: window.window_handle().window_id(),
            font,
            font_generation: window.text_system().font_generation(),
            scale: window.scale_factor(),
            rem: window.rem_size(),
            theme: self.theme,
            wrap: self.options.wrap,
        };
        if cache.context.as_ref() != Some(&context) {
            *cache = LayoutCache {
                context: Some(context),
                ..Default::default()
            };
        }
        if let Some(measured) = &cache.measured
            && !cache.dirty && measured.width == width
        {
            #[cfg(any(test, feature = "math-audit"))]
            crate::profile::record(|s| s.layout_hits += 1);
            return measured.layout.clone();
        }

        let cache = &mut *cache;
        let previous = cache.measured.take().filter(|m| m.width == width);
        let mut typesetter = Typesetter {
            window,
            font: &cache.context.as_ref().unwrap().font,
            math: &mut cache.math,
        };
        let mut plan = None;
        let layout = if let Some((parts, slides)) = self.slide_parts() {
            DocumentLayout::slides(&parts, width, self.theme, &mut typesetter, &slides)
        } else {
            let manuscript = self.visible_range.is_some()
                && self.beamer.is_none()
                && self.mode == crate::ViewMode::Mixed;
            let overlay;
            let parts = if manuscript && self.open_formula.is_none() && self.composition.is_none() {
                self.manuscript_parts()
            } else {
                overlay = self.display_parts();
                &overlay
            };
            if manuscript && self.accept_edit.is_some() {
                plan = reflow::Plan::new(parts);
            }
            if let Some(plan) = &mut plan {
                plan.layout(previous.as_ref(), width, self.options.wrap, self.theme, &mut typesetter)
            } else {
                DocumentLayout::new(parts, width, self.options.wrap, self.theme, &mut typesetter, true)
            }
        };
        #[cfg(any(test, feature = "math-audit"))]
        if plan.is_none() {
            crate::profile::record(|s| {
                if self.read_only {
                    s.preview_builds += 1;
                } else {
                    s.builds += 1;
                }
            });
        }
        let layout = Rc::new(layout);
        cache.measured = Some(Measurement { width, layout: layout.clone(), plan });
        cache.dirty = false;
        layout
    }
}

struct Typesetter<'a> {
    window: &'a Window,
    font: &'a Font,
    math: &'a mut MathCache,
}

pub(crate) struct DocumentElement {
    pub view: Entity<SudaRe>,
    pub page: Option<Stateful<Div>>,
    pub manuscript: bool,
}

impl IntoElement for DocumentElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for DocumentElement {
    type RequestLayoutState = LayoutId;
    type PrepaintState = AnyElement;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        // The scroll viewport is flex-sized independently of the document.
        // Let GPUI place an empty full-width child in its normal coordinate
        // space: only layout_bounds knows both snapped edges at fractional DPI.
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.flex_grow = 1.;
        style.flex_basis = relative(0.).into();
        style.min_size.height = px(0.).into();
        style.padding.left = if self.manuscript {
            relative(0.042)
        } else {
            gpui_kit::rems(1.5).into()
        };
        style.padding.right = style.padding.left;
        let mut content = Style::default();
        content.size.width = relative(1.).into();
        let id = window.request_layout(content, [], cx);
        (window.request_layout(style, [id], cx), id)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        content: &mut LayoutId,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let content = window.layout_bounds(*content);
        let width = content.size.width;
        let layout = self
            .view
            .read(cx)
            .layout_with_font(width, window, window.text_style().font());
        let height = layout.size.height;
        let owner = self.view.clone();
        let canvas = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| Self::paint_document(owner, bounds, layout, window, cx),
        )
        .flex_none()
        .w(width)
        .h(height);
        // As with GPUI container queries, lay out the scrollable subtree
        // after its viewport is definite. Its extent uses the very same rows.
        let mut page = self
            .page
            .take()
            .unwrap()
            .pl(content.left() - bounds.left())
            .pr(bounds.right() - content.right())
            .map(|page| {
                if self.manuscript {
                    page.py(px(14.))
                } else {
                    page.py_6()
                }
            })
            .child(canvas)
            .into_any_element();
        page.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
        page
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut LayoutId,
        page: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        page.paint(window, cx);
    }
}

impl DocumentElement {
    fn paint_document(
        entity: Entity<SudaRe>,
        bounds: Bounds<Pixels>,
        layout: Rc<DocumentLayout>,
        window: &mut Window,
        cx: &mut App,
    ) {
        #[cfg(any(test, feature = "math-audit"))]
        if entity.read(cx).accept_edit.is_some() {
            crate::profile::record(|s| {
                s.editable_paints += 1;
                s.rows = layout.rows.len();
                s.width = bounds.size.width.into();
                entity.read(cx).layouts.borrow().math.record_size(s);
            });
        }
        let view = entity.read(cx);
        let cursor = view.focus.is_focused(window).then(|| view.cursor_color());
        let selection = view.input_selection();
        let marked = view.composition.as_ref().map(|mark| mark.marked);
        let focus = view.focus.clone();
        if cursor.is_some() && !view.read_only {
            window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
        }
        // Keep tracking the drag even when it temporarily leaves this element.
        let owner = entity.clone();
        window.on_mouse_event(move |event: &gpui_kit::MouseMoveEvent, phase, window, cx| {
            if phase.capture() && (owner.read(cx).press.is_some() || owner.read(cx).drag.is_some())
            {
                owner.update(cx, |view, cx| view.mouse_move(event, window, cx));
            }
        });
        let owner = entity.clone();
        let clip = window.content_mask().bounds;
        window.on_mouse_event(move |event: &gpui_kit::LongPressEvent, phase, window, cx| {
            if phase.bubble()
                && (window.has_long_press_capture(&owner)
                    || clip.contains(&event.start_position)
                        && bounds.contains(&event.start_position))
            {
                owner.update(cx, |view, cx| view.long_press(event, window, cx));
            }
        });
        if let Some(board) = layout.board() {
            board.paint(
                bounds.origin,
                view.theme,
                view.selected_unit,
                view.read_only,
                view.drag,
                window,
                cx,
            );
        }
        layout.paint(bounds.origin, selection, marked, cursor, window, cx);
        entity.update(cx, |view, cx| {
            // Use the newly wrapped row once after keyboard navigation or an
            // edit. Wheel and thumb scrolling must never snap back to it.
            if std::mem::take(&mut view.reveal_caret) {
                let mut caret = layout.bounds(selection.head, selection.head.byte);
                caret.origin += bounds.origin;
                let viewport = view.scroll.bounds();
                let mut offset = view.scroll.offset();
                let dy = if caret.top() < viewport.top() {
                    viewport.top() - caret.top() + px(14.)
                } else if caret.bottom() > viewport.bottom() {
                    viewport.bottom() - caret.bottom() - px(14.)
                } else {
                    px(0.)
                };
                if dy != px(0.) {
                    offset.y = (offset.y + dy).clamp(-view.scroll.max_offset().y, px(0.));
                    view.scroll.set_offset(offset);
                    cx.notify();
                }
            }
            // Use the same wrapped row as keyboard navigation, including after
            // scroll/resize. No source scan or second layout for host actions.
            let mut position = None;
            if cursor.is_some() && view.accept_edit.is_some() && view.beamer.is_none()
                && view.press.is_none() && marked.is_none()
                && selection.head.byte != selection.anchor.byte
            {
                let viewport = view.scroll.bounds();
                let mut points = [selection.head, selection.anchor];
                points.sort_by_key(|p| std::cmp::Reverse(p.byte));
                for point in points {
                    let mut edge = layout.bounds(point, point.byte);
                    edge.origin += bounds.origin;
                    if viewport.contains(&edge.center()) {
                        edge.origin -= viewport.origin;
                        position = Some(edge);
                        break;
                    }
                }
            }
            if view.selection_bounds.0 != position {
                view.selection_bounds = crate::SelectionBounds(position);
                cx.emit(view.selection_bounds);
            }
            if !view.margin_offsets.is_empty() || !view.margin_rows.0.is_empty() {
                let viewport = view.scroll.bounds();
                let mut rows = crate::MarginRows::default();
                if marked.is_none() && view.beamer.is_none() {
                    for &byte in &view.margin_offsets {
                        if !view.source().is_char_boundary(byte) { continue; }
                        let at = SourcePoint::new(byte, Affinity::After);
                        let center = layout.bounds(at, byte).center().y + bounds.top() - viewport.top();
                        if center >= px(0.) && center < viewport.size.height {
                            rows.0.push((byte, center));
                        }
                    }
                }
                if view.margin_rows != rows {
                    view.margin_rows = rows.clone();
                    cx.emit(rows);
                }
            }
            view.geometry = Some(Geometry {
                bounds,
                layout: Some(layout.clone()),
            });
        });
    }
}

pub(crate) struct Geometry {
    pub bounds: Bounds<Pixels>,
    pub layout: Option<Rc<DocumentLayout>>,
}

pub(crate) struct DocumentLayout {
    board: Option<slides::Board>,
    rows: Vec<Row>,
    // Wrapping two cells side by side can put lines out of source order.
    source_order: Vec<usize>,
    size: Size<Pixels>,
    theme: Theme,
}

#[derive(Clone)]
struct Row {
    // All source coordinates in this row, including formula bodies, are
    // relative to the same origin. Moving a paragraph only changes this byte.
    base: usize,
    cell: Option<table::Position>,
    tag: Option<(Pixels, Rc<ShapedLine>)>,
    alignment: Option<Pixels>,
    start: usize,
    end: usize,
    top: Pixels,
    x: Pixels,
    width: Pixels,
    ascent: Pixels,
    descent: Pixels,
    fragments: Rc<Vec<Fragment>>,
}

struct Fragment {
    span: SourceRange,
    x: Pixels,
    content: Content,
}

enum Content {
    Text {
        line: ShapedLine,
        source: bool,
        generated: bool,
    },
    Math {
        formula: Rc<Formula>,
        spans: MathSpans,
    },
}

impl Content {
    fn metrics(&self) -> (Pixels, Pixels, Pixels) {
        match self {
            Self::Text { line, .. } => (line.width, line.ascent, line.descent),
            Self::Math { formula, .. } => (
                formula.size.width,
                formula.baseline,
                formula.size.height - formula.baseline,
            ),
        }
    }
}

impl Row {
    fn new(at: usize) -> Self {
        Self {
            base: 0,
            cell: None,
            tag: None,
            alignment: None,
            start: at,
            end: at,
            top: px(0.),
            x: px(0.),
            width: px(0.),
            ascent: px(BODY_SIZE),
            descent: px(5.),
            fragments: Rc::default(),
        }
    }

    fn source_start(&self) -> usize {
        self.base + self.start
    }

    fn source_span(&self, span: SourceRange) -> SourceRange {
        SourceRange::new(self.base + span.start, self.base + span.end)
    }

    fn local_range(&self, span: SourceRange) -> SourceRange {
        SourceRange::new(span.start.saturating_sub(self.base), span.end.saturating_sub(self.base))
    }

    fn height(&self) -> Pixels {
        self.ascent + self.descent + px(ROW_GAP)
    }

    fn center(&mut self, width: Pixels, left: Pixels, right: Pixels) {
        let limit = self.tag.as_ref().map_or(width, |(x, _)| *x - px(12.));
        let start = ((width - left - right) / 2.).min(limit - left - right);
        self.x = start.max(px(0.)) + left - self.alignment.unwrap_or(left);
    }

    fn point_at(&self, x: Pixels, extend: bool) -> SourcePoint {
        let mut at = self.local_point_at(x, extend);
        at.byte += self.base;
        at
    }

    fn local_point_at(&self, x: Pixels, extend: bool) -> SourcePoint {
        let x = x - self.x;
        if x < px(0.) || self.fragments.is_empty() {
            return SourcePoint::new(self.start, Affinity::After);
        }
        for fragment in self.fragments.iter() {
            let local = x - fragment.x;
            let (width, _, _) = fragment.content.metrics();
            if local > width {
                continue;
            }
            return match &fragment.content {
                Content::Math { spans, .. } => {
                    let side = if local < width / 2. {
                        Side::Start
                    } else {
                        Side::End
                    };
                    if extend {
                        spans.outside(side)
                    } else {
                        spans.inside(side)
                    }
                }
                Content::Text { generated: true, .. } => {
                    if local < width / 2. {
                        SourcePoint::new(fragment.span.start, Affinity::Before)
                    } else {
                        SourcePoint::new(fragment.span.end, Affinity::After)
                    }
                }
                Content::Text { line, .. } => {
                    let offset = line.closest_index_for_x(local).min(line.text.len());
                    let mut offset = line.text.floor_char_boundary(offset);
                    // GPUI can return the byte length anywhere past the last
                    // glyph's origin. A Japanese fragment is often one glyph.
                    if offset == line.text.len()
                        && let Some((last, _)) = line.text.grapheme_indices(true).next_back()
                    {
                        let left = line.x_for_index(last);
                        if left <= local && local - left <= width - local {
                            offset = last;
                        }
                    }
                    let affinity = if offset == line.text.len() || local < line.x_for_index(offset) {
                        Affinity::Before
                    } else {
                        Affinity::After
                    };
                    SourcePoint::new(fragment.span.start + offset, affinity)
                }
            };
        }
        SourcePoint::new(self.end, Affinity::Before)
    }

    fn x_for(&self, byte: usize) -> Pixels {
        let byte = byte.saturating_sub(self.base);
        for fragment in self.fragments.iter() {
            if byte <= fragment.span.end {
                return self.x + fragment.x + fragment.x_for(byte);
            }
        }
        self.x + self.width
    }
}

impl Fragment {
    fn x_for(&self, byte: usize) -> Pixels {
        match &self.content {
            Content::Text { line, generated: true, .. } => {
                if byte < self.span.end { px(0.) } else { line.width }
            }
            Content::Text { line, .. } => {
                let offset = byte.clamp(self.span.start, self.span.end) - self.span.start;
                line.x_for_index(offset)
            }
            Content::Math { formula, .. } => {
                if byte <= self.span.start {
                    px(0.)
                } else {
                    formula.size.width
                }
            }
        }
    }
}

impl DocumentLayout {
    fn new(
        parts: &[Part],
        width: Pixels,
        wrap: bool,
        theme: Theme,
        typesetter: &mut Typesetter<'_>,
        prose: bool,
    ) -> Self {
        let first = parts.first().map_or(0, |part| part.span.start);
        let rows = Self::wrap_rows(parts, first, width, wrap, theme, typesetter, prose);
        Self::place(rows, width, theme, prose)
    }

    fn wrap_rows(
        parts: &[Part],
        first: usize,
        width: Pixels,
        wrap: bool,
        theme: Theme,
        typesetter: &mut Typesetter<'_>,
        prose: bool,
    ) -> Vec<Row> {
        let mut flow = Flow {
            rows: vec![Row::new(first)],
            indent: px(0.),
            width,
            wrap,
            prose,
            block_end: false,
            theme,
        };

        let mut lists = Vec::new();
        let mut skip = 0;
        for (i, part) in parts.iter().enumerate() {
            if i < skip {
                continue;
            }
            match part.block {
                Block::ListStart => {
                    let gutter = list_gutter(&parts[i + 1..], theme, typesetter);
                    lists.push((flow.indent, gutter));
                }
                Block::Item => {
                    flow.indent = lists.last().map_or(px(0.), |v| v.0);
                    flow.break_block(part.span.start);
                }
                Block::ListEnd => {
                    flow.indent = lists.pop().map_or(px(0.), |v| v.0);
                    flow.block_end = true;
                }
                Block::Cell { first: true, .. } => {
                    if let Some(len) = flow.table(&parts[i..], typesetter) {
                        skip = i + len;
                        continue;
                    }
                }
                _ => {}
            }
            if matches!(part.kind, PartKind::Generated(_)) && part.text.is_empty() {
                match part.block {
                    Block::End => flow.block_end = true,
                    Block::Start => flow.break_block(part.span.end),
                    _ => {}
                }
                continue;
            }
            if matches!(part.block, Block::Start | Block::Both)
                || flow.block_end && !part.text.starts_with(['\r', '\n']) {
                flow.break_block(part.span.start);
            }
            match &part.kind {
                PartKind::Text(style) => flow.text(part.span.start, &part.text, *style, typesetter),
                PartKind::Generated(style) => {
                    let mut content = shape(&part.text, *style, theme, typesetter);
                    if let Content::Text { generated, .. } = &mut content {
                        *generated = true;
                    }
                    flow.push(part.span, content);
                    if part.block == Block::Item {
                        let row = flow.row();
                        let gutter = lists.last().map_or(px(0.), |v| v.1);
                        row.x += (gutter - row.width).max(px(0.));
                        flow.indent = row.x + row.width;
                    }
                }
                PartKind::Math {
                    spans,
                    body,
                    number,
                    align,
                } => {
                    let display = part.block == Block::Both;
                    let (size, ink) = match part.block {
                        Block::Heading(level) => (heading_size(level), theme.heading),
                        _ => (BODY_SIZE, theme.formula_ink),
                    };
                    if let Some(formula) =
                        typesetter
                            .math
                            .formula(body, size, ink, display, typesetter.window)
                    {
                        flow.push(
                            part.span,
                            Content::Math {
                                formula,
                                spans: *spans,
                            },
                        );
                        if display {
                            let row = flow.row();
                            if let Some(at) = align {
                                row.alignment = typesetter
                                    .math
                                    .formula(
                                        &body[..*at],
                                        BODY_SIZE,
                                        theme.formula_ink,
                                        true,
                                        typesetter.window,
                                    )
                                    .map(|f| f.size.width);
                            }
                            if let Some(n) = number
                                && let Content::Text { line, .. } =
                                    shape(&format!("({n})"), TextStyle::Prose, theme, typesetter)
                            {
                                row.tag = Some((width - line.width, Rc::new(line)));
                            }
                            row.center(width, row.width / 2., row.width / 2.);
                        }
                    } else {
                        flow.text(part.span.start, &part.text, TextStyle::Source, typesetter);
                    }
                }
            }
            flow.block_end = matches!(part.block, Block::Both | Block::End);
        }

        flow.rows
    }

    fn place(mut rows: Vec<Row>, width: Pixels, theme: Theme, prose: bool) -> Self {
        // Align the first outer & in each consecutive group of display rows.
        for group in rows.split_mut(|row| row.alignment.is_none()) {
            let left = group.iter().map(|r| r.alignment.unwrap()).fold(px(0.), Pixels::max);
            let right = group.iter().map(|r| r.width - r.alignment.unwrap()).fold(px(0.), Pixels::max);
            for row in group {
                // A previous alignment group may have pushed this tag out.
                if let Some((x, tag)) = &mut row.tag {
                    *x = width - tag.width;
                }
                row.center(width, left, right);
            }
        }
        let mut height = px(0.);
        let mut line_top = px(0.);
        let mut content_width = width;
        for row in &mut rows {
            // Leave room between wrapped lines of full-height glyphs. Keep
            // explicit blank lines and slide layout at their original height.
            if prose && !row.fragments.is_empty() {
                row.descent = row.descent.max(px(31. - ROW_GAP) - row.ascent);
            }
            if !row.cell.as_ref().is_some_and(|c| c.continuation) {
                line_top = height;
                height += row.height();
            }
            row.top = line_top;
            content_width = content_width.max(row.x + row.width + px(2.));
            if let Some((x, tag)) = &mut row.tag {
                *x = (*x).max(row.x + row.width + px(12.));
                content_width = content_width.max(*x + tag.width);
            }
        }
        let mut source_order = Vec::new();
        if !rows.is_sorted_by_key(Row::source_start) {
            source_order.extend(0..rows.len());
            source_order.sort_by_key(|&i| rows[i].source_start());
        }
        Self {
            board: None,
            rows,
            source_order,
            size: size(content_width, height),
            theme,
        }
    }

    fn row_at(&self, p: Point<Pixels>) -> usize {
        let y = p.y;
        if self.board.is_some() {
            return self
                .rows
                .iter()
                .enumerate()
                .rev()
                .min_by(|(_, a), (_, b)| {
                    let distance = |r: &Row| {
                        let dx = (r.x - p.x).max(p.x - r.x - r.width).max(px(0.));
                        let dy = (r.top - y).max(y - r.top - r.height()).max(px(0.));
                        f32::from(dx).hypot(f32::from(dy))
                    };
                    distance(a).total_cmp(&distance(b))
                })
                .map_or(0, |(i, _)| i);
        }
        let mut index = self.rows.partition_point(|row| row.top <= y).saturating_sub(1);
        while index > 0 && self.rows[index].cell.as_ref().is_some_and(|cell| cell.continuation) {
            let left = &self.rows[index - 1];
            if p.x >= (left.x + left.width + self.rows[index].x) / 2. {
                break;
            }
            index -= 1;
        }
        index
    }

    fn row_for_point(&self, at: SourcePoint) -> usize {
        let precedes = |row: &Row| {
            row.source_start() < at.byte || row.source_start() == at.byte && at.affinity == Affinity::After
        };
        if self.source_order.is_empty() {
            self.rows.partition_point(precedes).saturating_sub(1)
        } else {
            let index = self.source_order.partition_point(|&i| precedes(&self.rows[i]));
            self.source_order[index.saturating_sub(1)]
        }
    }

    pub(crate) fn point_at(&self, position: Point<Pixels>, extend: bool) -> SourcePoint {
        self.rows[self.row_at(position)].point_at(position.x, extend)
    }

    pub(crate) fn source_at(&self, position: Point<Pixels>) -> Option<(SourcePoint, SourceRange)> {
        if position.y < px(0.) || position.y >= self.size.height {
            return None;
        }
        let row = self.rows.get(self.row_at(position))?;
        if position.y < row.top || position.y > row.top + row.height() {
            return None;
        }
        if let Some((x, tag)) = &row.tag
            && *x <= position.x && position.x <= *x + tag.width
            && let Some(Fragment { content: Content::Math { spans, .. }, .. }) = row.fragments.first()
        {
            let mut at = spans.inside(Side::End);
            at.byte += row.base;
            return Some((at, row.source_span(spans.whole)));
        }
        let fragment = row.fragments.iter().find(|fragment| {
            let (width, _, _) = fragment.content.metrics();
            let x = row.x + fragment.x;
            x <= position.x && position.x <= x + width
        })?;
        Some((row.point_at(position.x, false), row.source_span(fragment.span)))
    }

    pub(crate) fn line_edge(&self, from: SourcePoint, end: bool) -> SourcePoint {
        let row = &self.rows[self.row_for_point(from)];
        row.point_at(if end { px(f32::MAX) } else { px(-1.) }, true)
    }

    pub(crate) fn move_vertically(
        &self,
        from: SourcePoint,
        down: bool,
        desired_x: Option<Pixels>,
        extend: bool,
    ) -> Option<(SourcePoint, Pixels)> {
        let current = self.row_for_point(from);
        let x = desired_x.unwrap_or_else(|| self.rows[current].x_for(from.byte));
        if self.board.is_none() {
            let row = &self.rows[current];
            let y = if down { row.top + row.height() } else { row.top - px(1.) };
            if y < px(0.) || y >= self.size.height {
                return None;
            }
            return Some((self.point_at(point(x, y), extend), x));
        }
        let next = if down {
            current.checked_add(1)?
        } else {
            current.checked_sub(1)?
        };
        Some((self.rows.get(next)?.point_at(x, extend), x))
    }

    pub(crate) fn bounds(&self, at: SourcePoint, end: usize) -> Bounds<Pixels> {
        let row = &self.rows[self.row_for_point(at)];
        let start_x = row.x_for(at.byte);
        let end_x = row.x_for(end.min(row.base + row.end));
        Bounds::new(
            point(start_x.min(end_x), row.top),
            size((end_x - start_x).abs().max(px(1.)), row.height()),
        )
    }

    pub(crate) fn has_formula(&self, span: SourceRange) -> bool {
        self.rows.iter().any(|row| {
            row.fragments
                .iter()
                .any(|fragment| row.source_span(fragment.span) == span && matches!(fragment.content, Content::Math { .. }))
        })
    }

    fn paint(
        &self,
        origin: Point<Pixels>,
        selection: Selection,
        marked: Option<SourceRange>,
        cursor: Option<Rgba>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let selected = selection.range();
        let clip = window.content_mask().bounds;
        for row in &self.rows {
            let y = origin.y + row.top;
            if y + row.height() < clip.top() || y > clip.bottom() {
                continue;
            }
            let baseline = y + row.ascent;
            if let Some(cell) = &row.cell {
                cell.paint(origin.x, y, row.height(), self.theme, window);
            }
            if let Some((x, tag)) = &row.tag {
                let _ = tag.paint(
                    point(origin.x + *x, baseline - tag.ascent),
                    tag.ascent + tag.descent, TextAlign::Left, None, window, cx,
                );
            }
            let selected = row.local_range(selected);
            let marked = marked.map(|span| row.local_range(span));
            for fragment in row.fragments.iter() {
                let x = origin.x + row.x + fragment.x;
                let (width, ascent, descent) = fragment.content.metrics();
                let top = baseline - ascent;
                if matches!(fragment.content, Content::Text { source: true, .. }) {
                    window.paint_quad(fill(
                        Bounds::new(point(x, top - px(1.)), size(width, ascent + descent + px(2.))),
                        self.theme.source_background,
                    ));
                }
                let start = selected.start.max(fragment.span.start);
                let end = selected.end.min(fragment.span.end);
                if start < end {
                    let (left, right) = match fragment.content {
                        Content::Math { .. } | Content::Text { generated: true, .. } => (px(0.), width),
                        _ => (fragment.x_for(start), fragment.x_for(end)),
                    };
                    window.paint_quad(fill(
                        Bounds::new(
                            point(x + left.min(right), y),
                            size((right - left).abs().max(px(1.)), row.height()),
                        ),
                        self.theme.selection,
                    ));
                }
                match &fragment.content {
                    Content::Text { line, .. } => {
                        let _ =
                            line.paint(point(x, top), ascent + descent, TextAlign::Left, None, window, cx);
                    }
                    Content::Math { formula, .. } => formula.paint(point(x, top), window, cx),
                }
                if let Some(mark) = marked {
                    let start = mark.start.max(fragment.span.start);
                    let end = mark.end.min(fragment.span.end);
                    if start < end {
                        let from = fragment.x_for(start);
                        let to = fragment.x_for(end);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(x + from.min(to), baseline + px(2.)),
                                size((to - from).abs().max(px(1.)), px(1.)),
                            ),
                            self.theme.ime_underline,
                        ));
                    }
                }
            }
        }

        if let Some(color) = cursor.filter(|_| selected.start == selected.end || marked.is_some()) {
            let mut caret = self.bounds(selection.head, selection.head.byte);
            caret.origin += origin;
            window.paint_quad(fill(caret, color));
        }
    }
}

fn list_gutter(parts: &[Part], theme: Theme, typesetter: &Typesetter<'_>) -> Pixels {
    // Align the body of every item to the widest sibling
    // marker. Each nested list has its own hanging indent.
    let mut depth = 0;
    let mut gutter = px(32.);
    for marker in parts {
        match marker.block {
            Block::ListStart => depth += 1,
            Block::ListEnd if depth == 0 => break,
            Block::ListEnd => depth -= 1,
            Block::Item if depth == 0 => {
                let label = shape(&marker.text, TextStyle::Prose, theme, typesetter);
                gutter = gutter.max(label.metrics().0);
            }
            _ => {}
        }
    }
    gutter
}

struct Flow {
    rows: Vec<Row>,
    indent: Pixels,
    width: Pixels,
    wrap: bool,
    prose: bool,
    block_end: bool,
    theme: Theme,
}

impl Flow {
    fn new_line(&mut self, at: usize) {
        let mut next = Row::new(at);
        next.x = self.indent;
        self.rows.push(next);
    }

    fn row(&mut self) -> &mut Row {
        self.rows.last_mut().unwrap()
    }

    fn break_block(&mut self, at: usize) {
        if self.row().fragments.is_empty() && self.row().cell.is_none() {
            self.row().start = at;
            self.row().end = at;
            self.row().x = self.indent;
        } else {
            self.new_line(at);
        }
        self.block_end = false;
    }

    fn text(&mut self, start: usize, text: &str, style: TextStyle, typesetter: &Typesetter<'_>) {
        let mut at = start;
        // Both CRLF and individual CR/LF are visual line breaks with original byte spans.
        for line in text.split_inclusive('\n') {
            let (line, newline) = line.strip_suffix('\n').map_or((line, 0), |line| {
                line.strip_suffix('\r').map_or((line, 1), |line| (line, 2))
            });
            let mut pieces = line.split('\r').peekable();
            while let Some(piece) = pieces.next() {
                if self.block_end && !piece.is_empty() {
                    self.break_block(at);
                }
                self.line(at, piece, style, typesetter);
                at += piece.len();
                if pieces.peek().is_some() {
                    at += 1;
                    self.new_line(at);
                    self.block_end = false;
                }
            }
            if newline > 0 {
                at += newline;
                self.new_line(at);
                self.block_end = false;
            }
        }
        if text.is_empty() && matches!(style, TextStyle::Heading(_)) {
            self.push(SourceRange::new(at, at), shape(text, style, self.theme, typesetter));
        }
    }

    fn line(&mut self, mut at: usize, text: &str, style: TextStyle, typesetter: &Typesetter<'_>) {
        // The list already supplies its own indentation. Source alignment
        // spaces before a display must not create a blank line of glyphs.
        let text = if self.indent > px(0.) && self.row().fragments.is_empty() && style == TextStyle::Prose {
            let body = text.trim_start_matches([' ', '\t']);
            at += text.len() - body.len();
            body
        } else {
            text
        };
        if text.is_empty() {
            return;
        }
        if !self.wrap {
            self.push(
                SourceRange::new(at, at + text.len()),
                shape(text, style, self.theme, typesetter),
            );
            return;
        }
        // Keep opening brackets with the following word and sentence
        // punctuation with the preceding one, including during preedit.
        let mut start = 0;
        for (index, word) in text.split_word_bound_indices() {
            let end = index + word.len();
            if self.prose
                && matches!(style, TextStyle::Prose | TextStyle::Comment)
                && end < text.len()
                && (word.ends_with(['（', '「', '『'])
                    || text[end..].starts_with(['、', '。', '，', '．', '）', '」', '』']))
            {
                continue;
            }
            let word = &text[start..end];
            start = end;
            let shaped = shape(word, style, self.theme, typesetter);
            if shaped.metrics().0 <= self.width - self.indent || word.graphemes(true).count() == 1 {
                self.push(SourceRange::new(at, at + word.len()), shaped);
                at += word.len();
            } else {
                for grapheme in word.graphemes(true) {
                    let end = at + grapheme.len();
                    self.push(
                        SourceRange::new(at, end),
                        shape(grapheme, style, self.theme, typesetter),
                    );
                    at = end;
                }
            }
        }
    }

    fn push(&mut self, span: SourceRange, content: Content) {
        let (width, ascent, descent) = content.metrics();
        let max_width = self.width - self.row().x;
        if self.wrap && !self.row().fragments.is_empty() && self.row().width + width > max_width {
            self.new_line(span.start);
        }
        let row = self.row();
        let x = row.width;
        row.width += width;
        row.end = span.end;
        row.ascent = row.ascent.max(ascent);
        row.descent = row.descent.max(descent);
        Rc::get_mut(&mut row.fragments)
            .expect("only newly wrapped rows accept fragments")
            .push(Fragment { span, x, content });
    }
}

fn heading_size(level: HeadingLevel) -> f32 {
    match level {
        HeadingLevel::Chapter => 36.,
        HeadingLevel::Section => 32.,
        HeadingLevel::Subsection => 24.,
        HeadingLevel::Subsubsection => 21.,
        _ => BODY_SIZE,
    }
}

fn shape(text: &str, style: TextStyle, theme: Theme, typesetter: &Typesetter<'_>) -> Content {
    shape_with_font(
        text,
        style,
        theme,
        typesetter.window,
        typesetter.font.clone(),
    )
}

fn shape_with_font(
    text: &str,
    style: TextStyle,
    theme: Theme,
    window: &Window,
    mut face: Font,
) -> Content {
    let (font_size, color) = match style {
        TextStyle::Prose => (BODY_SIZE, theme.text),
        TextStyle::Comment => (BODY_SIZE, theme.muted_text),
        TextStyle::Emphasis => {
            face.style = gpui_kit::FontStyle::Italic;
            (BODY_SIZE, theme.text)
        }
        TextStyle::Theorem | TextStyle::Missing => {
            face.weight = gpui_kit::FontWeight::BOLD;
            (BODY_SIZE, if style == TextStyle::Missing { theme.source_text } else { theme.heading })
        }
        TextStyle::Source => {
            face = font("monospace");
            (16., theme.source_text)
        }
        TextStyle::Heading(level) => {
            face.weight = gpui_kit::FontWeight::BOLD;
            (heading_size(level), theme.heading)
        }
    };
    let runs = [TextRun {
        len: text.len(),
        font: face,
        color: color.into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let line = window
        .text_system()
        .shape_line(text.to_owned().into(), px(font_size), &runs, None);
    Content::Text {
        line,
        source: style == TextStyle::Source,
        generated: false,
    }
}
