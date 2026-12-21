use super::*;

const LEMMA:&str="---\nid: step\nkind: lemma\nstatus: 'verified'  # after review\ntitle: A\nrequires: [base]\nlean: [Paper.step]\nsource: 'file:1'\n---\n\n## Statement\nA  B\n## Proof\nC\n## Shortcuts\nnone\n## Notes\ncomments\n";
const BASE: &str = "---\nid: base\nkind: definition\nstatus: stated\n---\n## Statement\nB\n";
const PROSE:&str="---\nid: example\nkind: explanation\nrole: transition\nexplains: [step]\nanchors: {step: f8ef5f9c}\n---\nExplanation\n";
const ORDER:&str="sections:\n- title: Main\n  items: [{card: step, proof: later}, {subsection: Tools}, base, example]\nappendix: [{section: Proofs}, {proof_of: step}]\n";

fn deck() -> Map<String, Card> {
    [LEMMA, BASE, PROSE]
        .iter()
        .map(|text| {
            let c = Card::parse(text).unwrap();
            (c.meta.id.clone(), c)
        })
        .collect()
}

#[test]
fn preview_keeps_original_bytes_and_is_idempotent() {
    let src = format!("\u{feff}{}", LEMMA.replace('\n', "\r\n"));
    let candidate = src.replace("A  B", "A ⇒ B");
    let preview = review(&src, &candidate).unwrap();
    assert_eq!(preview.text, candidate.replace("'verified'", "'drafted'"));
    assert_eq!(review(&src, &preview.text).unwrap().text, preview.text);
    let removed = src.replace("## Proof\r\nC\r\n", "");
    assert_eq!(
        review(&src, &removed).unwrap().text,
        removed.replace("'verified'", "'stated'")
    );
    for change in [
        src.replace("A  B", "A\u{3000}B"),
        src.replace("comments", "別のメモ"),
        src.replace("none", "案"),
    ] {
        assert_eq!(review(&src, &change).unwrap().text, change);
    }
    assert_eq!(
        Card::parse(&src).unwrap().fingerprint.as_deref(),
        Some("f8ef5f9c")
    );
    assert_eq!(
        review(PROSE, &PROSE.replace("Explanation", "説明"))
            .unwrap()
            .card
            .meta
            .anchors["step"],
        "f8ef5f9c"
    );
}

#[test]
fn immutable_metadata_and_nonempty_facts() {
    for (from, to) in [
        ("verified", "lean"),
        ("file:1", "file:2"),
        ("id: step", "id: renamed"),
        ("lemma", "theorem"),
        ("Paper.step", "Paper.other"),
        ("base", "missing"),
        ("A  B", ""),
        ("comments", "## Statement\nother"),
    ] {
        assert!(review(LEMMA, &LEMMA.replace(from, to)).is_err(), "{from}");
    }
    assert!(review(PROSE, &PROSE.replace("f8ef5f9c", "aaaaaaaa")).is_err());
    assert!(review(PROSE, &PROSE.replace("Explanation", " ")).is_err());
}

#[test]
fn later_proof_uses_its_actual_order_and_keeps_stale_anchors() {
    let mut cards = deck();
    let rows = analyze(&cards, Some(ORDER), None).unwrap();
    assert_eq!(rows[0].proof_position, Some(4));
    assert_eq!(rows[0].explained_by, ["example"]);
    assert_eq!(rows[1].used_by, ["step"]);
    assert!(rows.iter().all(|e| e.warnings.is_empty()));
    let changed = review(LEMMA, &LEMMA.replace("A  B", "new")).unwrap();
    cards.insert("step".into(), changed.card);
    let rows = analyze(
        &cards,
        Some("sections: [{title: T, items: [step, base, example]}]"),
        None,
    )
    .unwrap();
    assert_eq!(rows[0].warnings, ["FORWARD base"]);
    assert_eq!(rows[2].warnings, ["STALE step"]);
    for bad in [
        "[step, step]",
        "[gone]",
        "[{card: step, proof: later}]",
        "[{proof_of: step}]",
        "[{proof_of: step}, {card: step, proof: later}]",
    ] {
        assert!(analyze(
            &cards,
            Some(&format!("sections: [{{title: T, items: {bad}}}]")),
            None
        )
        .is_err());
    }
    cards
        .get_mut("base")
        .unwrap()
        .meta
        .requires
        .push("step".into());
    assert!(analyze(&cards, None, None).is_err());
    cards.remove("base");
    assert!(analyze(&cards, None, None).is_err());
}
