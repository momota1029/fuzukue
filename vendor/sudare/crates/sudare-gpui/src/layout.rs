mod slides;
mod table;
pub(crate) use slides::Drag;
type Slides = (Rc<crate::slides::Deck>, crate::Beamer);
use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    App, AvailableSpace, Bounds, Element, ElementId, ElementInputHandler, Entity, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Point, Rgba, ShapedLine, Size, Style, TextAlign,
    TextRun, Window, canvas, div, fill, font, point, prelude::*, px, relative, size,
};
use sudare_core::{Affinity, HeadingLevel, MathSpans, Selection, Side, SourcePoint, SourceRange};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    SudaRe, Theme,
    math::{Formula, GlyphFonts},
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

pub(crate) struct DocumentElement {
    pub view: Entity<SudaRe>,
    pub parts: Rc<[Part]>,
    pub slides: Option<Slides>,
    pub wrap: bool,
    pub theme: Theme,
}

type Measured = Rc<RefCell<Option<(Pixels, Rc<DocumentLayout>)>>>;

impl IntoElement for DocumentElement {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for DocumentElement {
    type RequestLayoutState = Measured;
    type PrepaintState = Rc<DocumentLayout>;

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
        _: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.flex_shrink = 0.;
        let parts = self.parts.clone();
        let slides = self.slides.clone();
        let wrap = self.wrap;
        let theme = self.theme;
        let measured: Measured = Rc::new(RefCell::new(None));

        let id = window.request_measured_layout(style, {
            let measured = measured.clone();
            move |known, available, window, _| {
                let width = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => width,
                    _ => window.viewport_size().width,
                });
                let mut measured = measured.borrow_mut();
                let layout = match measured.as_ref() {
                    Some((previous, layout)) if *previous == width => layout.clone(),
                    _ => {
                        let layout = Rc::new(DocumentLayout::build(
                            &parts,
                            width,
                            wrap,
                            theme,
                            window,
                            slides.as_ref(),
                        ));
                        *measured = Some((width, layout.clone()));
                        layout
                    }
                };
                size(known.width.unwrap_or(layout.size.width), layout.size.height)
            }
        });
        (id, measured)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        measured: &mut Self::RequestLayoutState,
        window: &mut Window,
        _: &mut App,
    ) -> Self::PrepaintState {
        measured
            .borrow()
            .as_ref()
            .filter(|(width, _)| *width == bounds.size.width)
            .map(|(_, layout)| layout.clone())
            .unwrap_or_else(|| {
                Rc::new(DocumentLayout::build(
                    &self.parts,
                    bounds.size.width,
                    self.wrap,
                    self.theme,
                    window,
                    self.slides.as_ref(),
                ))
            })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        layout: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let view = self.view.read(cx);
        let cursor = view.focus.is_focused(window).then(|| view.cursor_color());
        let selection = view.input_selection();
        let marked = view.composition.as_ref().map(|mark| mark.marked);
        let focus = view.focus.clone();
        if cursor.is_some() && !view.read_only {
            window.handle_input(&focus, ElementInputHandler::new(bounds, self.view.clone()), cx);
        }
        // Keep tracking the drag even when it temporarily leaves this element.
        let owner = self.view.clone();
        window.on_mouse_event(move |event: &gpui_kit::MouseMoveEvent, phase, window, cx| {
            if phase.capture() && (owner.read(cx).press.is_some() || owner.read(cx).drag.is_some()) {
                owner.update(cx, |view, cx| view.mouse_move(event, window, cx));
            }
        });
        let owner = self.view.clone();
        let clip = window.content_mask().bounds;
        window.on_mouse_event(move |event: &gpui_kit::LongPressEvent, phase, window, cx| {
            if phase.bubble()
                && (window.has_long_press_capture(&owner)
                    || clip.contains(&event.start_position) && bounds.contains(&event.start_position))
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
        self.view.update(cx, |view, cx| {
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

struct Row {
    cell: Option<table::Position>,
    tag: Option<(Pixels, ShapedLine)>,
    alignment: Option<Pixels>,
    start: usize,
    end: usize,
    top: Pixels,
    x: Pixels,
    width: Pixels,
    ascent: Pixels,
    descent: Pixels,
    fragments: Vec<Fragment>,
}

struct Fragment {
    span: SourceRange,
    x: Pixels,
    content: Content,
}

enum Content {
    Text { line: ShapedLine, source: bool, generated: bool },
    Math { formula: Formula, spans: MathSpans },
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
            fragments: Vec::new(),
        }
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
        let x = x - self.x;
        if x < px(0.) || self.fragments.is_empty() {
            return SourcePoint::new(self.start, Affinity::After);
        }
        for fragment in &self.fragments {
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
        for fragment in &self.fragments {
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
    pub(crate) fn new(parts: &[Part], width: Pixels, wrap: bool, theme: Theme, window: &Window, prose: bool) -> Self {
        let first = parts.first().map_or(0, |part| part.span.start);
        let mut flow = Flow {
            rows: vec![Row::new(first)],
            indent: px(0.),
            width,
            wrap,
            prose,
            block_end: false,
            theme,
        };
        let mut fonts = GlyphFonts::default();
        let mut lists = Vec::new();
        let mut skip = 0;
        for (i, part) in parts.iter().enumerate() {
            if i < skip {
                continue;
            }
            match part.block {
                Block::ListStart => {
                    let gutter = list_gutter(&parts[i + 1..], theme, window);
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
                    if let Some(len) = flow.table(&parts[i..], window) {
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
                PartKind::Text(style) => flow.text(part.span.start, &part.text, *style, window),
                PartKind::Generated(style) => {
                    let mut content = shape(&part.text, *style, theme, window);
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
                PartKind::Math { spans, body, number, align } => {
                    let display = part.block == Block::Both;
                    let (size, ink) = match part.block {
                        Block::Heading(level) => (heading_size(level), theme.heading),
                        _ => (BODY_SIZE, theme.formula_ink),
                    };
                    if let Some(formula) =
                        Formula::new(body, size, ink, display, window, &mut fonts)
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
                                row.alignment = Formula::new(
                                    &body[..*at], BODY_SIZE, theme.formula_ink, true, window, &mut fonts,
                                ).map(|f| f.size.width);
                            }
                            if let Some(n) = number
                                && let Content::Text { line, .. } =
                                    shape(&format!("({n})"), TextStyle::Prose, theme, window)
                            {
                                row.tag = Some((width - line.width, line));
                            }
                            row.center(width, row.width / 2., row.width / 2.);
                        }
                    } else {
                        flow.text(part.span.start, &part.text, TextStyle::Source, window);
                    }
                }
            }
            flow.block_end = matches!(part.block, Block::Both | Block::End);
        }

        // Align the first outer & in each consecutive group of display rows.
        for group in flow.rows.split_mut(|row| row.alignment.is_none()) {
            let left = group.iter().map(|r| r.alignment.unwrap()).fold(px(0.), Pixels::max);
            let right = group.iter().map(|r| r.width - r.alignment.unwrap()).fold(px(0.), Pixels::max);
            for row in group {
                row.center(width, left, right);
            }
        }
        let mut height = px(0.);
        let mut line_top = px(0.);
        let mut content_width = width;
        for row in &mut flow.rows {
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
        if !flow.rows.is_sorted_by_key(|row| row.start) {
            source_order.extend(0..flow.rows.len());
            source_order.sort_by_key(|&i| flow.rows[i].start);
        }
        Self {
            board: None,
            rows: flow.rows,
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
            row.start < at.byte || row.start == at.byte && at.affinity == Affinity::After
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
            return Some((spans.inside(Side::End), spans.whole));
        }
        let fragment = row.fragments.iter().find(|fragment| {
            let (width, _, _) = fragment.content.metrics();
            let x = row.x + fragment.x;
            x <= position.x && position.x <= x + width
        })?;
        Some((row.point_at(position.x, false), fragment.span))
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
        let end_x = row.x_for(end.min(row.end));
        Bounds::new(
            point(start_x.min(end_x), row.top),
            size((end_x - start_x).abs().max(px(1.)), row.height()),
        )
    }

    pub(crate) fn has_formula(&self, span: SourceRange) -> bool {
        self.rows.iter().any(|row| {
            row.fragments
                .iter()
                .any(|fragment| fragment.span == span && matches!(fragment.content, Content::Math { .. }))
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
            for fragment in &row.fragments {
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

fn list_gutter(parts: &[Part], theme: Theme, window: &Window) -> Pixels {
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
                let label = shape(&marker.text, TextStyle::Prose, theme, window);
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

    fn text(&mut self, start: usize, text: &str, style: TextStyle, window: &Window) {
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
                self.line(at, piece, style, window);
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
            self.push(SourceRange::new(at, at), shape(text, style, self.theme, window));
        }
    }

    fn line(&mut self, mut at: usize, text: &str, style: TextStyle, window: &Window) {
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
                shape(text, style, self.theme, window),
            );
            return;
        }
        // Keep opening brackets with the following word and sentence
        // punctuation with the preceding one, including during preedit.
        let mut start = 0;
        for (index, word) in text.split_word_bound_indices() {
            let end = index + word.len();
            if self.prose && style == TextStyle::Prose && end < text.len()
                && (word.ends_with(['（', '「', '『'])
                    || text[end..].starts_with(['、', '。', '，', '．', '）', '」', '』']))
            {
                continue;
            }
            let word = &text[start..end];
            start = end;
            let shaped = shape(word, style, self.theme, window);
            if shaped.metrics().0 <= self.width - self.indent || word.graphemes(true).count() == 1 {
                self.push(SourceRange::new(at, at + word.len()), shaped);
                at += word.len();
            } else {
                for grapheme in word.graphemes(true) {
                    let end = at + grapheme.len();
                    self.push(
                        SourceRange::new(at, end),
                        shape(grapheme, style, self.theme, window),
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
        row.fragments.push(Fragment { span, x, content });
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

fn shape(text: &str, style: TextStyle, theme: Theme, window: &Window) -> Content {
    let mut face = window.text_style().font();
    let (font_size, color) = match style {
        TextStyle::Prose => (BODY_SIZE, theme.text),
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
