//! A visual projection over source byte ranges. Editing stays in the input buffer.
use std::{ops::Range, rc::Rc};

use gpui::{App, Bounds, Context, Pixels, Point, Size, Window};

use crate::input::{InputBaseState, InputModeKind, Rope, RopeExt as _};

pub type SourceSpanPainter = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;
pub type SourceSpanProvider = Rc<dyn Fn(&Rope, &Window, &mut App) -> Vec<SourceSpan>>;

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

pub type SourceSpanPreviewPainter =
    Rc<dyn Fn(Bounds<Pixels>, Range<usize>, &mut Window, &mut App)>;
pub type SourceSpanNavigator =
    Rc<dyn Fn(SourceSpanCommand, Range<usize>, usize) -> Option<Range<usize>>>;

/// Optional source-coordinate interactions for a span while its source is open.
pub struct SourceSpanEditor {
    pub preview: SourceSpanPreviewPainter,
    pub navigate: SourceSpanNavigator,
}

/// A paintable replacement for a source range. The original glyphs still
/// determine wrapping and all buffer coordinates.
pub struct SourceSpan {
    pub range: Range<usize>,
    pub size: Size<Pixels>,
    pub display: bool,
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
}

struct PresentationCache {
    key: (u64, Pixels, gpui::Hsla),
    spans: Rc<[SourceSpan]>,
    minimum_row_height: Pixels,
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
                        .flat_map(|cache| cache.spans.iter())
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
        window: &Window,
    ) -> Option<(SourceSpanProvider, Rope)> {
        let presentation = self.source_presentation.as_ref()?;
        let key = self.source_span_key(window);
        presentation
            .cache
            .as_ref()
            .is_none_or(|cache| cache.key != key)
            .then(|| (presentation.provider.clone(), self.text.clone()))
    }

    fn source_span_key(&self, window: &Window) -> (u64, Pixels, gpui::Hsla) {
        let style = window.text_style();
        (
            self.document_revision,
            style.font_size.to_pixels(window.rem_size()),
            style.color,
        )
    }

    pub(super) fn cache_source_spans(&mut self, mut spans: Vec<SourceSpan>, window: &Window) {
        let key = self.source_span_key(window);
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
        let minimum_row_height = spans
            .iter()
            .map(|span| {
                let rows = self.text.offset_to_point(span.range.end).row
                    - self.text.offset_to_point(span.range.start).row
                    + 1;
                span.size.height / rows as f32
            })
            .max()
            .unwrap_or_default();
        if let Some(presentation) = &mut self.source_presentation {
            presentation.cache = Some(PresentationCache {
                key,
                spans: spans.into(),
                minimum_row_height,
            });
        }
    }

    pub(super) fn source_row_height(&self, default: Pixels) -> Pixels {
        let Some(presentation) = &self.source_presentation else {
            return default;
        };
        if self.ime_marked_range.is_some() {
            return self
                .last_layout
                .as_ref()
                .map_or(default, |layout| layout.line_height);
        }
        default.max(
            presentation
                .cache
                .as_ref()
                .map_or(Pixels::default(), |cache| cache.minimum_row_height),
        )
    }

    fn source_span_is_open(&self, presentation: &SourcePresentation, span: &SourceSpan) -> bool {
        let marked = self.ime_marked_range.map(|range| range.start..range.end);
        presentation.motion.opens(
            &span.range,
            self.selections.iter().map(|selection| selection.cursor_offset()),
            marked.as_ref(),
            presentation.motion_revision == self.document_revision
                && presentation.jump_from_open.contains(&span.range),
        )
    }

    pub(super) fn closed_source_spans(&self, focused: bool) -> Vec<&SourceSpan> {
        let Some(presentation) = &self.source_presentation else {
            return Vec::new();
        };
        let Some(cache) = &presentation.cache else {
            return Vec::new();
        };
        cache
            .spans
            .iter()
            .filter(|span| !focused || !self.source_span_is_open(presentation, span))
            .collect()
    }

    fn active_source_span(&self) -> Option<&SourceSpan> {
        let presentation = self.source_presentation.as_ref()?;
        let cache = presentation.cache.as_ref()?;
        if cache.key.0 != self.document_revision {
            return None;
        }
        let offset = self.cursor();
        cache.spans.iter()
            .filter(|span| {
                span.editor.is_some() && self.source_span_is_open(presentation, span)
            })
            .min_by_key(|span| {
                (offset.abs_diff(offset.clamp(span.range.start, span.range.end)), span.range.start != offset)
            })
    }

    /// The open span and current source selection, for an editor's preview.
    pub fn source_span_preview(&self, window: &Window) -> Option<(Size<Pixels>, SourceSpanPainter)> {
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
        Some((span.size, Rc::new(move |bounds, window, cx| {
            preview(bounds, selection.clone(), window, cx);
        })))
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
        let Some(span) = self.active_source_span() else { return false };
        let selection = self.selected_range();
        if selection.start < span.range.start || selection.end > span.range.end
            || (!selection.is_empty()
                && matches!(command, SourceSpanCommand::Left | SourceSpanCommand::Right))
        {
            return false;
        }
        let Some(target) = span.editor.as_ref()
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
