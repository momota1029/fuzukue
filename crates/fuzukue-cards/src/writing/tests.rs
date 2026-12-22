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

fn sources() -> Map<String, String> {
    [("lemma.md", LEMMA), ("base.md", BASE), ("prose.md", PROSE)]
        .into_iter()
        .map(|(path, text)| (path.to_owned(), text.to_owned()))
        .collect()
}

#[test]
fn reading_ranges_are_original_markdown_and_follow_deferred_proofs() -> Result<()> {
    let mut src = sources();
    src.insert(
        "lemma.md".into(),
        format!(
            "\u{feff}{}",
            LEMMA.replace("A  B", "仮定  B").replace('\n', "\r\n")
        ),
    );
    src.insert(
        "unplaced.md".into(),
        BASE.replace("base", "unplaced")
            .replace("\nB\n", "\nPrivate\n"),
    );
    let layout = format!("title: 証明の読順\n{ORDER}");
    let assembled = manuscript(&src, &layout, Some("language = 'ja'\n"), None, None)?;
    let index = &assembled.index;
    assert_eq!(index["printed"], 3);
    let cards = index["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 4);
    assert_eq!(cards[0]["proof_position"], 4);
    assert_eq!(cards[0]["lean"][0], "Paper.step");
    assert_eq!(cards[3]["printed"], false);
    let tex = &assembled.tex;
    assert!(tex.contains(r"\title{証明の読順}"));
    assert!(tex.contains(r"\newtheorem{lemma}[theorem]{補題}"));
    assert!(tex.contains(r"\newtheorem{theorem}{定理}[section]"));
    assert!(!tex.contains("Private") && !tex.contains("comments") && !tex.contains("none"));
    assert_eq!(tex.matches(r"\appendix").count(), 1);
    assert!(!tex.contains(r"\section*{付録}"));
    assert!(tex.find("仮定").unwrap() < tex.find("Explanation").unwrap());
    assert!(tex.find(r"\section{Proofs}").unwrap() < tex.find(r"\begin{proof}").unwrap());
    let parts = index["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 4);
    assert_eq!(parts[3]["proof_of"], "step");
    for (part, text) in parts.iter().zip(["仮定  B", "B", "Explanation", "C"]) {
        let md = &src[part["path"].as_str().unwrap()];
        let start = part["start"].as_u64().unwrap() as usize;
        let end = part["end"].as_u64().unwrap() as usize;
        assert_eq!(text, &md[start..end]);
        assert_eq!(
            part["line"],
            md[..start].bytes().filter(|b| *b == b'\n').count() + 1
        );
    }
    Ok(())
}

#[test]
fn author_and_reference_proofs_remain_distinct() -> Result<()> {
    let mut src = sources();
    src.insert(
        "author.md".into(),
        PROSE
            .replace("example", "author")
            .replace("transition", "proof")
            .replace("Explanation", "Author proof"),
    );
    let render = |mode| {
        manuscript(&src,
            &format!("sections: [{{title: Main, items: [base, {{card: step, proof: {mode}}}, author]}}]\n"),
            Some("language='en'\nabstract_card='example'\nappendix_title='Extra proofs'\n"),
            Some("\\input{macros.tex}\n\\title{Custom}"), Some("\\newcommand{\\unit}{1}"))
    };
    let author = render("author")?;
    assert_eq!(author.tex.matches("Author proof").count(), 1);
    assert!(!author.tex.contains("\nC\n"));
    assert!(author.tex.contains(r"\begin{abstract}"));
    assert_eq!(author.tex.matches(r"\title{").count(), 1);
    assert_eq!(author.tex.matches(r"\newcommand{\unit}").count(), 1);
    assert!(!author.tex.contains(r"\input"));
    let original = render("fact")?;
    assert!(original.tex.contains("\nC\n") && !original.tex.contains("Author proof"));
    assert!(!render("omit")?.tex.contains(r"\begin{proof}"));
    let appendix = render("appendix")?;
    assert!(
        appendix.tex.find("Extra proofs").unwrap() < appendix.tex.find("Author proof").unwrap()
    );
    assert_eq!(appendix.index["parts"][3]["id"], "author");
    assert_eq!(appendix.index["parts"][3]["proof_of"], "step");
    assert!(render("later").is_err());
    Ok(())
}

#[test]
fn refuse_ambiguous_or_invalid_reading_orders() {
    let mut src = sources();
    for bad in [
        "",
        "sections: []",
        "sections: [{title: Main, items: [base, base]}]",
        "sections: [{title: A, items: [{card: example, proof: later}, {proof_of: example}]}]",
        "sections: [{title: B, items: [{card: base, proof: appendix}]}]",
        "sections: [{title: Main, label: 'a}{b', items: [base]}]",
    ] {
        assert!(manuscript(&src, bad, None, None, None).is_err(), "{bad}");
    }
    assert!(manuscript(&src, ORDER, None, None, Some(r"\end{document}")).is_err());
    src.insert(
        "base.md".into(),
        BASE.replace("kind: definition", "kind: definition\nlabel: step"),
    );
    assert!(manuscript(&src, ORDER, None, None, None).is_err());
}

#[test]
fn private_notes_alone_cannot_stand_in_for_the_printed_text() {
    let mut src = sources();
    for heading in ["Notes", "Shortcuts"] {
        src.insert(
            "prose.md".into(),
            PROSE.replace("Explanation", &format!(" \r\n## {heading}\r\nprivate")),
        );
        let err = manuscript(&src, ORDER, None, None, None).err().unwrap();
        assert!(err.to_string().contains("example"));
    }
}

#[test]
fn steps_follow_only_printed_prose_and_math_stays_literal() -> Result<()> {
    let mut src = sources();
    let fact = LEMMA
        .replace("A  B", r"base から $base$ を得る。\cite{base}")
        .replace(
            "\nC\n",
            r"
(1) $f(2)$, \(f(1)\), \verb|(1)|. % (2)
(2) \begin{align}
(1) &= f(1) \\
(2) &= f(2)
\end{align}
",
        )
        .replace("comments", "作業記録 (2)");
    src.insert("lemma.md".into(), fact.clone());
    src.insert(
        "prose.md".into(),
        PROSE.replace("Explanation", "説明。\n## Notes\nstep proof (2)"),
    );
    let output = manuscript(&src, ORDER, None, None, None)?;
    assert!(output
        .tex
        .contains(r"\ref{card:base} から $base$ を得る。\cite{base}"));
    assert!(!output.tex.contains("Step") && !output.tex.contains("## Notes"));
    assert!(output.tex.contains("\\begin{proof}"));
    assert!(output.tex.contains("\n$f(2)$"));
    assert!(output.tex.contains("\n\n\\begin{align}\n(1) &= f(1)"));
    assert!(output.tex.contains(r"\verb|(1)|. % (2)"));
    for reference in ["stepの証明 (2)", "step proof (1)"] {
        src.insert("prose.md".into(), PROSE.replace("Explanation", reference));
        let output = manuscript(&src, ORDER, None, None, None)?;
        assert!(output.tex.contains(if reference.contains("証明") {
            r"\ref{card:step}の証明のStep 2"
        } else {
            r"\ref{card:step} proof Step 1"
        }));
        assert!(output.tex.contains(r"\emph{Step 1.} $f(2)$"));
        assert!(output.tex.contains(r"\emph{Step 2.} \begin{align}"));
        assert_eq!(output.boundaries.len(), 8);
        let (a, b) = (output.boundaries[6], output.boundaries[7]);
        assert!(output.tex[a..b].starts_with(r"\begin{proof}"));
        assert!(output.tex[a..b].trim_end().ends_with(r"\end{proof}"));
    }
    src.insert("prose.md".into(), PROSE.into());
    src.insert(
        "lemma.md".into(),
        fact.replace("(2) \\begin", "(2) (1) より \\begin"),
    );
    let output = manuscript(&src, ORDER, None, None, None)?;
    assert!(output.tex.contains(r"\emph{Step 2.} Step 1 より"));
    Ok(())
}

#[test]
fn labelled_displays_advance_in_printed_order_and_respect_manual_tags() -> Result<()> {
    let mut src = sources();
    src.insert(
        "lemma.md".into(),
        LEMMA
            .replace(
                "A  B",
                r"
% \[c\label{ignored}\]
\verb|\[z\label{skip}\]|
\[a \label{eq:a}\]
\[b \tag{P}\label{eq:b}\]
\[c \label{eq:c}\tag*{Q}\]
\[ d % \tag{X}
\label{eq:d}\]
\begin{equation}\label{regular}1\end{equation}
",
            )
            .replace("\nC\n", "\n\\[y \\label{eq:y}\\]\n"),
    );
    src.insert(
        "prose.md".into(),
        PROSE.replace("Explanation", r"\[x \label{eq:x}\]"),
    );
    let layout = ORDER.replace(", example]", "]\n- title: Another\n  items: [example]");
    let output = manuscript(&src, &layout, None, None, None)?;
    for expected in [
        r"\tag{1.1}\label{eq:a}",
        r"\tag{1.2}\label{eq:d}",
        r"\tag{2.1}\label{eq:x}",
        r"\tag{A.1}\label{eq:y}",
        r"\tag{P}\label{eq:b}",
        r"\label{eq:c}\tag*{Q}",
        r"\begin{equation}\label{regular}",
        r"\verb|\[z\label{skip}\]|",
    ] {
        assert!(output.tex.contains(expected), "{expected}");
    }
    assert_eq!(output.index["parts"][3]["excerpt"], r"\[y \label{eq:y}\]");
    Ok(())
}
