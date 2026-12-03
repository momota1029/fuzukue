use sudare_core::{EditBuffer, MathEditor, MathMotion::*, Snapshot, SourceRange};
use sudare_math::{layout, parse, parse_range, source_caret_rect, source_selection_rects};

fn span(start: usize, end: usize) -> SourceRange {
    SourceRange::new(start, end)
}

#[test]
fn navigates_fraction_slots_and_groups_in_document_coordinates() {
    let source = r"前 $\frac{a+b}{c}+{d}$ 後";
    let snapshot = Snapshot::parse(source.into());
    let start = source.find('$').unwrap() + 1;
    let end = source.rfind('$').unwrap();
    let root = parse_range(&snapshot, span(start, end)).unwrap();
    let editor = MathEditor::new(source, &root).unwrap();
    let numerator = source.find("a+b").unwrap();
    let denominator = source.find("{c}").unwrap() + 1;
    let group = source.find('d').unwrap();

    assert_eq!(editor.move_caret(start, NextSlot), Some(numerator));
    assert_eq!(editor.move_caret(numerator, NextSlot), Some(denominator));
    assert_eq!(
        editor.move_caret(denominator, PreviousSlot),
        Some(numerator)
    );
    assert_eq!(editor.move_caret(denominator, NextSlot), Some(group));
    assert_eq!(
        editor.move_caret(numerator + 1, Down),
        Some(denominator + 1)
    );
    assert_eq!(editor.move_caret(denominator + 1, Up), Some(numerator + 1));
    assert_eq!(editor.move_caret(numerator, Right), Some(numerator + 1));
    assert_eq!(editor.move_caret(numerator + 1, Left), Some(numerator));
    assert_eq!(editor.move_caret(end, Right), None);
    assert_eq!(editor.move_caret(1, NextSlot), None);
}

#[test]
fn scripts_follow_source_order_for_tab_and_visual_order_for_arrows() {
    let source = "x_{ab}^{cd}+y^2";
    let root = parse(source).unwrap();
    let editor = MathEditor::new(source, &root).unwrap();
    let sub = source.find("ab").unwrap();
    let sup = source.find("cd").unwrap();

    assert_eq!(editor.move_caret(0, NextSlot), Some(sub));
    assert_eq!(editor.move_caret(sub, NextSlot), Some(sup));
    assert_eq!(editor.move_caret(sup, PreviousSlot), Some(sub));
    assert_eq!(editor.move_caret(sub + 1, Up), Some(sup + 1));
    assert_eq!(editor.move_caret(sup + 1, Down), Some(sub + 1));
    assert_eq!(editor.move_caret(0, Up), Some(sup));
    assert_eq!(editor.move_caret(0, Down), Some(sub));
    assert_eq!(
        editor.move_caret(source.find('y').unwrap(), Up),
        source.find('2')
    );

    let contents = span(sub, sub + 2);
    assert_eq!(editor.expand_selection(span(sub, sub + 1)), Some(contents));
    assert_eq!(editor.expand_selection(contents), Some(span(0, sup + 3)));
}

#[test]
fn matrix_navigation_uses_row_columns_and_keeps_empty_cells() {
    let source = r"\begin{matrix}a&\\c&d\end{matrix}";
    let root = parse(source).unwrap();
    let editor = MathEditor::new(source, &root).unwrap();
    let first = source.find("a&").unwrap();
    let empty = first + 2;
    let next = source.find("c&").unwrap();
    let last = next + 2;

    assert_eq!(editor.move_caret(first, NextSlot), Some(empty));
    assert_eq!(editor.move_caret(empty, NextSlot), Some(next));
    assert_eq!(editor.move_caret(next, NextSlot), Some(last));
    assert_eq!(editor.move_caret(first, Down), Some(next));
    assert_eq!(editor.move_caret(empty, Down), Some(last));
    assert_eq!(editor.move_caret(last, Up), Some(empty));
}

#[test]
fn expanding_and_editing_preserves_every_byte_outside_the_selection() {
    let source = "前 $\\frac{\\text{é猫}+b}{c}$ % 後\n";
    let mut buffer = EditBuffer::new(source.into());
    let body = span(source.find('$').unwrap() + 1, source.rfind('$').unwrap());
    let root = parse_range(buffer.snapshot(), body).unwrap();
    let editor = MathEditor::new(source, &root).unwrap();
    let utf8 = source.find('猫').unwrap();

    assert_eq!(
        root.leaves()
            .iter()
            .map(|r| r.slice(source).unwrap())
            .collect::<String>(),
        body.slice(source).unwrap()
    );
    assert_eq!(editor.expand_selection(span(utf8 + 1, utf8 + 1)), None);
    assert_eq!(editor.expand_selection(span(0, utf8)), None);

    let part = span(source.find(r"\text").unwrap(), source.find("}{c}").unwrap());
    let mut selection = span(utf8, utf8);
    while selection != part {
        selection = editor.expand_selection(selection).unwrap();
    }
    assert_eq!(editor.expand_selection(part), Some(body));
    for replacement in ["", "δ"] {
        let edit = editor.replace_selection(part, replacement.into()).unwrap();
        buffer.apply(edit).unwrap();
        assert_eq!(
            buffer.source(),
            format!(
                "{}{}{}",
                &source[..part.start],
                replacement,
                &source[part.end..]
            )
        );
        let end = buffer.source().rfind('$').unwrap();
        assert!(parse_range(buffer.snapshot(), span(body.start, end)).is_ok());
        assert!(buffer.undo().is_some());
        assert_eq!(buffer.source(), source);
        assert!(buffer.redo().is_some());
        assert!(buffer.undo().is_some());
    }
}

#[test]
fn preview_maps_numerator_and_denominator_to_distinct_geometry() {
    let source = r"\frac{abc}{d}";
    let root = layout(&parse(source).unwrap(), false).unwrap();
    let numerator = source.find("abc").unwrap();
    let denominator = source.find("{d}").unwrap() + 1;
    let above = source_caret_rect(&root, source, numerator).unwrap();
    let below = source_caret_rect(&root, source, denominator).unwrap();
    assert!(above.y < below.y);
    let selected = source_selection_rects(&root, span(numerator, numerator + 3));
    assert_eq!(selected.len(), 1);
    assert!(selected[0].y < below.y);
    assert!(selected[0].width > 0.);
    assert!(source_selection_rects(&root, span(numerator, numerator)).is_empty());
}

#[test]
fn preview_places_the_caret_in_an_empty_numerator_and_cell() {
    let source = r"\frac{}{d}";
    let root = layout(&parse(source).unwrap(), false).unwrap();
    let empty = source.find("{}").unwrap() + 1;
    let filled = source.find("{d}").unwrap() + 1;
    let empty_caret = source_caret_rect(&root, source, empty).unwrap();
    assert!(empty_caret.height > 0.);
    assert!(empty_caret.y < source_caret_rect(&root, source, filled).unwrap().y);

    let source = r"\begin{matrix}a&\\c&d\end{matrix}";
    let root = layout(&parse(source).unwrap(), false).unwrap();
    let left = source.find("a&").unwrap();
    let right = left + 2;
    let empty_caret = source_caret_rect(&root, source, right).unwrap();
    assert!(empty_caret.height > 0.);
    assert!(empty_caret.x > source_caret_rect(&root, source, left).unwrap().x);
}
