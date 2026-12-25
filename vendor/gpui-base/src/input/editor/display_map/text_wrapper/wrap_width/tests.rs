// Modified by the fuzukue contributors. See VENDORED.md for details.
//! Differential wrapping and edit invalidation checks over the original display-map implementation.

use super::super::{TextWrapper, WrappingIndent, measured_wrap, measured_wrap_boundaries};
use super::*;
use crate::input::RopeExt as _;
use gpui::{App, TestAppContext, font};
use ropey::Rope;
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation as _;

/// Deterministic fractional glyph widths include multibyte graphemes and contextual ligatures.
fn measure(text: &str) -> Pixels {
    let width: f32 = text
        .graphemes(true)
        .map(|g| {
            if g == "\t" {
                28.25
            } else if g.is_ascii() {
                7.125
            } else {
                15.75
            }
        })
        .sum();
    px(width - text.matches("fi").count() as f32 * 0.875)
}

/// Compare complete logical-to-visual row geometry, including continuation indentation.
fn rows(wrapper: &TextWrapper) -> Vec<(usize, u32, Vec<Range<usize>>)> {
    wrapper
        .iter_lines()
        .map(|line| (line.len(), line.indent, line.wrapped_lines.to_vec()))
        .collect()
}

/// Run the same row-splice path with deterministic glyph widths and count actual rewraps.
fn resize(wrapper: &mut TextWrapper, text: &Rope, width: Pixels, reuse: bool) -> usize {
    wrapper.wrap_width = Some(width);
    let indent = wrapper.wrapping_indent;
    let mut calls = 0;
    wrapper.update_lines(
        text,
        &(0..text.len()),
        text,
        reuse,
        &mut |line, width, _| {
            calls += 1;
            measured_wrap(line, width, indent, |range| measure(&line[range]))
        },
    );
    calls
}

#[test]
fn oversized_words_keep_measurement_work_local() {
    for length in [8192, 16_384] {
        for prefix in ["", "short ", "    "] {
            let text = format!("{prefix}{}", "x".repeat(length));
            for indent in [WrappingIndent::None, WrappingIndent::Same] {
                for width in [80., 256., 512.] {
                    let mut measured_bytes = 0;
                    let mut longest_probe = 0;
                    let measured = measured_wrap(&text, px(width), indent, |part| {
                        measured_bytes += part.len();
                        longest_probe = longest_probe.max(part.len());
                        px(part.len() as f32)
                    });
                    let original = measured_wrap_boundaries(&text, px(width), indent, |part| {
                        px(part.len() as f32)
                    });
                    assert_eq!(measured.boundaries, original);
                    assert!(
                        longest_probe <= 4 * width as usize,
                        "a {width}-pixel row measured a {longest_probe}-byte suffix"
                    );
                    assert!(
                        measured_bytes <= 32 * text.len(),
                        "{} bytes required {measured_bytes} bytes of shaping",
                        text.len()
                    );
                }
            }
        }
    }
}

#[test]
fn cached_resize_matches_cold_unicode_wrapping_at_fractional_thresholds() {
    let text = Rope::from(
        "    alphabet 中文😀 e\u{301} family 👨‍👩‍👧‍👦 finish\n\tfi ffi office\nمرحبا بالعالم\n\r\nend",
    );
    for indent in [WrappingIndent::None, WrappingIndent::Same] {
        let mut cached = TextWrapper::new(font("test"), px(14.), Some(px(160.)));
        cached.wrapping_indent = indent;
        resize(&mut cached, &text, px(160.), false);
        let mut reused = 0;
        // Narrow, widen, then jump across multiple break thresholds; test exact and adjacent floats.
        for value in (1..1440).chain((1..1440).rev()).chain([4096, 1, 1600, 23]) {
            for width in [
                value as f32 / 8.,
                (value as f32 / 8.).next_up(),
                (value as f32 / 8.).next_down(),
            ] {
                let wrapped = resize(&mut cached, &text, px(width), true);
                reused += text.lines_len().saturating_sub(wrapped);
                let mut cold = TextWrapper::new(font("test"), px(14.), Some(px(width)));
                cold.wrapping_indent = indent;
                cold._update(&text, &(0..text.len()), &text, &mut |line, width, _| {
                    measured_wrap_boundaries(line, width, indent, measure)
                });
                assert_eq!(
                    rows(&cached),
                    rows(&cold),
                    "width={width}, indent={indent:?}"
                );
            }
        }
        assert!(reused > 1000, "nearby widths must reuse real row geometry");
    }
}

/// Bad estimates, including a split inside a ligature, cannot decide a break.
#[test]
fn verified_hint_matches_grapheme_search_and_reduces_shaping() {
    let text = "    Proof of the first lemma. 仮定と結論 fi e\u{301} 👩‍💻\n".repeat(8);
    for indent in [WrappingIndent::Same, WrappingIndent::None] {
        for width in [1., 25., 80., 176.5, 385., 800., 10000.] {
            let expected = measured_wrap_boundaries(&text, px(width), indent, measure);
            for offset in [0, 1, 9, 19, 63, 110, 250, 1000] {
                let checked = super::super::wrap_with_hint(
                    &text,
                    px(width),
                    indent,
                    |start, _| Some(start + offset),
                    |r| measure(&text[r]),
                );
                assert_eq!(checked.boundaries, expected);
            }
        }
    }
    let text = "a long math manuscript with compact references and definitions ".repeat(19);
    let mut baseline = 0;
    let mut probes = 0;
    let original = measured_wrap(&text, px(630.), WrappingIndent::Same, |r| {
        baseline += 1;
        px(r.len() as f32 * 7.)
    });
    let guided = super::super::wrap_with_hint(
        &text,
        px(630.),
        WrappingIndent::Same,
        |start, _| Some(start + 90),
        |r| {
            probes += 1;
            px(r.len() as f32 * 7.)
        },
    );
    assert_eq!(guided.boundaries, original.boundaries);
    assert!(probes * 2 < baseline, "{probes} probes vs {baseline}");
}

/// A short changed line invalidates only itself while distant rows retain their measured decisions.
#[gpui::test]
fn resize_reuses_measured_lines_and_invalidates_edits_fonts_indent_and_tokens(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        let text = Rope::from("short\n    a longer line containing 中文 and fi\nlast\n");
        let mut cached = TextWrapper::new(font("Arial"), px(14.), Some(px(1000.)));
        cached.update(&text, &(0..0), &text, cx);
        MEASURED_LINES.with(|count| count.set(0));
        for width in (800..1000).rev() {
            cached.set_wrap_width(Some(px(width as f32)), cx);
        }
        assert_eq!(
            MEASURED_LINES.with(|count| count.get()),
            0,
            "fitting lines must not be shaped again during a width drag"
        );
        cached.set_wrap_width(Some(px(1.)), cx);
        assert!(MEASURED_LINES.with(|count| count.get()) > 0);
        assert_cold(&cached, cx);

        let mut edited = text.clone();
        edited.replace(0..5, "edited 中文😀 new line\ninserted");
        cached.update(
            &edited,
            &(0..5),
            &Rope::from("edited 中文😀 new line\ninserted"),
            cx,
        );
        cached.set_wrap_width(Some(px(82.5)), cx);
        assert_cold(&cached, cx);
        cached.set_font(font("Arial"), px(22.), cx);
        assert_cold(&cached, cx);
        cached.set_wrapping_indent(WrappingIndent::None, cx);
        assert_cold(&cached, cx);
        cached.set_inline_metrics(std::rc::Rc::from([(0..6, px(80.))]), cx);
        cached.set_wrap_width(Some(px(120.)), cx);
        assert_cold(&cached, cx);
        cached.set_wrap_width(None, cx);
        assert_cold(&cached, cx);
        cached.set_wrap_width(Some(px(130.)), cx);
        assert_cold(&cached, cx);
    });
}

#[gpui::test]
fn whole_manuscript_edit_reuses_only_unchanged_plain_rows(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let prefix = "    abc 原稿の前半\n".repeat(180);
        let suffix = "    abc 原稿の後半\n".repeat(180);
        let mut previous = Rope::from(format!("{prefix}個別\n{suffix}").as_str());
        let mut wrapper = TextWrapper::new(font("Arial"), px(14.), Some(px(120.)));
        wrapper.prepare_if_need(&previous, cx);
        for insert in ["他の例\n", "ほかの例\n仮定\n", "🙂\n", "🙊\n", "", "章\n"] {
            let text = Rope::from(format!("{prefix}{insert}{suffix}").as_str());
            MEASURED_LINES.with(|count| count.set(0));
            assert!(wrapper.replace_document(&text, cx));
            assert!(MEASURED_LINES.with(|count| count.get()) < 5);
            assert_eq!(wrapper.text(), &text);
            assert_cold(&wrapper, cx);
            previous = text;
        }
        let changed = Rope::from(format!("{previous}終わり").as_str());
        assert!(wrapper.replace_document(&changed, cx));
        assert_cold(&wrapper, cx);
        wrapper.set_inline_metrics(std::rc::Rc::from([(0..1, px(64.))]), cx);
        assert!(!wrapper.replace_document(&previous, cx));
    });
}

/// Typing, deleting and IME replacement anywhere in a long paragraph match a cold layout.
#[gpui::test]
fn edits_in_a_wrapped_paragraph_match_a_cold_layout(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let paragraph = "確率空間の仮定 the proof of fi e\u{301} lemma 👩‍💻 を、".repeat(20);
        for indent in [WrappingIndent::Same, WrappingIndent::None] {
            for source in [
                format!("前\n{paragraph}\n後"),
                format!("    {}", "x".repeat(700)),
                String::new(),
            ] {
                let mut text = Rope::from(source.as_str());
                let mut wrapper = TextWrapper::new(font("Arial"), px(14.), Some(px(180.)));
                wrapper.wrapping_indent = indent;
                wrapper.prepare_if_need(&text, cx);
                let mut at = 0;
                for (step, insert) in ["あ", " ", "", "longer words here ", "\n", "", "字", "。"]
                    .iter()
                    .cycle()
                    .take(120)
                    .enumerate()
                {
                    at = (at + step * 37) % (text.len() + 1);
                    let source = text.to_string();
                    let start = source.floor_char_boundary(at);
                    // Every other edit replaces up to a few characters.
                    let end = source.ceil_char_boundary((start + step % 2 * 7).min(source.len()));
                    text.replace(start..end, insert);
                    wrapper.update(&text, &(start..end), &Rope::from(*insert), cx);
                    assert_cold(&wrapper, cx);
                }
            }
        }
    });
}

/// Adding a character near the end of a paragraph measures that part, not all of it.
#[test]
fn a_hint_off_by_one_needs_few_measurements() {
    let text = "仮定".repeat(400);
    let mut probes = 0;
    let checked = super::super::wrap_with_hint(
        &text,
        px(630.),
        WrappingIndent::Same,
        |start, _| Some(start + 41 * 3),
        |r| {
            probes += 1;
            measure(&text[r])
        },
    );
    assert_eq!(
        checked.boundaries,
        measured_wrap_boundaries(&text, px(630.), WrappingIndent::Same, measure)
    );
    assert!(probes <= 4 * (checked.boundaries.len() + 1), "{probes}");
}

/// A fresh wrapper with the same source and rendering inputs is the uncached layout oracle.
fn assert_cold(cached: &TextWrapper, cx: &mut App) {
    let mut cold = TextWrapper::new(cached.font.clone(), cached.font_size, cached.wrap_width);
    cold.wrapping_indent = cached.wrapping_indent;
    cold.tab_size = cached.tab_size;
    cold.inline_metrics = cached.inline_metrics.clone();
    cold.update(&cached.text, &(0..0), &cached.text, cx);
    assert_eq!(rows(cached), rows(&cold));
}

/// Native shaping must preserve the original breaks across ligatures, fallback fonts and thresholds.
/// Windows headless mode uses no-op fonts, so borrow its real text system without opening a window.
#[cfg(target_os = "windows")]
#[test]
fn native_cached_resize_matches_original_word_and_grapheme_breaks() {
    let platform = gpui_platform::current_platform(false);
    let cx = TestAppContext::build_with_text_system(
        gpui::TestDispatcher::new(0),
        None,
        platform.text_system(),
    );
    cx.update(|cx| {
        for family in ["Arial", "Consolas"] {
            for font_size in [px(14.), px(19.5)] {
                let font = font(family);
                let system = gpui::WindowTextSystem::new(cx.text_system().clone());
                for indent in [WrappingIndent::None, WrappingIndent::Same] {
                    for text in [
                        "    office fi ffi alpha beta 中文😀 e\u{301} family 👨‍👩‍👧‍👦 finish",
                        "\tlong_word_without_a_break_0123456789\r",
                        "ab\tc\t中文\t\tend\t",
                        "    مرحبا بالعالم العربية السلام عليكم",
                    ] {
                        let source = Rope::from(text);
                        let mut cached = TextWrapper::new(font.clone(), font_size, Some(px(500.)));
                        cached.wrapping_indent = indent;
                        cached.update(&source, &(0..0), &source, cx);
                        // Reuse the same warm wrapper across tab-size changes as well as widths.
                        for tab_size in [2, 8, 4, 0, 4] {
                            cached.set_tab_size(tab_size, cx);
                            assert_cold(&cached, cx);
                            let measure = |text: &str| {
                                native_width(&system, &font, font_size, tab_size, text)
                            };
                            let threshold = f32::from(measure("ab\tc\t"));
                            let widths = (1..500).step_by(7).map(|n| n as f32).chain([
                                threshold,
                                threshold.next_down(),
                                threshold.next_up(),
                            ]);
                            for width in widths {
                                cached.set_wrap_width(Some(px(width)), cx);
                                let mut original =
                                    TextWrapper::new(font.clone(), font_size, Some(px(width)));
                                original.wrapping_indent = indent;
                                original._update(&source, &(0..0), &source, &mut |line, width, _| {
                                    measured_wrap_boundaries(line, width, indent, measure)
                                });
                                assert_eq!(
                                    rows(&cached),
                                    rows(&original),
                                    "font={family}, size={font_size:?}, tab_size={tab_size}, indent={indent:?}, width={width}, text={text:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    });
}

/// Measure `text` with native `font` shaping at `font_size`, then apply `tab_size` space stops.
#[cfg(target_os = "windows")]
fn native_width(
    system: &gpui::WindowTextSystem,
    font: &gpui::Font,
    font_size: Pixels,
    tab_size: usize,
    text: &str,
) -> Pixels {
    let layout = system.layout_line(
        text,
        font_size,
        &[gpui::TextRun {
            len: text.len(),
            font: font.clone(),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    let stop = crate::input::tab_stops::tab_stop_width(system, font, font_size, tab_size);
    crate::input::tab_stops::expanded_width(&layout, text, stop)
}

/// Changing tab stops invalidates both measured widths and reusable rows at an unchanged viewport.
#[cfg(target_os = "windows")]
#[test]
fn native_tab_size_changes_invalidate_warm_wrap_caches() {
    let platform = gpui_platform::current_platform(false);
    let cx = TestAppContext::build_with_text_system(
        gpui::TestDispatcher::new(0),
        None,
        platform.text_system(),
    );
    cx.update(|cx| {
        let font = font("Consolas");
        let font_size = px(14.);
        let system = gpui::WindowTextSystem::new(cx.text_system().clone());
        let width = native_width(&system, &font, font_size, 4, "abcdef") + px(0.5);
        let source = Rope::from("ab\tc\tde\n\txy\tz");
        let mut cached = TextWrapper::new(font, font_size, Some(width));
        cached.set_tab_size(2, cx);
        cached.update(&source, &(0..0), &source, cx);
        let narrow_stops = rows(&cached);
        MEASURED_LINES.with(|count| count.set(0));
        assert!(cached.set_tab_size(8, cx));
        assert!(MEASURED_LINES.with(|count| count.get()) > 0);
        assert_ne!(rows(&cached), narrow_stops);
        assert_cold(&cached, cx);
        MEASURED_LINES.with(|count| count.set(0));
        assert!(!cached.set_tab_size(8, cx));
        assert_eq!(MEASURED_LINES.with(|count| count.get()), 0);
        assert!(cached.set_tab_size(2, cx));
        assert_eq!(rows(&cached), narrow_stops);
        assert_cold(&cached, cx);
    });
}
