use super::*;
use crate::{SudaReOptions, profile};
use gpui_kit::{EntityInputHandler as _, TestAppContext};

fn manuscript(source: &str, cx: &mut gpui_kit::Context<SudaRe>) -> SudaRe {
    SudaRe::manuscript(
        source.to_owned(),
        SourceRange::new(0, source.len()),
        SudaReOptions::default(),
        |_, _, _, _| true,
        cx,
    )
}

#[gpui::test]
fn navigation_and_ime_before_paint_share_the_current_measurement(cx: &mut TestAppContext) {
    let source = "alpha beta $x$ and $x$.\nsecond line";
    cx.open_window(size(px(840.), px(410.)), |_, cx| manuscript(source, cx))
        .update(cx, |view, window, cx| {
            view.replace_document(source.into(), cx);
            let bounds = Bounds::new(Point::default(), size(px(769.), px(400.)));
            profile::reset();
            let first = view.measure(bounds.size.width, window);
            view.geometry = Some(Geometry {
                bounds,
                layout: Some(first.clone()),
            });
            let local = view
                .bounds_for_range(3..3, Bounds::default(), window, cx)
                .unwrap();
            assert_eq!(local, first.bounds(SourcePoint::new(3, Affinity::After), 3));
            view.move_horizontally(true, false, window, cx);
            view.move_vertically(true, true, window, cx);
            assert!(!view.selection.range().slice(source).unwrap().is_empty());
            assert!(Rc::ptr_eq(
                &view.layout_for_navigation(window).unwrap(),
                &first
            ));
            assert_eq!(profile::counters().builds, 1);
            assert_eq!(profile::counters().formula_misses, 1);
            assert_eq!(profile::counters().formula_hits, 1);
            for (at, _) in source.match_indices("$x$") {
                let span = SourceRange::new(at, at + 3);
                let center = view.source_bounds(span).unwrap().center();
                assert_eq!(view.source_at(center).unwrap().1, span);
            }
            let selection = view.selection();
            view.replace_and_mark_text_in_range(None, "仮", None, window, cx);
            assert!(view.painted_layout().is_none());
            let caret = view
                .bounds_for_range(0..0, Bounds::default(), window, cx)
                .unwrap();
            let composing = view.layout_for_navigation(window).unwrap();
            assert_eq!(
                caret,
                composing.bounds(SourcePoint::new(0, Affinity::After), 0)
            );
            assert_eq!(profile::counters().builds, 2);
            view.replace_and_mark_text_in_range(None, "変換", None, window, cx);
            assert!(!Rc::ptr_eq(
                &view.measure(bounds.size.width, window),
                &composing
            ));
            view.cancel_composition(cx);
            assert_eq!(selection, view.selection());
            view.measure(bounds.size.width, window);
            assert_eq!(profile::counters().builds, 4);
            view.replace_range(SourceRange::new(0, 0), "a".into(), cx)
                .unwrap();
            let edited = view.measure(bounds.size.width, window);
            assert!(edited.has_formula(SourceRange::new(12, 15)));
            assert_eq!(profile::counters().formula_misses, 1);
            view.history(false, cx);
            assert_eq!(source, view.source());
            assert!(
                view.measure(bounds.size.width, window)
                    .has_formula(SourceRange::new(11, 14))
            );
            assert_eq!(profile::counters().builds, 4);
            assert_eq!(profile::counters().incremental, 2);
            assert_eq!(profile::counters().retained_suffix, 2);
        })
        .unwrap();
}

#[gpui::test]
fn exact_width_font_palette_macro_and_scale_invalidate_geometry(cx: &mut TestAppContext) {
    let source = r"\newcommand{\foo}{x}
A $\foo$ end";
    cx.open_window(size(px(840.), px(410.)), |_, cx| manuscript(source, cx))
        .update(cx, |view, window, cx| {
            view.replace_document(source.into(), cx);
            profile::reset();
            let width = px(769.);
            let a = view.measure(px(769.44), window);
            let b = view.measure(width, window);
            assert!(!Rc::ptr_eq(&a, &b));
            assert!(Rc::ptr_eq(&b, &view.measure(width, window)));
            assert_eq!(profile::counters().builds, 2);
            assert_eq!(profile::counters().formula_hits, 1);
            let x = source.find("{x}").unwrap() + 1;
            view.replace_range(SourceRange::new(x, x + 1), "y".into(), cx)
                .unwrap();
            view.measure(width, window);
            assert_eq!(profile::counters().formula_misses, 2);
            view.set_theme(Theme::dark(), cx);
            view.measure(width, window);
            view.layout_with_font(width, window, font("monospace"));
            window.set_scale_factor(1.25);
            view.measure(width, window);
            crate::math::register_fonts(cx);
            view.measure(width, window);
            assert_eq!(profile::counters().formula_misses, 6);
            assert_eq!(profile::counters().builds, 7);
            view.set_view_mode(crate::ViewMode::Source, cx);
            let raw = view.measure(width, window);
            assert!(
                raw.rows
                    .iter()
                    .flat_map(|r| r.fragments.iter())
                    .all(|f| matches!(f.content, Content::Text { .. }))
            );
        })
        .unwrap();
}

#[gpui::test]
fn viewport_scroll_extent_uses_the_painted_rows_at_fractional_dpi(cx: &mut TestAppContext) {
    let source = "a short word followed by more words $x+y$ and more.\n".repeat(60);
    let (editor, cx) = cx.add_window_view(|_, cx| manuscript(&source, cx));
    for (scale, width) in [(1., 840.), (1.25, 420.), (1.5, 839.), (1., 840.)] {
        cx.simulate_scale_factor_change(scale);
        cx.simulate_resize(size(px(width), px(320.)));
        cx.update(|window, cx| {
            editor.update(cx, |v, _| v.invalidate_layout());
            profile::reset();
            window.draw(cx).clear(cx);
            let v = editor.read(cx);
            let g = v.geometry.as_ref().unwrap();
            let layout = g.layout.as_ref().unwrap();
            assert!(Rc::ptr_eq(
                layout,
                &v.layout_for_navigation(window).unwrap()
            ));
            let scroll = v.scroll_handle().clone();
            let expected = layout.size.height + px(28.) - scroll.bounds().size.height;
            assert!((scroll.max_offset().y - expected).abs() <= px(2.));
            scroll.set_offset(point(px(0.), px(-100.)));
            window.draw(cx).clear(cx);
            assert_eq!(profile::counters().builds, 1);
            assert_eq!(profile::counters().editable_paints, 2);
            assert!(scroll.offset().y < px(0.));
        });
    }
}

#[gpui::test]
fn a_subpixel_width_change_rewraps_and_moves_the_source_hit(cx: &mut TestAppContext) {
    let source = "alpha beta";
    cx.open_window(size(px(840.), px(410.)), |_, cx| manuscript(source, cx))
        .update(cx, |view, window, _| {
            let wide = view.measure(px(769.44), window);
            let threshold = wide.rows[0].width;
            let exact = view.measure(threshold, window);
            let narrow = view.measure(threshold - px(0.01), window);
            assert_eq!(exact.rows.len(), 1);
            assert_eq!(narrow.rows.len(), 2);
            assert_eq!(narrow.size.height, exact.size.height * 2.);
            let at = SourcePoint::new(6, Affinity::After);
            let caret = narrow.bounds(at, at.byte);
            assert_eq!(caret.top(), exact.size.height);
            assert_eq!(narrow.point_at(caret.center(), false).byte, at.byte);
            let restored = view.measure(threshold, window);
            assert_eq!(restored.bounds(at, at.byte), exact.bounds(at, at.byte));
        })
        .unwrap();
}

// Independent reference: parse again and run the original continuous flow
// without the paragraph splitter, old projection, rows or formula cache.
fn compare_full(view: &SudaRe, width: Pixels, window: &Window) -> Rc<DocumentLayout> {
    let actual = view.measure(width, window);
    let parts = if view.composition.is_some() || view.active_formula().is_some() {
        view.display_parts()
    } else {
        let snapshot = sudare_core::Snapshot::parse(view.source().to_owned());
        let mut parts =
            crate::projection::manuscript(&snapshot, view.chapters, view.options.math_preview);
        crate::projection::clip(&mut parts, view.source(), view.visible());
        parts
    };
    let font = view.layouts.borrow().context.as_ref().unwrap().font.clone();
    let mut math = MathCache::default();
    let mut typesetter = Typesetter {
        window,
        font: &font,
        math: &mut math,
    };
    let full = DocumentLayout::new(
        &parts,
        width,
        view.options.wrap,
        view.theme,
        &mut typesetter,
        true,
    );
    assert_eq!(actual.size, full.size);
    assert_eq!(actual.source_order, full.source_order);
    assert_eq!(actual.rows.len(), full.rows.len());
    let text = view.input_text();
    for (row, reference) in actual.rows.iter().zip(&full.rows) {
        let metrics = |r: &Row| {
            (
                r.source_start(),
                r.base + r.end,
                r.top,
                r.x,
                r.width,
                r.ascent,
                r.descent,
                r.alignment,
                r.cell.clone(),
                r.fragments.len(),
                r.tag.as_ref().map(|(x, t)| (*x, t.width, t.text.clone())),
            )
        };
        assert_eq!(metrics(row), metrics(reference));
        let hit = |x| {
            let p = point(x, reference.top + reference.height() / 2.);
            assert_eq!(actual.source_at(p), full.source_at(p));
            for extend in [false, true] {
                assert_eq!(actual.point_at(p, extend), full.point_at(p, extend));
            }
        };
        hit(px(0.));
        hit(width);
        if let Some((x, tag)) = &reference.tag {
            hit(*x + tag.width / 2.);
        }
        for (f, g) in row.fragments.iter().zip(reference.fragments.iter()) {
            assert_eq!(row.source_span(f.span), g.span);
            assert_eq!(f.x, g.x);
            assert_eq!(f.content.metrics(), g.content.metrics());
            match (&f.content, &g.content) {
                (Content::Math { spans: a, .. }, Content::Math { spans: b, .. }) => {
                    assert_eq!(row.source_span(a.whole), b.whole);
                    assert_eq!(row.source_span(a.body), b.body);
                    assert!(actual.has_formula(b.whole));
                }
                (
                    Content::Text {
                        line: a,
                        generated: ag,
                        source: asrc,
                    },
                    Content::Text {
                        line: b,
                        generated: bg,
                        source: bsrc,
                    },
                ) => {
                    assert_eq!((&a.text, ag, asrc), (&b.text, bg, bsrc));
                }
                _ => panic!("fragment changed kind"),
            }
            for fraction in [0.25, 0.75] {
                hit(reference.x + g.x + g.content.metrics().0 * fraction);
            }
            for span in [
                Some(view.input_selection().range()),
                view.composition.as_ref().map(|c| c.marked),
            ]
            .into_iter()
            .flatten()
            {
                let local = row.local_range(span);
                let overlap = |a: SourceRange, b: SourceRange| {
                    let lo = a.start.max(b.start);
                    let hi = a.end.min(b.end);
                    (lo < hi).then_some(SourceRange::new(lo, hi))
                };
                assert_eq!(
                    overlap(f.span, local).map(|s| row.source_span(s)),
                    overlap(g.span, span)
                );
            }
        }
    }
    for byte in text.char_indices().map(|(i, _)| i).chain([text.len()]) {
        for affinity in [Affinity::Before, Affinity::After] {
            let at = SourcePoint::new(byte, affinity);
            assert_eq!(actual.bounds(at, byte), full.bounds(at, byte));
            assert_eq!(actual.bounds(at, text.len()), full.bounds(at, text.len()));
            for down in [false, true] {
                assert_eq!(actual.line_edge(at, down), full.line_edge(at, down));
                assert_eq!(
                    actual.move_vertically(at, down, None, true),
                    full.move_vertically(at, down, None, true)
                );
            }
        }
    }
    actual
}

fn assert_reflow(prefix: usize, rebuilt: usize, suffix: usize) {
    let s = profile::counters();
    assert_eq!(
        (
            s.builds,
            s.incremental,
            s.retained_prefix,
            s.rebuilt,
            s.retained_suffix
        ),
        (0, 1, prefix, rebuilt, suffix)
    );
}

#[gpui::test]
fn manuscript_comments_stay_editable_across_selection_and_reflow(cx: &mut TestAppContext) {
    let source = "先頭 $x$\r\n本文% コメントの「確認」、続き。\r\n最後";
    cx.open_window(size(px(600.), px(400.)), |_, cx| manuscript(source, cx))
        .update(cx, |view, window, cx| {
            let width = px(110.);
            let original = compare_full(view, width, window);
            let start = source.find('%').unwrap();
            let end = source.find("確認").unwrap();
            let comment = |view: &SudaRe| {
                view.display_parts()
                    .into_iter()
                    .find(|p| p.kind == PartKind::Text(TextStyle::Comment))
            };
            let before = comment(view).unwrap();
            assert_eq!(before.text, "% コメントの「確認」、続き。");
            view.set_head(SourcePoint::new(end, Affinity::After), false, cx);
            assert!(comment(view) == Some(before.clone()));
            view.set_head(SourcePoint::new(start, Affinity::After), true, cx);
            assert_eq!(
                view.selection().range().slice(source),
                Some("% コメントの「")
            );
            assert!(Rc::ptr_eq(&original, &compare_full(view, width, window)));

            view.set_head(SourcePoint::new(end, Affinity::After), false, cx);
            view.replace_and_mark_text_in_range(None, "仮", None, window, cx);
            assert_eq!(
                comment(view).unwrap().text,
                "% コメントの「仮確認」、続き。"
            );
            assert_eq!(view.source(), source);
            compare_full(view, width, window);
            view.cancel_composition(cx);
            compare_full(view, width, window);

            profile::reset();
            view.replace_range(SourceRange::new(start, start + 1), String::new(), cx)
                .unwrap();
            assert!(comment(view).is_none());
            compare_full(view, width, window);
            assert_reflow(1, 1, 1);
            view.history(false, cx);
            assert_eq!(view.source(), source);
            assert!(comment(view) == Some(before));
            compare_full(view, width, window);
        })
        .unwrap();
}

#[gpui::test]
fn japanese_reflow_rebases_both_ends_and_preserves_shared_geometry(cx: &mut TestAppContext) {
    let source = "序章\r\n中央の「段落」、次へ。\r\n数式 $x+y$ と日本語。\n最後";
    cx.open_window(size(px(600.), px(400.)), |_, cx| manuscript(source, cx))
        .update(cx, |view, window, cx| {
            let width = px(115.25);
            let original = compare_full(view, width, window);
            for (i, at) in [0, source.find("段落").unwrap(), source.len()]
                .into_iter()
                .enumerate()
            {
                let index = [0, 1, 3][i];
                profile::reset();
                let inserted = "「追記」、かなと漢字を折り返す。";
                view.replace_range(SourceRange::new(at, at), inserted.into(), cx)
                    .unwrap();
                let edited = compare_full(view, width, window);
                assert_reflow(index, 1, 3 - index);
                assert!(edited.size.height > original.size.height);
                if index == 0 {
                    assert!(Rc::ptr_eq(
                        &original.rows.last().unwrap().fragments,
                        &edited.rows.last().unwrap().fragments
                    ));
                }
                let start = view.source().find("$x+y$").unwrap();
                let span = SourceRange::new(start, start + 5);
                view.geometry = Some(Geometry {
                    bounds: Bounds::new(point(px(4.), px(-37.)), size(width, edited.size.height)),
                    layout: Some(edited.clone()),
                });
                let center = view.source_bounds(span).unwrap().center();
                assert_eq!(view.source_at(center).unwrap().1, span);
                view.set_selection(
                    Selection {
                        anchor: SourcePoint::new(view.source().len(), Affinity::Before),
                        head: SourcePoint::new(0, Affinity::After),
                    },
                    cx,
                );
                compare_full(view, width, window);
                view.history(false, cx);
                assert!(view.source_at(center).is_none());
                assert_eq!(view.source(), source);
                compare_full(view, width, window);
                view.history(true, cx);
                assert_eq!(
                    view.source(),
                    format!("{}{inserted}{}", &source[..at], &source[at..])
                );
                compare_full(view, width, window);
                view.history(false, cx);
                compare_full(view, width, window);
            }
        })
        .unwrap();
}

#[gpui::test]
fn split_join_ime_and_sustained_typing_release_old_rows(cx: &mut TestAppContext) {
    let source = "header\nabc後半\rtail $a$\n";
    cx.open_window(size(px(600.), px(400.)), |_, cx| manuscript(source, cx))
        .update(cx, |view, window, cx| {
            let width = px(98.375);
            let at = source.find("後半").unwrap();
            compare_full(view, width, window);
            profile::reset();
            view.replace_range(SourceRange::new(at, at), "\r\n".into(), cx)
                .unwrap();
            compare_full(view, width, window);
            assert_reflow(1, 2, 2);
            profile::reset();
            view.replace_range(SourceRange::new(at, at + 2), String::new(), cx)
                .unwrap();
            assert_eq!(view.source(), source);
            compare_full(view, width, window);
            assert_reflow(1, 1, 2);
            for preedit in ["か", "かな", "仮名"] {
                profile::reset();
                view.replace_and_mark_text_in_range(None, preedit, Some(0..1), window, cx);
                compare_full(view, width, window);
                assert_reflow(1, 1, 2);
            }
            view.cancel_composition(cx);
            assert_eq!(view.source(), source);
            let mut current = compare_full(view, width, window);
            let tail = current.rows.last().unwrap().fragments.clone();
            for i in 0..100 {
                let old = Rc::downgrade(&current);
                let changed = Rc::downgrade(&current.rows[1].fragments);
                let pos = view.selection().head.byte;
                profile::reset();
                let ch = if i % 2 == 0 { "a" } else { "字" };
                view.replace_range(SourceRange::new(pos, pos), ch.into(), cx)
                    .unwrap();
                current = view.measure(width, window);
                assert_reflow(1, 1, 2);
                assert_eq!(profile::counters().formula_hits, 0);
                assert!(old.upgrade().is_none() && changed.upgrade().is_none());
                assert!(Rc::ptr_eq(&tail, &current.rows.last().unwrap().fragments));
                if i % 10 == 9 {
                    compare_full(view, width, window);
                }
            }
            for _ in 0..100 {
                view.history(false, cx);
                view.measure(width, window);
            }
            assert_eq!(view.source(), source);
            compare_full(view, width, window);
            for width in [px(769.44), px(769.), px(98.375)] {
                profile::reset();
                compare_full(view, width, window);
                assert_eq!(profile::counters().builds, 1);
            }
        })
        .unwrap();
}

#[gpui::test]
fn distant_dependencies_and_structural_edits_match_fresh_flow(cx: &mut TestAppContext) {
    let source = r"先頭
\newcommand{\val}{x}
See \eqref{last} and $\val$.
\section{Heading}
\begin{align}a&=b\\c&=d\end{align}
\begin{align}e&=f\label{last}\end{align}
\begin{enumerate}[start=9]
\item First item breaks over many lines.
\item \begin{itemize}\item $y$\end{itemize}
\end{enumerate}
\begin{tabular}{lc}
One long cell that wraps & $a$ \\
Two & $b$ \\
\end{tabular}
Tail $\val$ and \eqref{last}.
終端";
    cx.open_window(size(px(600.), px(400.)), |_, cx| manuscript(source, cx))
        .update(cx, |view, window, cx| {
            let width = px(176.375);
            let first = compare_full(view, width, window);
            assert!(first.rows.iter().any(|r| r.cell.is_some()));
            assert!(!first.source_order.is_empty());
            assert!(first.rows.iter().any(|r| r.alignment.is_some()));
            for (needle, replacement) in [
                ("先頭", "追記してから折り返す。".repeat(4)),
                ("{x}", "{x^{2}+w}".into()),
                ("Heading", "Heading}\\section{追加".into()),
                ("a&=b", "abcdefghi&=b".into()),
                ("c&=d", "c&=d\\nonumber".into()),
                ("start=9", "start=1999".into()),
                ("First item", "追加\\item First item".into()),
                ("$a$", "$a_1+a_2+a_3$".into()),
                ("{lc}", "{rl}".into()),
                ("\\end{tabular}", String::new()),
                ("\\begin{enumerate}", String::new()),
                ("$y$", "$y".into()),
            ] {
                let start = source.find(needle).unwrap();
                let range = SourceRange::new(start, start + needle.len());
                profile::reset();
                view.replace_range(range, replacement, cx).unwrap();
                let edited = compare_full(view, width, window);
                let stats = profile::counters();
                if needle == "{x}" || needle == "c&=d" {
                    assert!(stats.rebuilt > 1);
                }
                if matches!(needle, "先頭" | "start=9" | "First item" | "$a$" | "{lc}") {
                    assert_eq!(stats.rebuilt, 1, "{needle}");
                    assert_eq!(stats.incremental, 1);
                }
                if needle == "先頭" {
                    assert!(Rc::ptr_eq(
                        &first
                            .rows
                            .iter()
                            .find(|r| r.cell.is_some())
                            .unwrap()
                            .fragments,
                        &edited
                            .rows
                            .iter()
                            .find(|r| r.cell.is_some())
                            .unwrap()
                            .fragments,
                    ));
                }
                view.history(false, cx);
                assert_eq!(view.source(), source);
                compare_full(view, width, window);
            }
        })
        .unwrap();
}

#[gpui::test]
fn shifted_math_reveal_and_coalesced_edits_rebase_the_current_projection(cx: &mut TestAppContext) {
    let source = "hidden\n始め\nabc\n式 $a+b$ と $x$\n終わり\nmasked";
    let visible = SourceRange::new(source.find('始').unwrap(), source.find("masked").unwrap());
    cx.open_window(size(px(520.), px(340.)), |_, cx| {
        SudaRe::manuscript(
            source.into(),
            visible,
            SudaReOptions::default(),
            |_, _, _, _| true,
            cx,
        )
    })
    .update(cx, |view, window, cx| {
        let width = px(144.875);
        compare_full(view, width, window);
        profile::reset();
        for insertion in ["日本語", "ab", "。"] {
            let at = visible.start;
            view.replace_range(SourceRange::new(at, at), insertion.into(), cx)
                .unwrap();
        }
        let layout = compare_full(view, width, window);
        assert_reflow(0, 1, 4);
        let start = view.source().find("$a+b$").unwrap();
        let span = SourceRange::new(start, start + 5);
        view.geometry = Some(Geometry {
            bounds: Bounds::new(point(px(21.), px(-18.)), size(width, layout.size.height)),
            layout: Some(layout),
        });
        let bounds = view.source_bounds(span).unwrap();
        let position = point(bounds.left() + bounds.size.width / 4., bounds.center().y);
        view.mouse_down(
            &gpui_kit::MouseDownEvent {
                position,
                click_count: 1,
                ..Default::default()
            },
            window,
            cx,
        );
        view.mouse_up(
            &gpui_kit::MouseUpEvent {
                position,
                click_count: 1,
                ..Default::default()
            },
            window,
            cx,
        );
        assert_eq!(view.active_formula(), Some(span));
        assert!(!compare_full(view, width, window).has_formula(span));
        view.replace_range(SourceRange::new(start + 1, start + 2), "a^2".into(), cx)
            .unwrap();
        compare_full(view, width, window);
        view.set_head(SourcePoint::new(visible.start, Affinity::After), false, cx);
        assert!(compare_full(view, width, window).has_formula(SourceRange::new(start, start + 7)));
        view.history(false, cx);
        assert!(compare_full(view, width, window).has_formula(span));
    })
    .unwrap();
}

#[gpui::test]
fn clipped_list_uses_full_flow_and_whole_replacement_drops_old_rows(cx: &mut TestAppContext) {
    let source = "intro\n\\begin{enumerate}\n\\item a\n\\item b\n\\end{enumerate}\nend";
    let visible = SourceRange::new(source.find("\\item").unwrap(), source.len());
    cx.open_window(size(px(520.), px(360.)), |_, cx| {
        SudaRe::manuscript(
            source.into(),
            visible,
            SudaReOptions::default(),
            |_, _, _, _| true,
            cx,
        )
    })
    .update(cx, |view, window, cx| {
        let width = px(136.);
        let first = compare_full(view, width, window);
        assert!(
            view.layouts
                .borrow()
                .measured
                .as_ref()
                .unwrap()
                .plan
                .is_none()
        );
        let old = Rc::downgrade(&first.rows[0].fragments);
        drop(first);
        profile::reset();
        view.replace_range(
            SourceRange::new(source.len(), source.len()),
            "後".into(),
            cx,
        )
        .unwrap();
        compare_full(view, width, window);
        assert_eq!(profile::counters().builds, 1);
        assert!(old.upgrade().is_none());
        profile::reset();
        view.replace_document("新しい\n文書".into(), cx);
        compare_full(view, width, window);
        assert_eq!(profile::counters().builds, 1);
        assert_eq!(profile::counters().rebuilt, 2);
    })
    .unwrap();
}
