use sudare_core::{DiagnosticKind, EditBuffer, NodeKind, Snapshot, SourceEdit, SourceRange};

const PARAGRAPH: &str = "日本語 e\u{301} と数式 $x^2+y_1$ と \\textbf{本文} Z.\r\n\r\n";

fn edit(start: usize, end: usize, replacement: &str) -> SourceEdit {
    SourceEdit {
        range: SourceRange::new(start, end),
        replacement: replacement.to_owned(),
    }
}

fn replace(snapshot: &mut Snapshot, needle: &str, replacement: &str) {
    let at = snapshot.source().find(needle).unwrap();
    snapshot.apply_edit(&edit(at, at + needle.len(), replacement)).unwrap();
    assert_full(snapshot);
}

fn assert_full(snapshot: &Snapshot) {
    assert_parses_as(snapshot, snapshot.source());
}

fn assert_parses_as(snapshot: &Snapshot, expected: &str) {
    assert_eq!(snapshot.source(), expected);
    let full = Snapshot::parse(expected.to_owned());
    assert_eq!(snapshot.tokens(), full.tokens(), "tokens");
    assert_eq!(snapshot.nodes(), full.nodes(), "nodes");
    assert_eq!(snapshot.diagnostics(), full.diagnostics(), "diagnostics");
    assert_eq!(snapshot.expansions(), full.expansions(), "expansions and origins");
}

#[test]
fn local_edit_reuses_distant_nodes_and_preserves_macro_origins() {
    let before = "\\newcommand{\\twice}[1]{#1+#1}\n";
    let middle = PARAGRAPH.repeat(120);
    let after = "\\newcommand{\\id}[1]{#1}\n$\\twice{日本}+\\id{z}$";
    let mut snapshot = Snapshot::parse(format!("{before}{middle}{after}"));
    let prefix = snapshot.nodes().iter().find(|node| matches!(node.kind, NodeKind::Math(_))).unwrap();
    let prefix_children = prefix.children.as_ptr();
    let suffix_children = snapshot.nodes().last().unwrap().children.as_ptr();
    let byte = before.len() + PARAGRAPH.len() * 60 + PARAGRAPH.find('Z').unwrap();
    snapshot.apply_edit(&edit(byte, byte + 1, "長い🦀")).unwrap();
    assert_full(&snapshot);
    let prefix = snapshot.nodes().iter().find(|node| matches!(node.kind, NodeKind::Math(_))).unwrap();
    assert_eq!(prefix.children.as_ptr(), prefix_children);
    assert_eq!(snapshot.nodes().last().unwrap().children.as_ptr(), suffix_children);

    // Restart in the shifted suffix and use definitions on both sides of the first edit.
    replace(&mut snapshot, "\\id{z}", "\\id{界}");
}

#[test]
fn boundaries_and_recovery_match_full_parse() {
    let padding = PARAGRAPH.repeat(30);
    let spaces = " \r\n".repeat(180);
    let cases = [
        ("\\foo% comment\r\n", "[x]", "{x}"),
        ("\\textbf% comment\r\n", "x", "{x}"),
        ("plain {", "x}", "x"),
        ("$x", "$", ""),
        ("$x$", "$", " "),
        ("\\foo", " ", "bar"),
        ("# ", "x", "2"),
        ("one\r", "x", "\n"),
        ("\\\r", "x", "\n"),
        ("\\begin", " {verbatim}\n%$\n\\end{verbatim}", "{other}\n$z$\n\\end{other}"),
        ("\\verb|x", "|", "!"),
        ("\\newcommand{\\m}[1]{", "#1}", "#2}"),
        ("\\unknown[{x}", "]", ""),
        ("\\section* [{x}]", "{title}", "{題}"),
        ("^", "x", "^"),
    ];
    for (lead, old, new) in cases {
        let mut snapshot = Snapshot::parse(format!("{padding}{lead}{old}{padding}"));
        let start = padding.len() + lead.len();
        snapshot.apply_edit(&edit(start, start + old.len(), new)).unwrap();
        assert_parses_as(&snapshot, &format!("{padding}{lead}{new}{padding}"));
        snapshot.apply_edit(&edit(start, start + new.len(), old)).unwrap();
        assert_parses_as(&snapshot, &format!("{padding}{lead}{old}{padding}"));
    }

    let lead = format!("{padding}\\unknown{spaces}");
    let mut snapshot = Snapshot::parse(format!("{lead}word{padding}"));
    snapshot.apply_edit(&edit(lead.len(), lead.len() + 4, "[option]{body}")).unwrap();
    assert_parses_as(&snapshot, &format!("{lead}[option]{{body}}{padding}"));

    let mut snapshot = Snapshot::parse(format!("}}{padding}\\begin{spaces}{{other}}\r\n{padding}"));
    replace(&mut snapshot, "{other}", "{verbatim}");
    assert_eq!(snapshot.diagnostics()[0].kind, DiagnosticKind::UnsafeSyntax);
    replace(&mut snapshot, "{verbatim}", "{other}");
    assert_ne!(snapshot.diagnostics()[0].kind, DiagnosticKind::UnsafeSyntax);
}

#[test]
fn editing_a_later_bracket_leaves_the_earlier_formula_and_following_text_intact() {
    let first = r"$v\unknown[a,b)$";
    let source =
        format!(r"先 \begin{{proof}}{first}\end{{proof}} {} $w\in(c,d)$ 終 $z$", PARAGRAPH.repeat(8));
    let mut snapshot = Snapshot::parse(source);
    for (old, new) in [("c,d)", "c,d]"), ("c,d]", "c,d)")] {
        replace(&mut snapshot, old, new);
        assert!(snapshot.diagnostics().is_empty());
        let text = snapshot.source();
        let node = snapshot.math_at(text.find(first).unwrap()).unwrap();
        assert_eq!(node.span.slice(text), Some(first));
        assert_eq!(snapshot.formula_input(text.rfind("$z$").unwrap()).unwrap().latex(), "z");
    }
}

#[test]
fn nested_math_keeps_macro_origins_and_recovers_after_a_broken_end() {
    let source = concat!(
        r"\newcommand{\R}{\mathbb{R}}\newcommand{\vpair}[1]{\langle #1\rangle}",
        r"\begin{proof}例 $x\in [0,1)$ ",
        r"\begin{equation}\vpair{q}\in\R\end{equation}\end{proof} tail $y$",
    );
    let mut snapshot = Snapshot::parse(source.into());
    for symbol in ["q", "界"] {
        assert!(snapshot.diagnostics().is_empty());
        let at = snapshot.source().find(r"\begin{equation}").unwrap();
        let node = snapshot.math_at(at + 3).unwrap();
        let spans = node.math_spans().unwrap();
        assert_eq!(spans.whole.start, at);
        assert_eq!(spans.body.slice(snapshot.source()).unwrap(), format!(r"\vpair{{{symbol}}}\in\R"));
        let input = snapshot.formula_input(at).unwrap();
        assert!(ratex_parser::parse(input.latex()).is_ok());
        let pos = input.latex().find(symbol).unwrap();
        let origin = input.source_range(SourceRange::new(pos, pos + symbol.len())).unwrap();
        assert_eq!(origin.slice(snapshot.source()), Some(symbol));
        if symbol == "q" {
            replace(&mut snapshot, "{q}", "{界}");
        }
    }
    replace(&mut snapshot, r"\end{proof}", r"\end{other}");
    assert!(snapshot.diagnostics().iter().any(|d| d.kind == DiagnosticKind::UnclosedEnvironment));
    replace(&mut snapshot, r"\end{other}", r"\end{proof}");
    assert!(snapshot.diagnostics().is_empty());
}

#[test]
fn definitions_and_budget_changes_reach_the_end_of_the_document() {
    let argument = "x ".repeat(80);
    let call = format!("$\\dup{{{argument}}}$\n");
    // Changing the first call's argument spends enough budget to affect
    // the outcome of a distant call, even though the definition is unchanged.
    let mut snapshot = Snapshot::parse(format!("\\newcommand{{\\dup}}[1]{{#1#1}}\n{}", call.repeat(350)));
    let initial_successes = snapshot.expansions().len();
    assert!(initial_successes < 350);
    let at = snapshot.source().find(&argument).unwrap() + argument.len();
    snapshot.apply_edit(&edit(at, at, &"more ".repeat(100))).unwrap();
    assert_full(&snapshot);
    assert!(snapshot.expansions().len() < initial_successes);
    replace(&mut snapshot, "#1#1", "#1");
    assert_eq!(snapshot.expansions().len(), 350);
    replace(&mut snapshot, "#1}", "#1#1}");
    assert!(snapshot.expansions().len() < 350);
}

#[test]
fn history_and_host_replacement_preserve_full_parse_equivalence() {
    let mut host = PARAGRAPH.repeat(35);
    let mut buffer = EditBuffer::new(host.clone());
    let at = PARAGRAPH.len() * 18;
    let replacement = edit(at, at + "日本語".len(), "更新🙂");
    let forward = buffer.apply(replacement.clone()).unwrap().unwrap();
    assert_eq!(forward, replacement);
    forward.apply_to(&mut host).unwrap();
    assert_parses_as(buffer.snapshot(), &host);
    buffer.undo().unwrap().apply_to(&mut host).unwrap();
    assert_parses_as(buffer.snapshot(), &host);
    buffer.redo().unwrap().apply_to(&mut host).unwrap();
    assert_parses_as(buffer.snapshot(), &host);
    let revised = format!("\\subsection{{章}}\r\n{host}");
    buffer.replace_document(revised.clone());
    assert_parses_as(buffer.snapshot(), &revised);
    assert!(buffer.undo().is_none());
    assert!(buffer.redo().is_none());
}

struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
}

#[test]
fn randomized_utf8_edit_sequences_match_full_parse() {
    const FRAGMENTS: &[&str] = &[
        "", "\r", "\n", "\r\n", "日本語", "e\u{301}", "🦀", " ", "abc", "#", "#1", "^", "^^",
        "$", "$$", "\\(", "\\)", "\\", "%x", "[", "]", "{", "}", "*", "\\q", "\\begin",
        "\\end{verbatim}", "\\unknown", "\\section*", "\\verb|β|", "\\renewcommand{\\m}[1]{#1}",
        "\\newcommand{\\n}{x}", "\\m{z}", PARAGRAPH, "🇯🇵", "👩🏽‍💻", "\u{301}",
        "\\begin% c\r\n\x0c{verbatim*}\r\n{$\r\n\\end{verbatim*}",
        "$\\renewcommand*\\m[2][0]{#2}\\m[{$}]{$} z$",
    ];
    let padding = PARAGRAPH.repeat(24);
    let comment = "% 日本語\r\n\x0c".repeat(180);
    let template = "#1".repeat(512);
    let argument = "é".repeat(1024);
    for seed in 1..=96 {
        let mut rng = Random(seed);
        let (fixture, old, new) = match seed % 4 {
            0 => (
                format!("\\begin{comment}{{other}}\r\n{{$\r\n\\end{{verbatim}}\r\n$x$"),
                "{other}",
                "{verbatim}",
            ),
            1 => (
                r"$\renewcommand{\m}[1][0]{y}\m[$] z$ tail $\m{u}$".to_owned(),
                "[$]",
                ["[{$}]", "[字]"][rng.below(2)],
            ),
            2 => (
                format!("\\newcommand{{\\sudarelarge}}[1]{{{template}}}$\\sudarelarge{{{argument}!}}$"),
                "!",
                "",
            ),
            _ => (
                "🇯🇵🇺 e\u{301}\r\n👩🏽‍💻 $x$".to_owned(),
                "\u{301}\r\n👩🏽‍💻 $",
                ["界\r\n👩‍🔬 $", "🇨🇦\ne\u{308} $"][rng.below(2)],
            ),
        };
        let prefix = format!("\\newcommand{{\\m}}[1]{{#1}}{padding}");
        let at = prefix.len() + fixture.find(old).unwrap();
        let mut host = format!("{prefix}{fixture}\n{padding}$\\m{{u}}$");
        let mut buffer = EditBuffer::new(host.clone());
        let initial = edit(at, at + old.len(), new);
        let event = buffer.apply(initial.clone()).unwrap().unwrap();
        assert_eq!(event, initial);
        event.apply_to(&mut host).unwrap();
        assert_parses_as(buffer.snapshot(), &host);

        // The expanded text is exactly 1 MiB after deleting the extra byte.
        let large_formula = (seed % 4 == 2).then(|| prefix.len() + fixture.find('$').unwrap());
        if let Some(start) = large_formula {
            let full = Snapshot::parse(host.clone());
            let input = buffer.snapshot().formula_input(start).unwrap();
            let full_input = full.formula_input(start).unwrap();
            assert_eq!(input.latex().len(), 1024 * 1024);
            assert!(input.latex() == full_input.latex(), "renderer input for seed {seed}");
            assert_eq!(input.origins(), full_input.origins());
        }

        let event = buffer.undo().unwrap();
        assert_eq!(event, edit(at, at + new.len(), old));
        event.apply_to(&mut host).unwrap();
        assert_parses_as(buffer.snapshot(), &host);
        if let Some(start) = large_formula {
            assert!(buffer.snapshot().formula_input(start).is_none());
            assert!(Snapshot::parse(host.clone()).formula_input(start).is_none());
        }

        let event = buffer.redo().unwrap();
        assert_eq!(event, initial);
        event.apply_to(&mut host).unwrap();
        assert_parses_as(buffer.snapshot(), &host);
        for step in 0..96 {
            let boundaries: Vec<_> = host.char_indices().map(|(byte, _)| byte)
                .chain(std::iter::once(host.len())).collect();
            let start = rng.below(boundaries.len());
            let width = if step % 29 == 0 {
                rng.below(boundaries.len() - start)
            } else {
                rng.below((boundaries.len() - start).min(8))
            };
            let change = edit(boundaries[start], boundaries[start + width], FRAGMENTS[rng.below(FRAGMENTS.len())]);
            let original = change.range.slice(&host).unwrap();
            let changed = original != change.replacement;
            let inverse = (changed && step % 12 == 0).then(|| {
                let start = change.range.start;
                edit(start, start + change.replacement.len(), original)
            });
            let previous_revision = buffer.snapshot().revision();
            let actual = buffer.apply(change.clone()).unwrap();
            assert_eq!(actual.as_ref(), changed.then_some(&change));
            if let Some(event) = &actual {
                event.apply_to(&mut host).unwrap();
            }

            let snapshot = buffer.snapshot();
            let full = Snapshot::parse(host.clone());
            let context = (seed, step, &change);
            assert_eq!(snapshot.source(), host, "{context:?}");
            assert_eq!(snapshot.revision() > previous_revision, changed, "{context:?}");
            assert!(snapshot.tokens() == full.tokens(), "tokens: {context:?}");
            assert!(snapshot.nodes() == full.nodes(), "nodes: {context:?}");
            assert!(snapshot.diagnostics() == full.diagnostics(), "diagnostics: {context:?}");
            assert!(snapshot.expansions() == full.expansions(), "expansions: {context:?}");

            if let Some(inverse) = inverse {
                let event = buffer.undo().unwrap();
                assert_eq!(event, inverse);
                event.apply_to(&mut host).unwrap();
                assert_parses_as(buffer.snapshot(), &host);
                let event = buffer.redo().unwrap();
                assert_eq!(event, change);
                event.apply_to(&mut host).unwrap();
                assert_parses_as(buffer.snapshot(), &host);
            }
        }
    }
}
