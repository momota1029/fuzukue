//! A visual projection over source byte ranges. Editing stays in the input buffer.
use std::{ops::Range, rc::Rc, sync::Arc};

use gpui::{
    App, Bounds, Context, Font, HighlightStyle, Pixels, Point, SharedString, Size, Window, px,
};

use crate::input::{InputBaseState, InputModeKind, Rope, RopeExt as _};

pub type SourceSpanPainter = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;
pub type SourceSpanProvider =
    Rc<dyn Fn(&Rope, &SourceViewport, &Window, &mut App) -> SourceProjection>;

/// A line-aligned viewport and nearby source, measured in UTF-8 bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceViewport {
    pub revision: u64,
    pub bytes: Range<usize>,
}
pub type SourceLinkHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;

#[derive(Default)]
pub struct SourceProjection {
    pub spans: Vec<SourceSpan>,
    /// Editable code bodies in source bytes, excluding their delimiters.
    /// Each visible fragment uses TextView's code typography and box.
    pub inline_code: Vec<Range<usize>>,
    /// Extra advance in ems between two source edges. A nonempty interval
    /// contributes only when entirely covered by zero-width replacements.
    pub inline_gaps: Vec<(Range<usize>, f32)>,
    pub styles: Vec<(Range<usize>, HighlightStyle)>,
    pub links: Vec<(Range<usize>, SharedString)>,
    pub fonts: Vec<(Range<usize>, Font)>,
    pub indexed: bool,
    pub font_scale: f32,
}

pub(crate) type CodeRange = (Range<usize>, Rc<crate::text::InlineCodeStyle>);

/// Split a visible slice in exactly the same places for wrapping and painting.
/// A continuation gets its own insets, without inserting any source bytes.
pub(crate) fn code_parts(
    code: &[CodeRange],
    origin: usize,
    mut part: Range<usize>,
) -> impl Iterator<Item = (Range<usize>, Option<&Rc<crate::text::InlineCodeStyle>>)> {
    let mut index = code.partition_point(|(range, _)| range.end <= origin + part.start);
    std::iter::from_fn(move || {
        if part.is_empty() {
            return None;
        }
        let start = part.start;
        if let Some((range, style)) = code.get(index) {
            if range.start <= origin + start {
                index += 1;
                part.start = part.end.min(range.end - origin);
                return Some((start..part.start, Some(style)));
            }
            part.start = part.end.min(range.start - origin);
        } else {
            part.start = part.end;
        }
        Some((start..part.start, None))
    })
}

/// Shift glyphs within a shaped run, preserving the shaper's byte indices
/// for caret movement, hit testing, selection and composition. Apply before
/// tab expansion so the following tab still lands on its normal stop.
pub(super) fn apply_inline_gaps(
    line: &mut Arc<gpui::LineLayout>,
    start: usize,
    metrics: &[(Range<usize>, Pixels)],
) {
    let first = metrics.partition_point(|(r, _)| r.start < start);
    let mut shifts = smallvec::SmallVec::<[(usize, Pixels); 8]>::new();
    let mut advance = px(0.);
    for (range, width) in &metrics[first..] {
        if range.start >= start + line.len {
            break;
        }
        if range.is_empty() {
            advance += *width;
            shifts.push((range.start - start, advance));
        }
    }
    if shifts.is_empty() {
        return;
    }
    let layout = Arc::make_mut(line);
    for glyph in layout.runs.iter_mut().flat_map(|run| &mut run.glyphs) {
        let count = shifts.partition_point(|&(at, _)| at <= glyph.index);
        if count > 0 {
            glyph.position.x += shifts[count - 1].1;
        }
    }
    layout.width += advance;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceSpanCommand {
    Left,
    Right,
    Up,
    Down,
    NextSlot,
    PreviousSlot,
    Expand,
}

pub type SourceSpanPreviewPainter = Rc<dyn Fn(Bounds<Pixels>, Range<usize>, &mut Window, &mut App)>;
pub type SourceSpanNavigator =
    Rc<dyn Fn(SourceSpanCommand, Range<usize>, usize) -> Option<Range<usize>>>;

/// Optional source-coordinate interactions for a span while its source is open.
#[derive(Clone)]
pub struct SourceSpanEditor {
    pub preview: SourceSpanPreviewPainter,
    pub navigate: SourceSpanNavigator,
}

/// A paintable replacement for a source range. Inline replacements participate
/// in wrapping. Overlay replacements keep the original source geometry.
#[derive(Clone)]
pub struct SourceSpan {
    pub range: Range<usize>,
    /// Reveal this marker while the caret, selection or preedit is inside
    /// this construct. None keeps the individual marker or formula behavior.
    pub reveal: Option<Range<usize>>,
    pub size: Size<Pixels>,
    pub display: bool,
    pub inline: bool,
    pub paint: SourceSpanPainter,
    pub editor: Option<SourceSpanEditor>,
}

#[path = "source_caret_motion.rs"]
mod source_caret_motion;
pub(super) use source_caret_motion::{CaretMotion, selection_fraction};

pub(super) struct SourcePresentation {
    provider: SourceSpanProvider,
    pub(super) motion: CaretMotion,
    cache: Option<PresentationCache>,
    jump_from_open: Vec<Range<usize>>,
    motion_revision: u64,
    hitboxes: Vec<(Bounds<Pixels>, Range<usize>)>,
    hitbox_revision: Option<u64>,
    links: Vec<(Bounds<Pixels>, SharedString)>,
    link_handler: Option<SourceLinkHandler>,
    pressed_link: Option<(Point<Pixels>, SharedString)>,
    manages_fonts: bool,
}

struct PresentationCache {
    viewport: SourceViewport,
    font_key: (Pixels, gpui::Hsla),
    projection: SourceProjection,
}

impl<M: InputModeKind> InputBaseState<M> {
    pub fn set_source_span_provider(
        &mut self,
        provider: SourceSpanProvider,
        cx: &mut Context<Self>,
    ) {
        if let Some(presentation) = &mut self.source_presentation {
            presentation.provider = provider;
            presentation.cache = None;
            cx.notify();
            return;
        }
        self.source_presentation = Some(Box::new(SourcePresentation {
            provider,
            motion: CaretMotion::default(),
            cache: None,
            jump_from_open: Vec::new(),
            motion_revision: self.document_revision,
            hitboxes: Vec::new(),
            hitbox_revision: None,
            links: Vec::new(),
            link_handler: None,
            pressed_link: None,
            manages_fonts: false,
        }));
        cx.notify();
    }

    /// Invalidate presentation metrics when the installed provider's inputs change.
    pub fn refresh_source_span_provider(
        &mut self,
        provider: &SourceSpanProvider,
        cx: &mut Context<Self>,
    ) {
        if let Some(presentation) = &mut self.source_presentation
            && Rc::ptr_eq(&presentation.provider, provider)
        {
            presentation.cache = None;
            cx.notify();
        }
    }

    pub(super) fn source_motion(&mut self, motion: CaretMotion) {
        if let Some(presentation) = self.source_presentation.as_mut() {
            if motion == CaretMotion::Jump {
                if self.document_revision != presentation.motion_revision {
                    presentation.jump_from_open.clear();
                } else if presentation.motion != CaretMotion::Jump {
                    presentation.jump_from_open = presentation
                        .cache
                        .as_ref()
                        .into_iter()
                        .flat_map(|cache| cache.projection.spans.iter())
                        .filter(|span| span.editor.is_some())
                        .filter(|span| {
                            presentation.motion.opens(
                                &span.range,
                                self.selections
                                    .iter()
                                    .map(|selection| selection.cursor_offset()),
                                None,
                                false,
                            )
                        })
                        .map(|span| span.range.clone())
                        .collect();
                }
            }
            presentation.motion = motion;
            presentation.motion_revision = self.document_revision;
            presentation.hitbox_revision = None;
        }
    }

    pub fn set_source_link_handler(&mut self, handler: SourceLinkHandler) {
        if let Some(presentation) = &mut self.source_presentation {
            presentation.link_handler = Some(handler);
        }
    }

    /// Whether the current projection uses an index of this document revision.
    pub fn source_presentation_is_indexed(&self) -> bool {
        self.source_projection()
            .is_some_and(|projection| projection.indexed)
    }

    pub(super) fn source_styles(&self) -> &[(Range<usize>, HighlightStyle)] {
        self.source_projection()
            .map_or(&[], |projection| &projection.styles)
    }

    pub(super) fn source_links(&self) -> &[(Range<usize>, SharedString)] {
        self.source_projection()
            .map_or(&[], |projection| &projection.links)
    }

    fn source_projection(&self) -> Option<&SourceProjection> {
        let cache = self.source_presentation.as_ref()?.cache.as_ref()?;
        (cache.viewport.revision == self.document_revision).then_some(&cache.projection)
    }

    pub(super) fn set_source_link_hitboxes(&mut self, links: Vec<(Bounds<Pixels>, SharedString)>) {
        if let Some(presentation) = &mut self.source_presentation {
            presentation.links = links;
        }
    }

    pub(super) fn press_source_link(&mut self, point: Point<Pixels>, plain_click: bool) -> bool {
        let Some(presentation) = &mut self.source_presentation else {
            return false;
        };
        presentation.pressed_link = None;
        if plain_click
            && presentation.link_handler.is_some()
            && presentation.hitbox_revision == Some(self.document_revision)
            && let Some((_, url)) = presentation
                .links
                .iter()
                .find(|(bounds, _)| bounds.contains(&point))
        {
            presentation.pressed_link = Some((point, url.clone()));
        }
        presentation.pressed_link.is_some()
    }

    pub(super) fn release_source_link(
        &mut self,
        point: Point<Pixels>,
        plain_click: bool,
    ) -> Option<(SourceLinkHandler, SharedString)> {
        let selection_is_empty = self.selected_range().is_empty();
        let presentation = self.source_presentation.as_mut()?;
        let (start, url) = presentation.pressed_link.take()?;
        let handler = presentation.link_handler.clone()?;
        (plain_click
            && (start.x - point.x).abs() < gpui::px(4.)
            && (start.y - point.y).abs() < gpui::px(4.)
            && selection_is_empty)
            .then_some((handler, url))
    }

    pub(super) fn has_source_presentation(&self) -> bool {
        self.source_presentation.is_some()
    }

    pub(super) fn source_click_jumps(&self) -> bool {
        self.source_presentation
            .as_ref()
            .is_some_and(|p| p.link_handler.is_some())
    }

    pub(super) fn source_span_at(&self, point: Point<Pixels>) -> Option<Range<usize>> {
        self.visible_source_span_bounds()
            .iter()
            .find_map(|(bounds, range)| bounds.contains(&point).then(|| range.clone()))
    }

    /// Bounds of rendered source replacements in the last laid-out viewport.
    pub fn visible_source_span_bounds(&self) -> &[(Bounds<Pixels>, Range<usize>)] {
        self.source_presentation
            .as_ref()
            .filter(|presentation| presentation.hitbox_revision == Some(self.document_revision))
            .map_or(&[], |presentation| &presentation.hitboxes)
    }

    pub(super) fn set_source_span_hitboxes(
        &mut self,
        hitboxes: Vec<(Bounds<Pixels>, Range<usize>)>,
    ) {
        if let Some(presentation) = &mut self.source_presentation {
            presentation.hitboxes = hitboxes;
            presentation.hitbox_revision = Some(self.document_revision);
        }
    }

    pub(super) fn source_span_request(
        &self,
        bytes: Range<usize>,
        window: &Window,
    ) -> Option<(SourceSpanProvider, Rope, SourceViewport)> {
        let presentation = self.source_presentation.as_ref()?;
        let viewport = SourceViewport {
            revision: self.document_revision,
            bytes,
        };
        let font_key = Self::source_span_font_key(window);
        presentation
            .cache
            .as_ref()
            .is_none_or(|cache| cache.viewport != viewport || cache.font_key != font_key)
            .then(|| (presentation.provider.clone(), self.text.clone(), viewport))
    }

    fn source_span_font_key(window: &Window) -> (Pixels, gpui::Hsla) {
        let style = window.text_style();
        (style.font_size.to_pixels(window.rem_size()), style.color)
    }

    pub(super) fn cache_source_spans(
        &mut self,
        mut projection: SourceProjection,
        viewport: SourceViewport,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let font_key = Self::source_span_font_key(window);
        let spans = &mut projection.spans;
        spans.retain(|span| {
            let range = &span.range;
            !range.is_empty()
                && range.end <= self.text.len()
                && [range.start, range.end]
                    .into_iter()
                    .all(|offset| self.text.clip_offset(offset, sum_tree::Bias::Left) == offset)
        });
        spans.sort_by_key(|span| span.range.start);
        let mut end = 0;
        spans.retain(|span| {
            if span.range.start < end {
                return false;
            }
            end = span.range.end;
            true
        });
        projection.inline_gaps.retain(|(range, em)| {
            range.start <= range.end
                && range.end < self.text.len()
                && em.is_finite()
                && *em > 0.
                && self.text.clip_offset(range.end, sum_tree::Bias::Left) == range.end
        });
        projection.inline_gaps.sort_by_key(|(range, _)| range.end);
        let mut code = Vec::new();
        if !projection.inline_code.is_empty() {
            let style = Rc::new(crate::text::InlineCodeStyle::resolve(window, cx));
            projection.inline_code.sort_by_key(|r| r.start);
            let mut end = 0;
            for range in projection.inline_code.drain(..) {
                if range.is_empty()
                    || range.start < end
                    || range.end > self.text.len()
                    || [range.start, range.end]
                        .into_iter()
                        .any(|offset| self.text.clip_offset(offset, sum_tree::Bias::Left) != offset)
                {
                    continue;
                }
                end = range.end;
                projection
                    .styles
                    .push((range.clone(), style.text_highlight()));
                code.push((range, style.clone()));
            }
        }
        self.display_map.set_inline_code(code, cx);
        if let Some(presentation) = &mut self.source_presentation {
            if !projection.fonts.is_empty() || presentation.manages_fonts {
                self.display_map.set_font_decorations(
                    std::mem::take(&mut projection.fonts),
                    projection.font_scale,
                    cx,
                );
                presentation.manages_fonts = true;
            }
            presentation.cache = Some(PresentationCache {
                viewport,
                font_key,
                projection,
            });
            // The parent preview reads the active span before this prepaint.
            if self.active_source_span().is_some() {
                cx.notify();
            }
        }
    }

    fn source_span_is_open(&self, presentation: &SourcePresentation, span: &SourceSpan) -> bool {
        let marked = self.ime_marked_range.map(|range| range.start..range.end);
        if let Some(group) = &span.reveal {
            // At either outer edge typing would insert outside the construct.
            let inside = |range: Range<usize>| range.start < group.end && group.start < range.end;
            return marked.is_some_and(inside)
                || self.selections.iter().any(|selection| inside(selection.start..selection.end));
        }
        let carets = self
            .selections
            .iter()
            .map(|selection| selection.cursor_offset());
        if span.editor.is_none() {
            return source_caret_motion::marker_touched(&span.range, carets);
        }
        presentation.motion.opens(
            &span.range,
            carets,
            marked.as_ref(),
            presentation.motion_revision == self.document_revision
                && presentation.jump_from_open.contains(&span.range),
        )
    }

    /// Only horizontal arrows use this boundary. Deletion and IME replacement
    /// still address the original graphemes in the input buffer.
    pub(super) fn horizontal_step(&self, offset: usize, forward: bool) -> usize {
        let next = if forward {
            self.next_boundary(offset)
        } else {
            self.previous_boundary(offset)
        };
        let Some(projection) = self.source_projection() else {
            return next;
        };
        let spans = &projection.spans;
        let index = spans.partition_point(|span| span.range.end <= next);
        if let Some(span) = spans.get(index)
            && span.reveal.is_some()
            && span.range.start < next
            && let Some(presentation) = &self.source_presentation
            && !self.source_span_is_open(presentation, span)
        {
            return if forward { span.range.end } else { span.range.start };
        }
        next
    }

    /// Source delimiters replaced by the current presentation, in byte order.
    pub fn concealed_source_markers(&self, window: &Window) -> Vec<Range<usize>> {
        self.closed_source_spans(self.focus_handle.is_focused(window))
            .into_iter()
            .filter(|span| span.editor.is_none())
            .map(|span| span.range.clone())
            .collect()
    }

    pub(super) fn closed_source_spans(&self, focused: bool) -> Vec<&SourceSpan> {
        let Some(presentation) = &self.source_presentation else {
            return Vec::new();
        };
        let Some(cache) = &presentation.cache else {
            return Vec::new();
        };
        cache
            .projection
            .spans
            .iter()
            .filter(|span| !focused || !self.source_span_is_open(presentation, span))
            .collect()
    }

    pub(super) fn source_inline_metrics(
        &self,
        focused: bool,
        line_height: Pixels,
        text_size: Pixels,
        wrap_width: Option<Pixels>,
    ) -> Vec<(Range<usize>, Pixels)> {
        let mut spans = self
            .closed_source_spans(focused)
            .into_iter()
            .filter(|span| span.inline)
            .map(|span| {
                let scale = (line_height / span.size.height).min(1.);
                let width = span.size.width * scale;
                (
                    span.range.clone(),
                    width.min(wrap_width.unwrap_or(width).max(px(1.))),
                )
            })
            .peekable();
        let gaps = self.source_projection().map_or(&[][..], |p| &p.inline_gaps);
        if gaps.is_empty() {
            return spans.collect();
        }
        // Merge the two ordered lists once. A revealed delimiter, visible
        // replacement, or any other intervening text breaks the adjacency.
        let mut metrics = Vec::with_capacity(gaps.len() + spans.size_hint().1.unwrap_or(0));
        for (gap, em) in gaps {
            let mut covered = gap.start;
            while let Some((range, width)) = spans.next_if(|(r, _)| r.end <= gap.end) {
                if range.start == covered && width == px(0.) {
                    covered = range.end;
                }
                metrics.push((range, width));
            }
            if covered == gap.end && spans.peek().is_none_or(|(r, _)| r.start >= gap.end) {
                // Empty metrics consume no bytes, create no cursor stop and
                // never participate in marker reveal or hitboxes.
                metrics.push((gap.end..gap.end, text_size * *em));
            }
        }
        metrics.extend(spans);
        metrics
    }

    fn active_source_span(&self) -> Option<&SourceSpan> {
        let presentation = self.source_presentation.as_ref()?;
        let cache = presentation.cache.as_ref()?;
        if cache.viewport.revision != self.document_revision {
            return None;
        }
        let offset = self.cursor();
        cache
            .projection
            .spans
            .iter()
            .filter(|span| span.editor.is_some() && self.source_span_is_open(presentation, span))
            .min_by_key(|span| {
                (
                    offset.abs_diff(offset.clamp(span.range.start, span.range.end)),
                    span.range.start != offset,
                )
            })
    }

    /// The open span and current source selection, for an editor's preview.
    pub fn source_span_preview(
        &self,
        window: &Window,
    ) -> Option<(Size<Pixels>, SourceSpanPainter)> {
        if !self.focus_handle.is_focused(window) {
            return None;
        }
        let span = self.active_source_span()?;
        let preview = span.editor.as_ref()?.preview.clone();
        let selection = if self.ime_marked_range.is_some() {
            self.cursor()..self.cursor()
        } else {
            self.selected_range()
        };
        Some((
            span.size,
            Rc::new(move |bounds, window, cx| {
                preview(bounds, selection.clone(), window, cx);
            }),
        ))
    }

    /// Apply a structural command with the normal document selection and edit history.
    pub fn navigate_source_span(
        &mut self,
        command: SourceSpanCommand,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.focus_handle.is_focused(window)
            || !self.is_editable()
            || !self.selections.is_single()
            || self.ime_marked_range.is_some()
            || M::is_context_menu_open(self, cx)
            || M::has_inline_completion(self)
        {
            return false;
        }
        let Some(span) = self.active_source_span() else {
            return false;
        };
        let selection = self.selected_range();
        if selection.start < span.range.start
            || selection.end > span.range.end
            || (!selection.is_empty()
                && matches!(command, SourceSpanCommand::Left | SourceSpanCommand::Right))
        {
            return false;
        }
        let Some(target) = span
            .editor
            .as_ref()
            .and_then(|editor| (editor.navigate)(command, selection, self.cursor()))
        else {
            return false;
        };
        if target.is_empty() {
            self.move_to(target.start, None, cx);
        } else {
            self.set_selected_range(target, cx);
        }
        self.source_motion(CaretMotion::Step);
        true
    }
}
