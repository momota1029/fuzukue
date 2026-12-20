//! Desk drafts and queued follow-ups share the same raw Markdown input.
use std::{ops::Range, rc::Rc};

use gpui_kit::{
    base::text::InlineSpacingEdge::{self, Custom, Text},
    component::{input::TextareaState, ActiveTheme as _},
    font, Context, Window,
};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::{
    markdown_editor::{markdown_projection, Inline, Markdown, Style},
    math_render::{inline_spacing, INLINE_MATH},
};

// Keep both source edges. They can be separated by Markdown delimiters,
// in which case the gap only applies while all those bytes are concealed.
fn inline_gaps<'a>(source: &'a str, inlines: &[Inline]) -> Vec<(Range<usize>, f32)> {
    let mut gaps = Vec::new();
    let mut previous = None;
    let mut push = |range: Range<usize>, edge: InlineSpacingEdge<'a>| {
        if let Some((end, left)) = previous {
            let em = inline_spacing(left, edge);
            if em > 0. {
                gaps.push((end..range.start, em));
            }
        }
        previous = Some((range.end, edge));
    };
    for inline in inlines {
        match inline {
            Inline::Text(range) => {
                for (offset, grapheme) in source[range.clone()].grapheme_indices(true) {
                    let start = range.start + offset;
                    push(start..start + grapheme.len(), Text(grapheme));
                }
            }
            Inline::Math(range) => push(range.clone(), Custom(INLINE_MATH)),
        }
    }
    gaps
}

pub(super) fn new(
    rows: usize,
    window: &mut Window,
    cx: &mut Context<TextareaState>,
) -> TextareaState {
    let mut input = TextareaState::new(window, cx).auto_grow(1, rows);
    input.set_source_span_provider(
        Rc::new(|text, _, window, cx| {
            // The input caches the projection by document revision. Caret
            // changes only update which markers participate in layout.
            let source = text.to_string();
            let mut markdown = Markdown::parse(&source);
            let gaps = inline_gaps(&source, &markdown.inlines);
            // Only the chat composer opts into TextView's inline boxes. Keep
            // block code and the ordinary source projection on their own scale.
            let inline_code = markdown
                .styles
                .extract_if(.., |(_, style)| *style == Style::InlineCode)
                .map(|(range, _)| range)
                .collect();
            let mut projection = markdown_projection(
                markdown,
                font(cx.theme().mono_font_family.clone()),
                window,
                cx,
            );
            projection.inline_gaps = gaps;
            projection.inline_code = inline_code;
            projection
        }),
        cx,
    );
    input
}

#[cfg(test)]
#[cfg(target_os = "linux")]
mod tests {
    use super::*;
    use gpui_kit::{
        point, prelude::*, px, App, Entity, EntityInputHandler as _, Focusable as _, Keystroke,
        MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, WindowOptions,
    };

    fn gaps(source: &str) -> Vec<(Range<usize>, f32)> {
        inline_gaps(source, &Markdown::parse(source).inlines)
    }

    #[test]
    fn spacing_uses_graphemes_and_the_same_math_edges_as_replies() {
        let source = "か\u{3099}e\u{301}第2版$x^2$と";
        let expected = [
            ("e", 0.25),
            ("第", 0.25),
            ("2", 0.25),
            ("版", 0.25),
            ("$x", 0.2),
            ("と", 0.2),
        ];
        assert_eq!(
            gaps(source),
            expected.map(|(right, em)| {
                let at = source.find(right).unwrap();
                (at..at, em)
            })
        );
        for raw in [
            "日本語 ABC　版\t1、2。A・B：C（3）",
            "日Ａ１α本",
            "日\nA",
            "（$x$）、$y$。",
            "$値A1件$",
            "文`値A1件`末",
            "```txt\n値A1件\n```",
            "$$\n値A1件\n$$",
        ] {
            assert!(gaps(raw).is_empty(), "{raw}");
        }
    }

    struct Draft(Entity<TextareaState>);

    impl Render for Draft {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::sizes::touch_textarea(&self.0, "Draft")
        }
    }

    fn with_draft(
        raw: &'static str,
        test: impl FnOnce(Entity<TextareaState>, &mut Window, &mut App) + 'static,
    ) {
        crate::test_app::headless()
            .with_assets(gpui_kit::assets::Assets)
            .run(move |cx| {
                gpui_kit::init(cx);
                let (window, view) =
                    gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                        let input = cx.new(|cx| new(7, window, cx));
                        cx.new(|_| Draft(input))
                    })
                    .unwrap();
                window
                    .update(cx, |_, window, cx| {
                        let input = view.read(cx).0.clone();
                        input.read(cx).focus_handle(cx).focus(window, cx);
                        input.update(cx, |state, cx| state.set_value(raw, window, cx));
                        window.draw(cx).clear(cx);
                        test(input, window, cx);
                    })
                    .unwrap();
                cx.spawn(async move |cx| {
                    let _ = cx.update(|cx| cx.quit());
                })
                .detach();
            });
    }

    #[test]
    fn gaps_share_the_source_boundary_for_hits_caret_and_selection() {
        const RAW: &str = "日A2本\n日\nA2";
        with_draft(RAW, |input, window, cx| {
            window.draw(cx).clear(cx);
            let state = input.read(cx);
            let bounds = |range| state.range_to_bounds(&range).unwrap();
            let ja = "日".len();
            let west = "日A2".len();
            let next = "日A2本\n".len();
            let last = "日A2本\n日\n".len();
            let gap = window.rem_size() * 0.25;
            assert_eq!(
                bounds(0..ja).size.width,
                bounds(next..next + ja).size.width + gap
            );
            assert_eq!(
                bounds(ja..west).size.width,
                bounds(last..RAW.len()).size.width + gap
            );
            let position = bounds(ja..ja).center() - point(gap / 2., px(0.));
            let inside_first = bounds(0..0).center() + point(px(1.), px(0.));
            input.update(cx, |state, cx| {
                assert_eq!(
                    state.character_index_for_point(inside_first, window, cx),
                    Some(0)
                );
            });
            for event in [
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    click_count: 1,
                    ..Default::default()
                }),
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    click_count: 1,
                    ..Default::default()
                }),
            ] {
                window.dispatch_event(event, cx);
                window.draw(cx).clear(cx);
            }
            assert_eq!(input.read(cx).cursor(), ja);
            for (key, selection) in [
                ("left", 0..0),
                ("right", ja..ja),
                ("shift-right", ja..ja + 1),
                ("shift-right", ja..west),
                ("shift-right", ja..west + ja),
            ] {
                window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                assert_eq!(input.read(cx).selected_range(), selection, "{key}");
                assert_eq!(input.read(cx).value().as_ref(), RAW);
            }
        });
    }

    fn width(state: &TextareaState, range: Range<usize>) -> Pixels {
        state.range_to_bounds(&range).unwrap().size.width
    }

    #[test]
    fn typing_a_space_replaces_the_gap_and_preserves_tab_stops() {
        const RAW: &str = "日A\t1\n日 A\t1\n\t1";
        const EDITED: &str = "日 A\t1\n日 A\t1\n\t1";
        with_draft(RAW, |input, window, cx| {
            let at = "日".len();
            let check = |state: &TextareaState, expected: &str, gap: Pixels| {
                assert_eq!(state.value().as_ref(), expected);
                let second = expected.find('\n').unwrap() + 1;
                let plain = width(state, second..second + at);
                assert_eq!(width(state, 0..at), plain + gap);

                // Compare with an isolated tab, even if the advance changes stops.
                let tab = expected.find('\t').unwrap();
                let stop = width(state, expected.rfind('\t').unwrap()..expected.len() - 1);
                let next = stop * ((width(state, 0..tab) / stop).floor() + 1.);
                assert!((width(state, 0..tab + 1) - next).abs() < px(0.01));
            };
            let gap = window.rem_size() * 0.25;
            check(input.read(cx), RAW, gap);
            input.update(cx, |state, cx| {
                state.set_selected_range(at..at, cx);
                state.replace_text_in_range(None, " ", window, cx);
            });
            window.draw(cx).clear(cx);
            check(input.read(cx), EDITED, px(0.));
            assert_eq!(input.read(cx).cursor(), at + 1);
            for (key, expected, advance) in [("ctrl-z", RAW, gap), ("ctrl-y", EDITED, px(0.))] {
                window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                window.draw(cx).clear(cx);
                check(input.read(cx), expected, advance);
            }
        });
    }

    #[test]
    fn only_concealed_markers_connect_prose_edges() {
        const RAW: &str = "日**ABC**本\n日[ABC](url)本\n日`ABC`本";
        with_draft(RAW, |input, window, cx| {
            window.draw(cx).clear(cx);
            let gap = window.rem_size() * 0.25;
            let link = RAW.find("日[").unwrap();
            let code = RAW.find("日`").unwrap();
            let plain = width(input.read(cx), code..code + "日".len());
            assert_eq!(
                width(input.read(cx), code..code + "日`".len()),
                plain + px(4.)
            );
            let bold = RAW.find("ABC").unwrap();
            for (caret, hidden) in [(RAW.len(), true), (bold, false), (0, true)] {
                input.update(cx, |state, cx| state.set_selected_range(caret..caret, cx));
                window.draw(cx).clear(cx);
                let state = input.read(cx);
                if hidden {
                    assert_eq!(width(state, 0..bold), plain + gap);
                } else {
                    assert_eq!(width(state, 0.."日".len()), plain);
                }
                let label = link + "日[".len();
                assert_eq!(width(state, link..label), plain + gap);
                assert_eq!(state.value().as_ref(), RAW);
            }
        });
    }

    #[test]
    fn ordinary_markdown_projection_has_no_automatic_advances() {
        const RAW: &str = "日A2本\n前$値A$後\n数式$x$、\n日 ABC　版\n日[ABC](url)本\n`値A`";
        with_draft(RAW, |input, window, cx| {
            window.draw(cx).clear(cx);
            let widths = |cx: &App| {
                let mut start = 0;
                RAW.lines()
                    .map(|line| {
                        let end = start + line.len();
                        let w = width(input.read(cx), start..end);
                        start = end + 1;
                        w
                    })
                    .collect::<Vec<_>>()
            };
            let spaced = widths(cx);
            input.update(cx, |state, cx| {
                state.set_source_span_provider(
                    Rc::new(|text, _, window, cx| {
                        markdown_projection(
                            Markdown::parse(&text.to_string()),
                            font(cx.theme().mono_font_family.clone()),
                            window,
                            cx,
                        )
                    }),
                    cx,
                );
            });
            window.draw(cx).clear(cx);
            let plain = widths(cx);
            // The plain source projection keeps its unpadded code metrics.
            let mut run = window.text_style().to_run("値A".len());
            run.font.family = cx.theme().mono_font_family.clone();
            let expected =
                window
                    .text_system()
                    .shape_line("値A".into(), window.rem_size(), &[run], None);
            assert_eq!(plain[5], expected.width);
            assert_ne!(spaced[5], plain[5]);
            for ((spaced, plain), em) in spaced.into_iter().zip(plain).zip([0.5, 0.4, 0.2, 0., 0.5])
            {
                assert!((spaced - plain - window.rem_size() * em).abs() < px(0.01));
            }
        });
    }

    #[test]
    fn inline_code_uses_native_mono_metrics_and_preserves_source_hits() {
        const RAW: &str = "前`あ`後\n前`abc`後\n前`` 値A1件あabc ``後";
        with_draft(RAW, |input, window, cx| {
            window.draw(cx).clear(cx);
            let mut run = window.text_style().to_run(0);
            run.font.family = cx.theme().mono_font_family.clone();
            for (literal, delimiter) in [("あ", "`"), ("abc", "`"), ("値A1件あabc", "`` ")] {
                let start = RAW.find(literal).unwrap();
                let end = start + literal.len();
                run.len = literal.len();
                let expected = window.text_system().shape_line(
                    literal.into(),
                    window.rem_size() * 0.875,
                    &[run.clone()],
                    None,
                );
                let closed = start - delimiter.len()..end + delimiter.len();
                assert!((width(input.read(cx), closed) - expected.width - px(8.)).abs() < px(0.01));
                for (offset, _) in literal.char_indices() {
                    let at = start + offset;
                    let state = input.read(cx);
                    let bounds = state.range_to_bounds(&(at..at)).unwrap();
                    let x =
                        bounds.origin.x - state.range_to_bounds(&(start..start)).unwrap().origin.x;
                    assert!((x - expected.x_for_index(offset)).abs() < px(0.01));
                    input.update(cx, |state, cx| {
                        assert_eq!(
                            state.character_index_for_point(
                                bounds.center() + point(px(1.), px(0.)),
                                window,
                                cx,
                            ),
                            Some(RAW[..at].encode_utf16().count()),
                            "{literal} at {offset}",
                        );
                    });
                }
                input.update(cx, |state, cx| state.set_selected_range(start..end, cx));
                window.draw(cx).clear(cx);
                let state = input.read(cx);
                assert_eq!(state.concealed_source_markers(window).len(), 4);
                assert_eq!(state.selected_range(), start..end);
                assert!((width(state, start..end) - expected.width).abs() < px(0.01));
                assert_eq!(state.value().as_ref(), RAW);
                input.update(cx, |state, cx| state.set_selected_range(0..0, cx));
                window.draw(cx).clear(cx);
            }
        });
    }

    #[test]
    fn wrapped_code_keeps_continuation_padding_and_raw_ime_offsets() {
        with_draft("", |input, window, cx| {
            let text = "値abcあ".repeat(36);
            let raw = format!("`{text}`");
            input.update(cx, |state, cx| state.set_value(raw.clone(), window, cx));
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let state = input.read(cx);
            assert!(state.display_map().wrap_row_count() > 1);
            let pos = |at| state.range_to_bounds(&(at..at)).unwrap().origin;
            let first = pos(1);
            let next = text
                .char_indices()
                .map(|(i, _)| i + 1)
                .find(|&i| pos(i).y > first.y)
                .unwrap();
            assert_eq!(pos(next).x, first.x);
            assert_eq!(first.x - pos(0).x, px(4.));
            let at = "`値a".len();
            input.update(cx, |state, cx| {
                state.set_selected_range(at..at, cx);
                state.replace_and_mark_text_in_range(None, "に", Some(1..1), window, cx);
            });
            window.draw(cx).clear(cx);
            input.update(cx, |state, cx| {
                assert!(state.concealed_source_markers(window).is_empty());
                assert_eq!(state.marked_text_range(window, cx), Some(3..4));
                let bounds = state.text_bounds().unwrap();
                let ime = state.bounds_for_range(4..4, bounds, window, cx).unwrap();
                let end = at + "に".len();
                assert_eq!(
                    ime.origin,
                    state.range_to_bounds(&(end..end)).unwrap().origin
                );
                state.replace_and_mark_text_in_range(None, "", None, window, cx);
            });
            window.draw(cx).clear(cx);
            assert_eq!(input.read(cx).value().as_ref(), raw);
            assert_eq!(input.read(cx).cursor(), at);
            input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "に", Some(1..1), window, cx);
                state.replace_text_in_range(None, "日", window, cx);
            });
            window.draw(cx).clear(cx);
            assert_eq!(input.read(cx).value().as_ref(), raw.replacen('a', "a日", 1));
            assert_eq!(input.read(cx).cursor(), at + "日".len());
        });
    }

    #[test]
    fn wrapping_counts_internal_gaps_and_leaves_continuations_flush() {
        with_draft("日A", |input, window, cx| {
            let state = input.read(cx);
            let initial = state.text_bounds().unwrap();
            let pair = width(state, 0.."日A".len());
            let gap = window.rem_size() * 0.25;
            // Choose a line that fits without the advances and overflows with them.
            let count = (initial.size.width / (pair - gap) * 0.95).floor() as usize;
            let mut breaks = Vec::new();
            for token in ["日A", "日[A](url)"] {
                let source = token.repeat(count);
                input.update(cx, |state, cx| state.set_value(source.clone(), window, cx));
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
                let state = input.read(cx);
                assert_eq!(state.display_map().wrap_row_count(), 2);
                assert!(state.text_bounds().unwrap().size.height > initial.size.height);
                let pos = |offset| state.range_to_bounds(&(offset..offset)).unwrap().origin;
                let origin = pos(0);
                let (index, (start, _)) = source
                    .match_indices(['日', 'A'])
                    .enumerate()
                    .find(|(_, (i, _))| pos(*i).y > origin.y)
                    .unwrap();
                assert_eq!(pos(start).x, origin.x);
                breaks.push(index);
                assert_eq!(state.value().as_ref(), source);
            }
            assert_eq!(breaks[0], breaks[1]);
        });
    }

    #[test]
    fn markers_follow_caret_and_selection_without_rewriting_raw_markdown() {
        const RAW: &str = "**bold** [text](url)";
        with_draft(RAW, |input, window, cx| {
            for (selection, hidden) in [
                (0..0, vec![0..2, 6..8, 9..10, 14..20]),
                (4..4, vec![9..10, 14..20]),
                (11..11, vec![0..2, 6..8]),
                (1..19, vec![]),
                (20..20, vec![0..2, 6..8, 9..10, 14..20]),
            ] {
                input.update(cx, |state, cx| state.set_selected_range(selection, cx));
                window.draw(cx).clear(cx);
                assert_eq!(input.read(cx).concealed_source_markers(window), hidden);
                assert_eq!(input.read(cx).value().as_ref(), RAW);
            }
        });
    }

    #[test]
    fn arrows_skip_closed_markers_and_step_through_open_ones() {
        with_draft("**bold**", |input, window, cx| {
            for (from, key, to) in [
                (0, "right", 2),
                (2, "left", 1),
                (8, "left", 6),
                (0, "shift-right", 2),
            ] {
                input.update(cx, |state, cx| state.set_selected_range(from..from, cx));
                window.draw(cx).clear(cx);
                window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                assert_eq!(input.read(cx).cursor(), to, "{key} from {from}");
            }
        });
    }

    #[test]
    fn fences_only_open_on_their_own_line() {
        const RAW: &str = "```rs\nlet a = 1;\n```";
        with_draft(RAW, |input, window, cx| {
            let end = RAW.len();
            for (caret, hidden) in [
                (3, vec![end - 3..end]),
                (8, vec![0..5, end - 3..end]),
                (end, vec![0..5]),
            ] {
                input.update(cx, |state, cx| state.set_selected_range(caret..caret, cx));
                window.draw(cx).clear(cx);
                assert_eq!(input.read(cx).concealed_source_markers(window), hidden);
            }
        });
    }

    #[test]
    fn cancelling_ime_at_a_gap_restores_the_original_caret() {
        const RAW: &str = "𠮷API版";
        with_draft(RAW, |input, window, cx| {
            let at = "𠮷".len();
            let before = input.read(cx).range_to_bounds(&(at..at)).unwrap();
            input.update(cx, |state, cx| {
                state.set_selected_range(at..at, cx);
                state.replace_and_mark_text_in_range(None, "に", Some(1..1), window, cx);
                assert_eq!(state.marked_text_range(window, cx), Some(2..3));
            });
            window.draw(cx).clear(cx);
            input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "", None, window, cx);
                assert_eq!(state.marked_text_range(window, cx), None);
            });
            window.draw(cx).clear(cx);
            let state = input.read(cx);
            assert_eq!(state.value().as_ref(), RAW);
            assert_eq!(state.cursor(), at);
            assert_eq!(state.range_to_bounds(&(at..at)), Some(before));
        });
    }

    #[test]
    fn ime_preedit_and_commit_in_bold_use_original_offsets() {
        with_draft("**ab**", |input, window, cx| {
            input.update(cx, |state, cx| {
                state.set_selected_range(3..3, cx);
                state.replace_and_mark_text_in_range(None, "にほん", Some(3..3), window, cx);
            });
            window.draw(cx).clear(cx);
            assert_eq!(input.read(cx).value().as_ref(), "**aにほんb**");
            assert!(input.read(cx).concealed_source_markers(window).is_empty());
            input.update(cx, |state, cx| {
                assert_eq!(state.marked_text_range(window, cx), Some(3..6));
                let bounds = state.text_bounds().unwrap();
                let ime = state.bounds_for_range(6..6, bounds, window, cx).unwrap();
                let end = "**aにほん".len();
                assert_eq!(
                    ime.origin,
                    state.range_to_bounds(&(end..end)).unwrap().origin
                );
                state.replace_text_in_range(None, "日本", window, cx)
            });
            window.draw(cx).clear(cx);
            assert_eq!(input.read(cx).value().as_ref(), "**a日本b**");
            assert_eq!(input.read(cx).cursor(), "**a日本".len());
            for (key, expected) in [("ctrl-z", "**ab**"), ("ctrl-y", "**a日本b**")] {
                window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                window.draw(cx).clear(cx);
                assert_eq!(input.read(cx).value().as_ref(), expected, "{key}");
            }
        });
    }
}
