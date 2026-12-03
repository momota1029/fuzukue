use sudare_math::*;

fn host_texts(b: &BoxNode, out: &mut Vec<(String, TextStyle, f64, f64)>) {
    for p in &b.primitives {
        if let Primitive::HostText {
            text,
            style,
            x,
            width,
            ..
        } = p
        {
            out.push((text.clone(), *style, *x, *width));
        }
    }
    for c in &b.children {
        host_texts(c, out);
    }
}

#[test]
fn non_bundled_text_uses_fallback_measure_and_keeps_source_ranges() {
    let src = r"\text{ab漢字}";
    let n = parse(src).unwrap();
    let b = layout(&n, true).unwrap();
    let mut found = vec![];
    host_texts(&b, &mut found);
    assert_eq!(found, [("ab漢字".into(), TextStyle::Roman, 0., 3.)]);
    // Each character still owns its UTF-8 source range.
    let at = src.find('漢').unwrap();
    let leaf = |start: usize| {
        fn find(b: &BoxNode, s: usize) -> Option<SourceRange> {
            if b.children.is_empty() && b.span.start == s {
                return Some(b.span);
            }
            b.children.iter().find_map(|c| find(c, s))
        }
        find(&b, start).unwrap()
    };
    assert_eq!(leaf(at), SourceRange::new(at, at + 3));
    assert_eq!(leaf(at + 3), SourceRange::new(at + 3, at + 6));
}

#[test]
fn bundled_text_is_unchanged_and_has_no_host_text() {
    let b = layout(&parse(r"\text{abc}").unwrap(), true).unwrap();
    let mut found = vec![];
    host_texts(&b, &mut found);
    assert!(found.is_empty());
}

#[test]
fn host_measure_and_style_are_used() {
    struct Wide;
    impl MeasureText for Wide {
        fn measure(&self, _: &str, style: TextStyle) -> TextMetrics {
            TextMetrics {
                width: if style == TextStyle::Bold { 3. } else { 2. },
                ascent: 1.,
                descent: 0.25,
            }
        }
    }
    let plain = layout_with(&parse(r"\text{あ}").unwrap(), true, &Wide).unwrap();
    assert!((plain.width - 2.).abs() < 1e-9);
    assert!((plain.descent - 0.25).abs() < 1e-9);
    let bold = layout_with(&parse(r"{\bf\text{あ}}").unwrap(), true, &Wide).unwrap();
    let mut found = vec![];
    host_texts(&bold, &mut found);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1, TextStyle::Bold);
    assert!((found[0].3 - 3.).abs() < 1e-9);
    let script = layout_with(&parse(r"x^{\text{あ}}").unwrap(), true, &Wide).unwrap();
    let mut found = vec![];
    host_texts(&script, &mut found);
    assert_eq!(found.len(), 1);
    assert!((found[0].3 - 1.4).abs() < 1e-9);
}

#[test]
fn halfwidth_and_wide_fallback_widths() {
    let m = FallbackMeasure;
    assert_eq!(m.measure("ｱ", TextStyle::Roman).width, 0.5);
    assert_eq!(m.measure("あ", TextStyle::Roman).width, 1.);
    assert_eq!(m.measure("é漢", TextStyle::Bold).width, 1.5);
}

#[test]
fn shaped_positions_define_selection_rectangles_and_caret_edges() {
    struct Shaped;
    impl MeasureText for Shaped {
        fn measure(&self, _: &str, _: TextStyle) -> TextMetrics {
            unreachable!("the host shapes the entire run")
        }

        fn measure_run(
            &self,
            text: &str,
            style: TextStyle,
            size: f64,
            starts: &mut [(usize, f64)],
        ) -> TextMetrics {
            assert_eq!((text, style, size), ("A日本", TextStyle::Roman, 0.7));
            assert_eq!(starts, &[(0, 0.), (1, 0.), (4, 0.)]);
            starts[1].1 = 0.4;
            starts[2].1 = 1.3;
            TextMetrics {
                width: 1.9,
                ascent: 0.7,
                descent: 0.2,
            }
        }
    }

    for command in ["text", "mbox", "textrm"] {
        let src = format!(r"x^{{\{command}{{A日本}}}}");
        let root = layout_with(&parse(&src).unwrap(), false, &Shaped).unwrap();
        let mut found = vec![];
        host_texts(&root, &mut found);
        let [(_, _, x, width)] = found.as_slice() else {
            panic!("expected one shaped run");
        };
        assert_eq!(*width, 1.9);
        let at = src.find('日').unwrap();
        for (start, leading, trailing) in [(at, 0.4, 1.3), (at + 3, 1.3, 1.9)] {
            let selection = Selection::hit(&root, x + (leading + trailing) / 2., -0.5).unwrap();
            assert_eq!(
                selection.range(&root),
                Some(SourceRange::new(start, start + 3))
            );
            let [rect]: [Rect; 1] = selection.rectangles(&root).try_into().unwrap();
            assert!((rect.x - (x + leading)).abs() < 1e-9);
            assert!((rect.x + rect.width - (x + trailing)).abs() < 1e-9);
            assert!((rect.height - 0.9).abs() < 1e-9);
        }
    }
}
