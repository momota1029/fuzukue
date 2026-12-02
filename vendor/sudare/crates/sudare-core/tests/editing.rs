use proptest::prelude::*;
use sudare_core::{EditBuffer, EditError, Snapshot, SourceEdit, SourceRange};

fn edit(start: usize, end: usize, replacement: &str) -> SourceEdit {
    SourceEdit {
        range: SourceRange::new(start, end),
        replacement: replacement.into(),
    }
}

#[test]
fn events_replay_in_pre_edit_coordinates_including_undo_and_redo() {
    let initial = "A\r\n字🦊$x$\r\n";
    let mut host = initial.to_owned();
    let mut editor = EditBuffer::new(host.clone());
    let operations = [edit(3, 3, "追加"), edit(9, 12, ""), edit(9, 13, "👩‍🔬\r\n")];
    for event in &operations {
        let returned = editor.apply(event.clone()).unwrap().unwrap();
        assert_eq!(&returned, event);
        returned.apply_to(&mut host).unwrap();
        assert_eq!(host, editor.source());
    }
    for _ in &operations {
        editor.undo().unwrap().apply_to(&mut host).unwrap();
        assert_eq!(host, editor.source());
    }
    assert_eq!(host, initial);
    for event in operations {
        let returned = editor.redo().unwrap();
        assert_eq!(returned, event);
        returned.apply_to(&mut host).unwrap();
        assert_eq!(host, editor.source());
    }
}

#[test]
fn failed_and_unchanged_edits_preserve_source_syntax_and_history() {
    let mut host = "字".to_owned();
    let mut model = EditBuffer::new(host.clone());
    model.apply(edit(3, 3, "b")).unwrap();
    model.undo().unwrap();
    let before = model.snapshot().clone();
    for (event, expected) in [
        (edit(1, 3, ""), EditError::InvalidCharBoundary),
        (edit(3, 1, ""), EditError::InvalidRange),
        (edit(0, 4, ""), EditError::InvalidRange),
    ] {
        assert_eq!(event.apply_to(&mut host), Err(expected));
        assert_eq!(model.apply(event), Err(expected));
        assert_eq!(model.snapshot(), &before);
        assert_eq!(host, model.source());
    }
    assert_eq!(model.apply(edit(0, 3, "字")), Ok(None));
    assert_eq!(model.apply(edit(3, 3, "")), Ok(None));
    assert_eq!(model.redo(), Some(edit(3, 3, "b")));
    model.undo();
    model.apply(edit(3, 3, "c")).unwrap();
    assert_eq!(model.redo(), None);
    model.replace_document("🦊".into());
    assert_eq!(model.source(), "🦊");
    assert_eq!(model.undo(), None);
    assert_eq!(model.redo(), None);
}

#[test]
fn revisions_track_effective_edits_and_document_replacements() {
    let source = r"\newcommand{\sq}[1]{#1^2}$\sq{x}$";
    let mut model = EditBuffer::new(source.into());
    let initial = model.snapshot().clone();
    let rev0 = initial.revision();
    let exponent = source.find('2').unwrap();
    let change = edit(exponent, exponent + 1, "3");
    model.apply(change.clone()).unwrap().unwrap();
    let rev1 = model.snapshot().revision();
    assert!(rev1 > rev0);
    let token = model.snapshot().expansions()[0].tokens.last().unwrap();
    assert_eq!(token.origin.slice(model.source()), Some("3"));
    assert_eq!(model.apply(change), Ok(None));
    assert_eq!(model.snapshot().revision(), rev1);

    model.undo().unwrap();
    let rev2 = model.snapshot().revision();
    assert!(rev2 > rev1);
    assert_eq!(model.snapshot().expansions(), initial.expansions());
    model.redo().unwrap();
    let rev3 = model.snapshot().revision();
    assert!(rev3 > rev2);
    model.replace_document(source.into());
    assert!(model.snapshot().revision() > rev3);
    assert_eq!(model.snapshot().expansions(), initial.expansions());
    assert_eq!(model.undo(), None);
}

proptest! {
    #[test]
    fn repeated_valid_edits_replay_preserve_other_bytes_and_reparse(
        initial in any::<String>(),
        changes in prop::collection::vec(
            (any::<usize>(), any::<usize>(), any::<String>()),
            0..32,
        )
    ) {
        let mut host = initial.clone();
        let mut model = EditBuffer::new(initial.clone());
        let mut undo_count = 0;
        for (a, b, replacement) in changes {
            let boundaries: Vec<_> = host.char_indices().map(|(index, _)| index)
                .chain([host.len()]).collect();
            let a = boundaries[a % boundaries.len()];
            let b = boundaries[b % boundaries.len()];
            let (start, end) = (a.min(b), a.max(b));
            let prefix = host[..start].to_owned();
            let suffix = host[end..].to_owned();
            let change = edit(start, end, &replacement);
            if let Some(event) = model.apply(change.clone()).unwrap() {
                prop_assert_eq!(event, change.clone());
                change.apply_to(&mut host).unwrap();
                undo_count += 1;
            }
            prop_assert_eq!(model.source(), host.as_str());
            prop_assert_eq!(&host[..start], prefix);
            prop_assert_eq!(&host[start + replacement.len()..], suffix);
            let fresh = Snapshot::parse(host.clone());
            let current = model.snapshot();
            prop_assert_eq!(current.tokens(), fresh.tokens());
            prop_assert_eq!(current.nodes(), fresh.nodes());
            prop_assert_eq!(current.diagnostics(), fresh.diagnostics());
            prop_assert_eq!(current.expansions(), fresh.expansions());
        }
        let final_source = host.clone();
        for _ in 0..undo_count {
            model.undo().unwrap().apply_to(&mut host).unwrap();
            prop_assert_eq!(model.source(), host.as_str());
        }
        prop_assert_eq!(&host, &initial);
        for _ in 0..undo_count {
            model.redo().unwrap().apply_to(&mut host).unwrap();
            prop_assert_eq!(model.source(), host.as_str());
        }
        prop_assert_eq!(host, final_source);
    }
}
