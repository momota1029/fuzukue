use sudare_core::{Affinity, EditBuffer, SourceEdit, SourcePoint, SourceRange};

#[test]
fn unicode_edit_undo_redo_replay_survives_grapheme_and_delimiter_changes() {
    let source = "🇯🇵e\u{301}\r\n$\\alpha$";
    let mut mirror = source.to_owned();
    let mut model = EditBuffer::new(mirror.clone());
    let edits = [
        (SourceRange::new(9, 11), "", "🇯🇵e\r\n$\\alpha$"),
        (SourceRange::new(9, 11), "\u{200d}🦊", "🇯🇵e\u{200d}🦊$\\alpha$"),
        (SourceRange::new(16, 17), r"\(", "🇯🇵e\u{200d}🦊\\(\\alpha$"),
    ];
    for (range, replacement, expected) in edits {
        let event = model.apply(SourceEdit { range, replacement: replacement.into() })
            .unwrap().unwrap();
        event.apply_to(&mut mirror).unwrap();
        assert_eq!(model.source(), expected);
        assert_eq!(mirror, expected);
    }
    let final_source = mirror.clone();
    for _ in 0..3 {
        model.undo().unwrap().apply_to(&mut mirror).unwrap();
        assert_eq!(model.source(), mirror);
    }
    assert_eq!(mirror, source);
    assert!(model.undo().is_none());
    for _ in 0..3 {
        model.redo().unwrap().apply_to(&mut mirror).unwrap();
        assert_eq!(model.source(), mirror);
    }
    assert_eq!(mirror, final_source);
    assert!(model.redo().is_none());
}

#[test]
fn cursor_moves_across_regional_indicators_crlf_and_joined_emoji() {
    let clusters = ["🇯🇵", "🇺", "\r\n", "e\u{301}", "👩🏽‍🔬", "$"];
    let source = clusters.concat();
    let mut point = SourcePoint::new(0, Affinity::After);
    let mut offset = 0;
    for cluster in clusters {
        let next = point.next_grapheme(&source).unwrap();
        offset += cluster.len();
        assert_eq!(next, SourcePoint::new(offset, Affinity::Before));
        assert_eq!(next.previous_grapheme(&source).unwrap(), point);
        point = SourcePoint::new(offset, Affinity::After);
    }
    assert_eq!(point.next_grapheme(&source).unwrap(), point);
    for cluster in clusters.into_iter().rev() {
        offset -= cluster.len();
        point = point.previous_grapheme(&source).unwrap();
        assert_eq!(point, SourcePoint::new(offset, Affinity::After));
    }
    assert_eq!(point.previous_grapheme(&source).unwrap(), point);
}
