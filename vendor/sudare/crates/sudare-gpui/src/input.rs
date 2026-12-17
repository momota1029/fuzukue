use std::ops::Range;

use gpui_kit::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};

use crate::{Affinity, Selection, SourcePoint, SourceRange, SudaRe, collapsed};

pub(crate) struct Composition {
    pub source_range: SourceRange,
    pub visible_range: SourceRange,
    pub marked: SourceRange,
    pub selection: Selection,
    text: String,
}

impl Composition {
    pub fn replacement(&self) -> &str {
        self.visible_range.slice(&self.text).unwrap()
    }

    pub fn to_source(&self, point: SourcePoint) -> SourcePoint {
        let shown = self.visible_range;
        let byte = if point.byte <= shown.start {
            point.byte
        } else if point.byte >= shown.end {
            self.source_range.end + (point.byte - shown.end)
        } else {
            self.source_range.start
        };
        SourcePoint { byte, ..point }
    }
}

impl SudaRe {
    pub(crate) fn cancel_composition(&mut self, cx: &mut Context<Self>) -> bool {
        if self.composition.take().is_some() {
            self.invalidate_layout();
            self.desired_x = None;
            cx.notify();
            true
        } else {
            false
        }
    }

    pub(crate) fn input_text(&self) -> &str {
        self.composition.as_ref().map_or(self.source(), |mark| &mark.text)
    }

    pub(crate) fn input_selection(&self) -> Selection {
        self.composition.as_ref().map_or(self.selection, |mark| mark.selection)
    }

    // Keep one contiguous replacement against the committed source even when an explicit
    // IME range covers only part of the mark or includes surrounding text.
    fn composition_edit(
        &self,
        range: Option<Range<usize>>,
        replacement: &str,
    ) -> (SourceRange, SourceRange, SourceRange, String) {
        let source = self.input_text();
        let previous = self.composition.as_ref();
        let target = range.map_or_else(
            || previous.map_or(self.selection.range(), |mark| mark.marked),
            |range| from_utf16(source, range),
        );
        let (source_range, visible) = previous.map_or((target, target), |mark| {
            let old = mark.visible_range;
            let visible = SourceRange::new(old.start.min(target.start), old.end.max(target.end));
            let source_range = SourceRange::new(
                visible.start,
                mark.source_range.end + (visible.end - old.end),
            );
            (source_range, visible)
        });
        let marked = SourceRange::new(target.start, target.start + replacement.len());
        let visible = SourceRange::new(visible.start, marked.end + (visible.end - target.end));
        let mut text = source.to_owned();
        text.replace_range(target.start..target.end, replacement);
        (source_range, visible, marked, text)
    }

    fn commit_composition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(mark) = self.composition.take() {
            self.invalidate_layout();
            if self.replace_range(mark.source_range, mark.replacement().to_owned(), cx)
                .expect("composition range matches the committed source")
            {
                self.set_head(mark.selection.head, false, cx);
            }
            window.notify_text_input_changed(&self.focus);
        }
    }
}

impl EntityInputHandler for SudaRe {
    fn text_input_editable_range(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let mut visible = self.visible_range?;
        let text = self.input_text();
        visible.end = text.len() - (self.source().len() - visible.end);
        Some(to_utf16(text, visible))
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.input_text();
        let span = from_utf16(text, range);
        *adjusted = Some(to_utf16(text, span));
        span.slice(text).map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.input_selection();
        Some(UTF16Selection {
            range: to_utf16(self.input_text(), selection.range()),
            reversed: selection.head.byte < selection.anchor.byte,
        })
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.input_text().encode_utf16().count())
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.press = None;
        let text = self.input_text();
        let selection = grapheme_selection(text, from_utf16(text, range));
        if let Some(mark) = &mut self.composition {
            mark.selection = selection;
            self.desired_x = None;
            window.invalidate_character_coordinates();
            cx.notify();
        } else {
            self.set_selection(selection, cx);
        }
        window.notify_text_selection_changed(&self.focus);
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let mark = self.composition.as_ref()?;
        Some(to_utf16(&mark.text, mark.marked))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // AppKit uses unmarkText to accept the preedit. GPUI's other backends use it for reset.
        if cfg!(target_os = "macos") {
            self.commit_composition(window, cx);
        } else if self.cancel_composition(cx) {
            window.notify_text_input_changed(&self.focus);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() {
            if self.cancel_composition(cx) {
                window.notify_text_input_changed(&self.focus);
            }
            return;
        }

        let (source_range, visible_range, marked, input) = self.composition_edit(range, text);
        self.press = None;
        let visible = self.visible();
        if source_range.start < visible.start || source_range.end > visible.end {
            self.cancel_composition(cx);
            return;
        }
        let selection = if let Some(selected) = selected {
            let span = from_utf16(text, selected);
            let selection = grapheme_selection(text, span);
            let offset = |point: SourcePoint| SourcePoint { byte: marked.start + point.byte, ..point };
            Selection { anchor: offset(selection.anchor), head: offset(selection.head) }
        } else {
            collapsed(SourcePoint::new(marked.end, Affinity::Before))
        };
        self.composition = Some(Composition {
            source_range, visible_range, marked, selection, text: input,
        });
        self.invalidate_layout();
        self.desired_x = None;
        cx.notify();
        window.notify_text_input_changed(&self.focus);
        window.invalidate_character_coordinates();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Windows sends an empty, implicit replacement on cancellation. Wayland may
        // request deletion of the exact mark when the compositor clears its preedit.
        let clears_mark = text.is_empty() && self.composition.as_ref().is_some_and(|mark| {
            range.as_ref().is_some_and(|range| *range == to_utf16(&mark.text, mark.marked))
        });
        if text.is_empty() && (range.is_none() || clears_mark) {
            if self.cancel_composition(cx) {
                window.notify_text_input_changed(&self.focus);
            }
            return;
        }

        if self.composition.is_some() {
            let (source_range, visible, inserted, input) = self.composition_edit(range, text);
            if self.replace_range(source_range, visible.slice(&input).unwrap().to_owned(), cx)
                .expect("composition range matches the committed source")
            {
                self.set_head(SourcePoint::new(inserted.end, Affinity::After), false, cx);
            }
        } else {
            let source = self.source();
            let range = range.map_or(self.selection.range(), |range| from_utf16(source, range));
            self.replace_range(range, text.to_owned(), cx)
                .expect("input range matches the committed source");
        }
        window.notify_text_input_changed(&self.focus);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = from_utf16(self.input_text(), range);
        let selection = self.input_selection();
        let (at, end) = if range == selection.range()
            || self.composition.as_ref().is_some_and(|mark| range == mark.marked)
        {
            (selection.head, selection.head.byte)
        } else {
            (SourcePoint::new(range.start, Affinity::After), range.end)
        };
        let mut bounds = match self.painted_layout() {
            Some(layout) => layout.bounds(at, end),
            // Some backends query immediately after updating preedit, before the next paint.
            None => self.measure(element.size.width, window).bounds(at, end),
        };
        bounds.origin += element.origin;
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let geometry = self.geometry.as_ref()?;
        let at = self.locate(geometry, position, false, window);
        let text = self.input_text();
        let at = at.snap_grapheme(text).ok()?;
        Some(text[..at.byte].encode_utf16().count())
    }
}

fn grapheme_selection(text: &str, range: SourceRange) -> Selection {
    let snap = |byte, affinity| SourcePoint::new(byte, affinity).snap_grapheme(text).unwrap();
    let start = snap(range.start, Affinity::Before);
    if range.start == range.end {
        collapsed(SourcePoint::new(start.byte, Affinity::After))
    } else {
        let end = snap(range.end, Affinity::After);
        Selection {
            anchor: SourcePoint::new(start.byte, Affinity::After),
            head: SourcePoint::new(end.byte, Affinity::Before),
        }
    }
}

fn from_utf16(source: &str, range: Range<usize>) -> SourceRange {
    let start = utf16_byte(source, range.start, false);
    let end = if range.start >= range.end { start } else { utf16_byte(source, range.end, true) };
    SourceRange::new(start, end)
}

fn utf16_byte(source: &str, offset: usize, round_up: bool) -> usize {
    let mut count = 0;
    for (byte, character) in source.char_indices() {
        if offset == count {
            return byte;
        }
        count += character.len_utf16();
        if offset < count {
            return if round_up { byte + character.len_utf8() } else { byte };
        }
    }
    source.len()
}

fn to_utf16(source: &str, range: SourceRange) -> Range<usize> {
    source[..range.start].encode_utf16().count()..source[..range.end].encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_replacements_respect_surrogates_and_crlf() {
        let text = "日本😀\r\nx";
        assert_eq!(from_utf16(text, 3..3), SourceRange::new(6, 6));
        let range = from_utf16(text, 3..4);
        assert_eq!(range.slice(text), Some("😀"));
        assert_eq!(to_utf16(text, range), 2..4);
        assert_eq!(from_utf16(text, 4..6).slice(text), Some("\r\n"));
        assert_eq!(from_utf16(text, 100..101), SourceRange::new(text.len(), text.len()));
    }

    #[test]
    fn utf16_scalar_ranges_and_grapheme_selections_have_distinct_boundaries() {
        let source = "👩🏽‍🔬e\u{301}\r\n";
        for start in 0..source.encode_utf16().count() {
            let scalar = from_utf16(source, start..start + 1);
            let adjusted = to_utf16(source, scalar);
            assert!(adjusted.contains(&start));
            let character = scalar.slice(source).unwrap();
            assert_eq!(character.chars().count(), 1);
            assert_eq!(character.encode_utf16().count(), adjusted.len());
            let cluster = grapheme_selection(source, scalar).range();
            assert!(cluster.start <= scalar.start && scalar.end <= cluster.end);
            assert!(["👩🏽‍🔬", "e\u{301}", "\r\n"].contains(&cluster.slice(source).unwrap()));
        }
    }

    use std::{cell::RefCell, rc::Rc};

    use gpui_kit::{TestAppContext, WindowHandle, point, px, size};
    use crate::{SourceEdit, SudaReOptions, projection::{PartKind, TextStyle}};

    fn editor(cx: &mut TestAppContext, source: &str) -> WindowHandle<SudaRe> {
        cx.open_window(size(px(480.), px(280.)), |window, cx| {
            let view = SudaRe::new(source.to_owned(), SudaReOptions::default(), cx);
            window.focus(&view.focus, cx);
            view
        })
    }

    fn edits(
        cx: &mut TestAppContext,
        editor: WindowHandle<SudaRe>,
    ) -> (Rc<RefCell<Vec<SourceEdit>>>, gpui_kit::Subscription) {
        let events = Rc::new(RefCell::new(Vec::new()));
        let entity = editor.entity(cx).unwrap();
        let received = events.clone();
        let subscription = cx.update(|cx| {
            cx.subscribe(&entity, move |_, edit: &SourceEdit, _| {
                received.borrow_mut().push(edit.clone());
            })
        });
        (events, subscription)
    }

    #[gpui::test]
    fn composition_over_selection_is_one_host_edit_and_undo_step(cx: &mut TestAppContext) {
        let source = "前😀e\u{301}後";
        let editor = editor(cx, source);
        let (events, _subscription) = edits(cx, editor);

        editor.update(cx, |view, window, cx| {
            view.set_selected_text_range(2..4, window, cx);
            assert_eq!(view.selected_text_range(false, window, cx).unwrap().range, 1..5);
            view.replace_and_mark_text_in_range(None, "かな😀", Some(3..4), window, cx);
            assert_eq!(view.source(), source);
            assert_eq!(view.marked_text_range(window, cx), Some(1..5));
            assert_eq!(view.selected_text_range(false, window, cx).unwrap().range, 3..5);
            assert_eq!(view.text_length_utf16(window, cx), Some(6));
            let mut adjusted = None;
            assert_eq!(view.text_for_range(4..5, &mut adjusted, window, cx).as_deref(), Some("😀"));
            assert_eq!(adjusted, Some(3..5));

            // The IME replaces part of the old mark, and the previous prefix remains provisional.
            view.replace_and_mark_text_in_range(Some(3..5), "字", None, window, cx);
            assert_eq!(view.marked_text_range(window, cx), Some(3..4));
            assert_eq!(view.selected_text_range(false, window, cx).unwrap().range, 4..4);
            assert_eq!(view.source(), source);
            assert_eq!(view.input_text(), "前かな字後");
        }).unwrap();
        assert!(events.borrow().is_empty());

        editor.update(cx, |view, window, cx| {
            // The commit extends from the mark into the committed suffix.
            view.replace_text_in_range(Some(3..5), "漢字", window, cx);
            assert_eq!(view.marked_text_range(window, cx), None);
            assert_eq!(view.source(), "前かな漢字");
        }).unwrap();
        assert_eq!(*events.borrow(), [SourceEdit {
            range: SourceRange::new(3, source.len()),
            replacement: "かな漢字".into(),
        }]);
        editor.update(cx, |view, _, cx| {
            view.history(false, cx);
            assert_eq!(view.source(), source);
            view.history(true, cx);
            assert_eq!(view.source(), "前かな漢字");
        }).unwrap();
        let mut mirror = source.to_owned();
        for event in events.borrow().iter() {
            event.apply_to(&mut mirror).unwrap();
        }
        assert_eq!(mirror, "前かな漢字");
        assert_eq!(events.borrow().len(), 3);
    }

    #[gpui::test]
    fn cancellation_restores_direction_and_preserves_history(cx: &mut TestAppContext) {
        let source = "a\r\nb";
        let editor = editor(cx, source);
        let (events, _subscription) = edits(cx, editor);
        editor.update(cx, |view, window, cx| {
            view.selection = Selection {
                anchor: SourcePoint::new(3, Affinity::Before),
                head: SourcePoint::new(1, Affinity::After),
            };
            let original = view.selection();
            for cancel in ["windows", "wayland", "empty update", "undo"] {
                view.replace_and_mark_text_in_range(None, "仮", None, window, cx);
                match cancel {
                    "windows" => view.replace_text_in_range(None, "", window, cx),
                    "wayland" => view.replace_text_in_range(Some(1..2), "", window, cx),
                    "empty update" => view.replace_and_mark_text_in_range(None, "", None, window, cx),
                    _ => view.history(false, cx),
                }
                assert_eq!(view.marked_text_range(window, cx), None);
                assert_eq!(view.selection(), original);
                assert_eq!(view.source(), source);
            }
            view.replace_text_in_range(None, "", window, cx);
            view.history(false, cx);
            assert_eq!(view.source(), source);
            assert_eq!(view.selection(), original);
            view.replace_and_mark_text_in_range(None, "仮", None, window, cx);
            view.unmark_text(window, cx);
            assert_eq!(view.marked_text_range(window, cx), None);
            if cfg!(target_os = "macos") {
                assert_eq!(view.source(), "a仮b");
                view.history(false, cx);
            } else {
                assert_eq!(view.selection(), original);
                assert_eq!(view.source(), source);
            }
        }).unwrap();
        assert_eq!(events.borrow().len(), if cfg!(target_os = "macos") { 2 } else { 0 });
    }

    #[gpui::test]
    fn composition_stays_in_open_heading_and_formula_source(cx: &mut TestAppContext) {
        let source = r"\section{見出し} $x+1$ $y$";
        let editor = editor(cx, source);
        editor.update(cx, |view, window, cx| {
            let formula = source.find("x+1").unwrap();
            for (at, expected) in [
                (source.find("見").unwrap(), r"\section{仮見出し}"),
                (formula, "$仮x+1$"),
            ] {
                let at = source[..at].encode_utf16().count();
                view.set_selected_text_range(at..at, window, cx);
                view.replace_and_mark_text_in_range(None, "仮", Some(0..0), window, cx);
                let parts = view.display_parts();
                assert!(parts.iter().any(|part| {
                    matches!(part.kind, PartKind::Text(TextStyle::Source))
                        && part.text.contains(expected)
                }));
                assert!(parts.iter().any(|part| {
                    matches!(part.kind, PartKind::Math { .. })
                        && part.text == "$y$"
                        && part.span.slice(view.input_text()) == Some("$y$")
                }));
                let element = Bounds::new(point(px(40.), px(30.)), size(px(480.), px(280.)));
                let start = view.bounds_for_range(at..at + 1, element, window, cx).unwrap();
                view.replace_and_mark_text_in_range(None, "asdf", None, window, cx);
                let end = view.bounds_for_range(at..at + 4, element, window, cx).unwrap();
                assert_eq!(start.top(), end.top());
                assert_eq!(end.size.width, px(1.));
                assert!(end.left() > start.left());
                assert!(start.top() >= element.top());
                view.replace_text_in_range(None, "", window, cx);
            }
        }).unwrap();
    }

    #[gpui::test]
    fn explicit_ime_delete_preserves_the_base_character(cx: &mut TestAppContext) {
        let source = "e\u{301}!";
        let editor = editor(cx, source);
        let (events, _subscription) = edits(cx, editor);
        editor.update(cx, |view, window, cx| {
            view.replace_text_in_range(Some(1..2), "", window, cx);
            assert_eq!(view.source(), "e!");
            view.history(false, cx);
            assert_eq!(view.source(), source);
        }).unwrap();
        let events = events.borrow();
        assert_eq!(events[0], SourceEdit {
            range: SourceRange::new(1, 3),
            replacement: String::new(),
        });
        let mut mirror = source.to_owned();
        for edit in events.iter() {
            edit.apply_to(&mut mirror).unwrap();
        }
        assert_eq!(mirror, source);
        assert_eq!(events.len(), 2);
    }

    #[gpui::test]
    fn explicit_preedit_subrange_preserves_surrounding_text(cx: &mut TestAppContext) {
        let source = "e!";
        let editor = editor(cx, source);
        let (events, _subscription) = edits(cx, editor);
        for commit in [false, true] {
            editor.update(cx, |view, window, cx| {
                view.set_selected_text_range(1..1, window, cx);
                view.replace_and_mark_text_in_range(None, "\u{301}仮", None, window, cx);
                assert_eq!(view.marked_text_range(window, cx), Some(1..3));
                view.replace_and_mark_text_in_range(
                    Some(1..2), "\u{308}", Some(0..1), window, cx,
                );
                assert_eq!(view.input_text(), "e\u{308}仮!");
                assert_eq!(view.marked_text_range(window, cx), Some(1..2));
                let selected = view.selected_text_range(false, window, cx).unwrap();
                assert_eq!(selected.range, 1..2);
                assert!(!selected.reversed);
                let mut adjusted = None;
                let text = view.text_for_range(1..2, &mut adjusted, window, cx).unwrap();
                assert_eq!((text.as_str(), adjusted), ("\u{308}", Some(1..2)));
                assert_eq!(view.source(), source);
            }).unwrap();
            assert!(events.borrow().is_empty());

            editor.update(cx, |view, window, cx| {
                view.replace_text_in_range(None, if commit { "\u{303}" } else { "" }, window, cx);
                assert_eq!(view.marked_text_range(window, cx), None);
                assert_eq!(view.source(), if commit { "e\u{303}仮!" } else { source });
                assert_eq!(view.input_text(), view.source());
            }).unwrap();
        }
        assert_eq!(*events.borrow(), [SourceEdit {
            range: SourceRange::new(1, 1),
            replacement: "\u{303}仮".into(),
        }]);
        editor.update(cx, |view, _, cx| {
            view.history(false, cx);
            assert_eq!(view.source(), source);
        }).unwrap();
        assert_eq!(events.borrow().len(), 2);
    }

    #[gpui::test]
    fn committing_unchanged_source_adds_no_edit_or_undo_entry(cx: &mut TestAppContext) {
        let source = "e\u{301}!";
        let editor = editor(cx, source);
        let (events, _subscription) = edits(cx, editor);
        editor.update(cx, |view, window, cx| {
            view.set_selected_text_range(0..2, window, cx);
            view.replace_and_mark_text_in_range(None, "仮", None, window, cx);
            assert_eq!(view.input_text(), "仮!");
            view.replace_text_in_range(None, "e\u{301}", window, cx);
            assert_eq!(view.marked_text_range(window, cx), None);
            assert_eq!(view.input_text(), source);
            view.history(false, cx);
            assert_eq!(view.source(), source);
        }).unwrap();
        assert!(events.borrow().is_empty());
    }

    #[gpui::test]
    fn caret_changes_use_the_open_source_layout_before_repaint(cx: &mut TestAppContext) {
        for (source, at) in [("$x$ tail", 1), ("\\section{Title}\r\nNext", 1)] {
            let editor = editor(cx, source);
            editor.update(cx, |view, window, cx| {
                let element = Bounds::new(point(px(40.), px(30.)), size(px(480.), px(280.)));
                view.geometry = Some(crate::layout::Geometry {
                    bounds: element,
                    layout: Some(Rc::new(view.measure(element.size.width, window))),
                });
                view.move_horizontally(true, false, window, cx);
                assert_eq!(view.selection().head.byte, at);
                let actual = view.bounds_for_range(at..at, element, window, cx).unwrap();
                let mut expected = view.measure(element.size.width, window)
                    .bounds(view.selection().head, at);
                expected.origin += element.origin;
                assert_eq!(actual, expected, "{source:?}");
            }).unwrap();
        }
    }

    #[gpui::test]
    fn successive_arrows_preserve_formula_navigation_before_repaint(cx: &mut TestAppContext) {
        let source = r"\(x\)\(y\)";
        let editor = editor(cx, source);
        editor.update(cx, |view, window, cx| {
            let element = Bounds::new(point(px(0.), px(0.)), size(px(480.), px(280.)));
            view.geometry = Some(crate::layout::Geometry {
                bounds: element,
                layout: Some(Rc::new(view.measure(element.size.width, window))),
            });
            for at in [2, 3, 4, 5, 7] {
                view.move_horizontally(true, false, window, cx);
                assert_eq!(view.selection().head.byte, at);
            }
            view.set_head(SourcePoint::new(source.len(), Affinity::After), false, cx);
            view.move_horizontally(false, true, window, cx);
            let selection = view.selection();
            assert!(selection.anchor.byte > selection.head.byte);
            assert_eq!(selection.range().slice(source), Some(r"\(y\)"));
        }).unwrap();
    }

    #[gpui::test]
    fn formula_preview_tracks_preedit_and_implicit_commit(cx: &mut TestAppContext) {
        use crate::projection::open_formula_body;

        let source = r"See $\frac{1}{2}$.";
        let editor = editor(cx, source);
        let (events, _subscription) = edits(cx, editor);
        let at = source.find('1').unwrap();
        editor.update(cx, |view, window, cx| {
            view.set_selected_text_range(at..at + 1, window, cx);
            let body = |view: &SudaRe| {
                open_formula_body(
                    view.buffer.snapshot(),
                    view.selection,
                    view.composition.as_ref().map(|mark| (mark, view.input_text())),
                )
            };
            assert_eq!(body(view).as_deref(), Some(r"\frac{1}{2}"));
            view.replace_and_mark_text_in_range(None, "3", None, window, cx);
            assert_eq!(body(view).as_deref(), Some(r"\frac{3}{2}"));
            assert_eq!(view.source(), source);
            view.replace_and_mark_text_in_range(None, r"\unknown", None, window, cx);
            assert_eq!(body(view), None);
            view.replace_text_in_range(None, "4", window, cx);
            assert_eq!(body(view).as_deref(), Some(r"\frac{4}{2}"));
        }).unwrap();
        assert_eq!(*events.borrow(), [SourceEdit {
            range: SourceRange::new(at, at + 1),
            replacement: "4".into(),
        }]);
    }

}

#[cfg(test)]
mod manuscript_tests {
    use super::*;
    use crate::{SudaReOptions, layout::Geometry, projection::PartKind};
    use gpui_kit::{
        LongPressEvent, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, TestAppContext,
        TouchPhase, WindowHandle, point, px, size,
    };
    use std::rc::Rc;

    const SOURCE: &str = "hidden A $x+1$ B $y$";
    const MATH: SourceRange = SourceRange::new(9, 14);

    fn manuscript(cx: &mut TestAppContext) -> WindowHandle<SudaRe> {
        cx.open_window(size(px(480.), px(280.)), |window, cx| {
            let view = SudaRe::manuscript(
                SOURCE.into(),
                SourceRange::new(7, SOURCE.len()),
                SudaReOptions::default(),
                |_, edit, _, _| edit.range.end <= MATH.end + 1,
                cx,
            );
            window.focus(&view.focus, cx);
            view
        })
    }

    fn measure(view: &mut SudaRe, window: &Window) -> (Point<Pixels>, Point<Pixels>) {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(480.), px(280.)));
        view.geometry =
            Some(Geometry { bounds, layout: Some(Rc::new(view.measure(bounds.size.width, window))) });
        let math = view.source_bounds(MATH).unwrap();
        let quarter = math.size.width / 4.;
        (point(math.left() + quarter, math.center().y), point(math.right() - quarter, math.center().y))
    }

    fn closed(view: &SudaRe) {
        assert_eq!(view.active_formula(), None);
        assert_eq!(
            view.display_parts().iter().filter(|p| matches!(p.kind, PartKind::Math { .. })).count(),
            2
        );
    }

    #[gpui::test]
    fn drag_crossing_math_and_returning_to_origin_never_activates(cx: &mut TestAppContext) {
        manuscript(cx)
            .update(cx, |view, window, cx| {
                let (left, right) = measure(view, window);
                let prose = point(px(1.), left.y);
                for (start, end) in [(left, right), (right, left), (prose, right), (right, prose)] {
                    view.mouse_down(
                        &MouseDownEvent { position: start, click_count: 1, ..Default::default() },
                        window,
                        cx,
                    );
                    closed(view);
                    let drag = |position| MouseMoveEvent {
                        position,
                        pressed_button: Some(MouseButton::Left),
                        ..Default::default()
                    };
                    view.mouse_move(&drag(end), window, cx);
                    closed(view);
                    assert!(view.selection.range().slice(SOURCE).unwrap().contains("$x+1$"));
                    view.mouse_move(&drag(start), window, cx);
                    view.mouse_up(
                        &MouseUpEvent { position: start, click_count: 1, ..Default::default() },
                        window,
                        cx,
                    );
                    closed(view);
                }
            })
            .unwrap();
    }

    #[gpui::test]
    fn shift_keyboard_platform_and_long_press_selection_stay_typeset(cx: &mut TestAppContext) {
        manuscript(cx)
            .update(cx, |view, window, cx| {
                let (left, right) = measure(view, window);
                view.set_selected_text_range(9..9, window, cx);
                let shift = Modifiers { shift: true, ..Default::default() };
                view.mouse_down(
                    &MouseDownEvent {
                        position: right,
                        modifiers: shift,
                        click_count: 1,
                        ..Default::default()
                    },
                    window,
                    cx,
                );
                closed(view);
                view.mouse_up(
                    &MouseUpEvent { position: right, click_count: 1, ..Default::default() },
                    window,
                    cx,
                );
                assert_eq!(view.selection.range(), MATH);
                closed(view);
                view.move_horizontally(false, false, window, cx);
                view.move_horizontally(true, true, window, cx);
                assert_eq!(view.selection.range(), MATH);
                closed(view);
                view.set_selected_text_range(10..12, window, cx);
                closed(view);
                for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended] {
                    view.long_press(
                        &LongPressEvent { phase, start_position: left, position: right },
                        window,
                        cx,
                    );
                    assert_eq!(view.selection.range(), MATH);
                    closed(view);
                }
            })
            .unwrap();
    }

    #[gpui::test]
    fn closed_manuscript_math_uses_the_renderer_and_reveals_only_the_clicked_source(
        cx: &mut TestAppContext,
    ) {
        let source = r"\newcommand{\distx}{d_{\mathrm{x}}}
\newcommand{\powerof}[1]{\mathsf T^{\otimes #1}}
\DeclareMathOperator{\spread}{spread}
\DeclareMathOperator{\broken}{\notARealCommand}
\section*{First\\
Second $\mathrm{R}$}
Here $\mathcal A_j$, $\spread(\powerof{n+1})$, $\broken$ and $\notARealCommand{q}$.
\[
 x\longmapsto\sqrt n,\quad
 \mathcal B_k\preceq\operatorname{rank}(T)
\]
\begin{proof}$\Box,\distx$\end{proof}
\begin{align}\distx&=a\\b&=\mathbb R\end{align}";
        let span = |s: &str| {
            let start = source.find(s).unwrap();
            SourceRange::new(start, start + s.len())
        };
        let visible = SourceRange::new(span(r"\section").start, source.len());
        let inline = span(r"$\spread(\powerof{n+1})$");
        let display = SourceRange::new(span(r"\[").start, span(r"\]").end);
        cx.open_window(size(px(640.), px(480.)), |_, cx| {
            SudaRe::manuscript(
                source.into(),
                visible,
                SudaReOptions::default(),
                |_, _, _, _| true,
                cx,
            )
        })
        .update(cx, |view, window, cx| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(640.), px(480.)));
            let layout = Rc::new(view.measure(bounds.size.width, window));
            view.geometry = Some(Geometry {
                bounds,
                layout: Some(layout.clone()),
            });
            assert!(view.active_formula().is_none());
            for formula in [
                span(r"$\mathrm{R}$"),
                span(r"$\mathcal A_j$"),
                inline,
                display,
                span(r"$\Box,\distx$"),
                span(r"\begin{align}\distx&=a\\"),
                span(r"b&=\mathbb R\end{align}"),
            ] {
                assert!(layout.has_formula(formula), "{:?}", formula.slice(source));
                let center = view.source_bounds(formula).unwrap().center();
                assert_eq!(view.source_at(center).unwrap().1, formula);
            }
            let broken = span(r"$\broken$");
            assert!(!layout.has_formula(broken));
            assert!(view.atomic_span(broken.start).is_none());
            let unknown = span(r"$\notARealCommand{q}$");
            assert!(!layout.has_formula(unknown));
            assert!(view.atomic_span(unknown.start).is_none());
            let first = view.source_bounds(span("First")).unwrap();
            let second = view.source_bounds(span("Second")).unwrap();
            assert_eq!(first.bottom(), second.top());
            assert_eq!(view.atomic_span(span(r"\\").start), Some(span(r"\\")));

            let position = view.source_bounds(inline).unwrap().center();
            view.mouse_down(
                &MouseDownEvent {
                    position,
                    click_count: 1,
                    ..Default::default()
                },
                window,
                cx,
            );
            assert!(view.active_formula().is_none());
            view.mouse_up(
                &MouseUpEvent {
                    position,
                    click_count: 1,
                    ..Default::default()
                },
                window,
                cx,
            );
            assert_eq!(view.active_formula(), Some(inline));
            let opened = view.measure(bounds.size.width, window);
            assert!(!opened.has_formula(inline));
            assert!(opened.has_formula(display));
            view.replace_range(span("n+1"), "m".into(), cx).unwrap();
            assert_eq!(view.source(), source.replace("n+1", "m"));
            view.history(false, cx);
            view.set_head(
                SourcePoint::new(span("Here").start, Affinity::After),
                false,
                cx,
            );
            assert_eq!(view.source(), source);
            assert!(view.measure(bounds.size.width, window).has_formula(inline));
            let arg = span("{q}").start + 1;
            view.replace_range(SourceRange::new(arg, arg + 1), "ab".into(), cx)
                .unwrap();
            assert_eq!(view.selection().head.byte, arg + 2);
            assert!(view.active_formula().is_none());
        })
        .unwrap();
    }

    #[gpui::test]
    fn nested_inline_hits_select_only_printed_math_in_source_order(cx: &mut TestAppContext) {
        let source = r"\section{節 \texorpdfstring{$h$}{bookmark $h$}}
\emph{one $e$} \cite[p.~$p$]{a,b}参照．値， \emph{$\notARealCommand{q}$}
\begin{figure}\begin{tikzpicture}
\draw (0,0) node[left] {$a$} -- (1,0) node[right] {$a$};
\end{tikzpicture}\end{figure}
\begin{thebibliography}{9}\bibitem{a} Text $b$.\end{thebibliography}";
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(340.), px(800.)));
        cx.open_window(bounds.size, |_, cx| {
            SudaRe::manuscript(
                source.into(),
                SourceRange::new(0, source.len()),
                SudaReOptions::default(),
                |_, _, _, _| true,
                cx,
            )
        })
        .update(cx, |view, window, cx| {
            let layout = Rc::new(view.measure(bounds.size.width, window));
            view.geometry = Some(Geometry { bounds, layout: Some(layout.clone()) });
            for literal in ["$h$", "$e$", "$p$", "$a$", "$b$"] {
                for (at, _) in source.match_indices(literal) {
                    let span = SourceRange::new(at, at + literal.len());
                    if source[..at].ends_with("bookmark ") {
                        assert!(!layout.has_formula(span));
                        continue;
                    }
                    assert!(layout.has_formula(span));
                    let center = view.source_bounds(span).unwrap().center();
                    assert_eq!(view.source_at(center).unwrap().1, span);
                    view.set_head(SourcePoint::new(at, Affinity::After), false, cx);
                    view.move_horizontally(true, true, window, cx);
                    assert_eq!(view.selection().range(), span);
                    assert_eq!(view.active_formula(), None);
                }
            }
            let bad = r"$\notARealCommand{q}$";
            let start = source.find(bad).unwrap();
            assert!(!layout.has_formula(SourceRange::new(start, start + bad.len())));
            assert!(view.atomic_span(start).is_none());
            // Reflow around a shortened citation note must not strand the
            // full-width sentence punctuation on a line by itself.
            for pair in ["照．", "値，"] {
                let at = source.find(pair).unwrap();
                let span = SourceRange::new(at, at + pair.len());
                let center = view.source_bounds(span).unwrap().center();
                assert_eq!(view.source_at(center).unwrap().1, span);
            }
        })
        .unwrap();
    }

    #[gpui::test]
    fn wrapped_cells_and_nested_items_keep_their_hits_and_edit_history(cx: &mut TestAppContext) {
        let source = r"Intro
\begin{enumerate}
\item $u$ followed by a sentence that wraps in a narrow window.
  \begin{itemize}\item $v$\end{itemize}
\item $w$
\end{enumerate}
\begin{tabular}{p{.4\linewidth}cr}
One long label that wraps $a$ & $x$ & $b^2$ \\
Two & $x+1$ & $c$
\end{tabular}
End";
        let span = |s: &str| {
            let at = source.find(s).unwrap();
            SourceRange::new(at, at + s.len())
        };
        cx.open_window(size(px(360.), px(800.)), |_, cx| {
            SudaRe::manuscript(
                source.into(),
                SourceRange::new(0, source.len()),
                SudaReOptions::default(),
                |_, _, _, _| true,
                cx,
            )
        })
        .update(cx, |view, window, cx| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(360.), px(800.)));
            let layout = Rc::new(view.measure(bounds.size.width, window));
            view.geometry = Some(Geometry {
                bounds,
                layout: Some(layout.clone()),
            });
            let rect = |s| view.source_bounds(span(s)).unwrap();
            assert_eq!(rect("$u$").left(), rect("$w$").left());
            assert!(rect("$v$").left() > rect("$u$").left());
            assert_eq!(rect("End").left(), rect("Intro").left());
            assert!(rect("$a$").top() > rect("$x$").top());
            assert!(rect("$a$").bottom() <= rect("$x+1$").top());
            assert_eq!(rect("$x$").center().x, rect("$x+1$").center().x);
            assert_eq!(rect("$b^2$").right(), rect("$c$").right());
            for literal in ["$u$", "$v$", "$w$", "$a$", "$x$", "$b^2$", "$x+1$", "$c$"] {
                assert!(layout.has_formula(span(literal)));
                assert_eq!(view.source_at(rect(literal).center()).unwrap().1, span(literal));
            }
            let cell = span("$b^2$");
            let position = rect("$b^2$").center();
            view.set_head(SourcePoint::new(cell.start, Affinity::After), false, cx);
            view.move_horizontally(true, true, window, cx);
            assert_eq!(view.selection().range(), cell);
            assert_eq!(view.active_formula(), None);
            view.mouse_down(
                &MouseDownEvent {
                    position,
                    click_count: 1,
                    ..Default::default()
                },
                window,
                cx,
            );
            assert_eq!(view.active_formula(), None);
            view.mouse_up(
                &MouseUpEvent {
                    position,
                    click_count: 1,
                    ..Default::default()
                },
                window,
                cx,
            );
            assert_eq!(view.active_formula(), Some(cell));
            let opened = view.measure(bounds.size.width, window);
            assert!(!opened.has_formula(cell));
            assert!(opened.has_formula(span("$x$")));
            view.replace_range(span("b^2"), "b^{12}".into(), cx).unwrap();
            assert_eq!(view.source(), source.replace("b^2", "b^{12}"));
            assert_eq!(
                view.active_formula().unwrap().slice(view.source()),
                Some("$b^{12}$")
            );
            view.history(false, cx);
            view.set_head(SourcePoint::new(0, Affinity::After), false, cx);
            assert_eq!(view.source(), source);
            assert!(view.measure(bounds.size.width, window).has_formula(cell));
        })
        .unwrap();
    }

    #[gpui::test]
    fn projected_references_and_align_rows_retain_their_source(cx: &mut TestAppContext) {
        let source = concat!(
            "\\section{節}\nSee \\eqref{long:名前}.\n",
            "\\begin{align}a&=b\\\\c&=d\\label{long:名前}\\end{align}"
        );
        let reference = r"\eqref{long:名前}";
        let row = r"c&=d\label{long:名前}\end{align}";
        let span_of = |needle: &str| {
            let at = source.find(needle).unwrap();
            SourceRange::new(at, at + needle.len())
        };
        cx.open_window(size(px(480.), px(280.)), |window, cx| {
            let view = SudaRe::manuscript(
                source.into(),
                SourceRange::new(0, source.len()),
                SudaReOptions::default(),
                |_, _, _, _| true,
                cx,
            );
            window.focus(&view.focus, cx);
            view
        }).update(cx, |view, window, cx| {
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(480.), px(280.)));
            view.geometry = Some(Geometry {
                bounds, layout: Some(Rc::new(view.measure(bounds.size.width, window))),
            });
            for span in [span_of(reference), span_of(row), span_of("節")] {
                let center = view.source_bounds(span).unwrap().center();
                assert_eq!(view.source_at(center).unwrap().1, span);
            }
            let first = view.display_parts();
            assert_eq!(first[0].text.trim(), "1");
            assert!(first.iter().any(|p| p.text == "(2)" && p.span == span_of(reference)));
            let start = span_of(reference).start;
            view.set_head(SourcePoint::new(start, Affinity::After), false, cx);
            view.move_horizontally(true, true, window, cx);
            assert_eq!(view.selection.range().slice(view.source()), Some(reference));
            let rect = view.source_bounds(span_of(row)).unwrap();
            let position = point(rect.left() + rect.size.width / 4., rect.center().y);
            view.mouse_down(&MouseDownEvent { position, click_count: 1, ..Default::default() }, window, cx);
            view.mouse_up(&MouseUpEvent { position, click_count: 1, ..Default::default() }, window, cx);
            assert_eq!(view.active_formula(), Some(span_of(row)));
            let edit = SourceRange::new(span_of(row).start + 1, span_of(row).start + 1);
            view.replace_range(edit, "^2".into(), cx).unwrap();
            assert_eq!(view.active_formula().unwrap().slice(view.source()), Some(r"c^2&=d\label{long:名前}\end{align}"));
            view.history(false, cx);
            assert_eq!(view.source(), source);
            view.close_formula(cx);
            let before = span_of(r"\\").start;
            view.replace_range(SourceRange::new(before, before), r"\notag".into(), cx).unwrap();
            assert!(view.display_parts().iter().any(|p| p.text == "(1)" && p.span == span_of(reference)));
            view.history(false, cx);
            assert!(view.display_parts().iter().any(|p| p.text == "(2)" && p.span == span_of(reference)));
        }).unwrap();
    }

    #[gpui::test]
    fn confirmed_click_keeps_tex_editable_through_ime_selection_and_history(cx: &mut TestAppContext) {
        manuscript(cx)
            .update(cx, |view, window, cx| {
                let (left, _) = measure(view, window);
                view.mouse_down(
                    &MouseDownEvent { position: left, click_count: 1, ..Default::default() },
                    window,
                    cx,
                );
                closed(view);
                view.mouse_up(
                    &MouseUpEvent { position: left, click_count: 1, ..Default::default() },
                    window,
                    cx,
                );
                assert_eq!(view.active_formula(), Some(MATH));
                view.set_selected_text_range(10..11, window, cx);
                assert_eq!(view.active_formula(), Some(MATH));
                view.replace_and_mark_text_in_range(None, "かな", None, window, cx);
                assert_eq!(view.source(), SOURCE);
                view.replace_text_in_range(None, "ab", window, cx);
                assert_eq!(view.source(), "hidden A $ab+1$ B $y$");
                assert_eq!(view.active_formula(), Some(SourceRange::new(9, 15)));
                view.history(false, cx);
                assert_eq!(view.source(), SOURCE);
                view.history(true, cx);
                assert_eq!(view.source(), "hidden A $ab+1$ B $y$");
                view.set_selected_text_range(7..7, window, cx);
                closed(view);
                view.set_selected_text_range(0..SOURCE.len() + 1, window, cx);
                assert_eq!(view.selection.range().start, 7);
                view.replace_text_in_range(None, "rejected", window, cx);
                assert_eq!(view.source(), "hidden A $ab+1$ B $y$");
                view.history(false, cx);
                assert_eq!(view.source(), SOURCE);
                closed(view);
            })
            .unwrap();
    }
}
