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
fn one_build_per_change_including_navigation_and_ime_before_paint(cx: &mut TestAppContext) {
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
            assert_eq!(profile::counters().builds, 6);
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
                    .flat_map(|r| &r.fragments)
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
