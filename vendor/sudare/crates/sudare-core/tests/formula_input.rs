use sudare_core::{FormulaOrigin, Snapshot, SourceEdit, SourceRange};

fn span(text: &str, needle: &str) -> SourceRange {
    let start = text.find(needle).unwrap();
    SourceRange::new(start, start + needle.len())
}

#[test]
fn renderer_locations_map_to_utf8_source_bytes() {
    let source = r"$\frac{a}{b}+x^2+\text{é}$";
    let snapshot = Snapshot::parse(source.into());
    let formula = snapshot.formula_input(0).unwrap();
    assert!(ratex_parser::parse(formula.latex()).is_ok());
    for needle in ["a}", "b}", "2", "é"] {
        let input = span(formula.latex(), needle);
        assert_eq!(formula.source_range(input), Some(span(source, needle)));
    }
    let accent = span(formula.latex(), "é");
    assert_eq!(formula.source_range(SourceRange::new(accent.start, accent.start + 1)), None);
}

#[test]
fn expansion_preserves_reordered_arguments_and_falls_back_for_duplicates() {
    let source = r"\newcommand{\parts}[3]{#2+#1+#1+\alpha}$\parts{é}{力}{z}$";
    let snapshot = Snapshot::parse(source.into());
    let formula = snapshot.formula_input(source.find('$').unwrap()).unwrap();
    assert_eq!(formula.latex(), r"力+é+é+\alpha ");
    let invocation = span(source, r"\parts{é}{力}{z}");
    for (start, _) in formula.latex().match_indices('é') {
        assert_eq!(formula.source_range(SourceRange::new(start, start + 2)), Some(invocation));
    }
    assert_eq!(formula.source_range(span(formula.latex(), "力")), Some(span(source, "力")));
    assert_eq!(formula.source_range(span(formula.latex(), r"\alpha")), Some(invocation));
    assert_eq!(formula.source_range(span(formula.latex(), " ")), None);
    let FormulaOrigin::Expansion { token, hit, .. } = formula.origins()[0].origin else {
        panic!("expected an argument token");
    };
    assert_eq!(token.argument, Some(span(source, "力")));
    assert_eq!(token.definition, Some(span(source, "#2")));
    assert_eq!(hit, span(source, "力"));
}

#[test]
fn control_words_keep_boundaries_and_comments_reach_ratex() {
    let source = concat!(
        "\\newcommand{\\foo}[1]{\\beta#1}\r\n",
        "\\newcommand{\\sudareword}{x}\r\n",
        "$\\alpha\\sudareword+\\foo{y}% ignored\r\n+z$",
    );
    let snapshot = Snapshot::parse(source.into());
    let formula = snapshot.formula_input(source.find('$').unwrap()).unwrap();
    assert_eq!(formula.latex(), "\\alpha x+\\beta y% ignored\r\n+z");
    assert!(ratex_parser::parse(formula.latex()).is_ok());
    for (start, _) in formula.latex().match_indices(' ') {
        let mapped = formula.source_range(SourceRange::new(start, start + 1));
        assert_eq!(mapped.is_none(), start < formula.latex().find('%').unwrap());
    }
}

#[test]
fn current_snapshot_maps_identical_renderer_text_to_updated_ranges() {
    let source = r"\newcommand{\foo}[1]{#1+\alpha}$\foo{x}$";
    let mut snapshot = Snapshot::parse(source.into());
    let position = source.find('$').unwrap();
    let old = snapshot.formula_input(position).unwrap().into_latex().into_owned();
    snapshot.apply_edit(&SourceEdit {
        range: SourceRange::new(position, position),
        replacement: "日本語 ".into(),
    }).unwrap();
    let formula = snapshot.formula_input(snapshot.source().find('$').unwrap()).unwrap();
    assert_eq!(formula.latex(), old);
    assert_eq!(
        formula.source_range(span(formula.latex(), "x")),
        Some(span(snapshot.source(), "x")),
    );
    assert_eq!(
        formula.source_range(span(formula.latex(), r"\alpha")),
        Some(span(snapshot.source(), r"\foo{x}")),
    );
}

#[test]
fn expanded_renderer_input_has_a_byte_limit() {
    let word = "a".repeat(175_000);
    let mut snapshot = Snapshot::parse(format!("\\newcommand{{\\dup}}[1]{{#1#1#1#1#1#1}}$\\dup{{{word}}}$"));
    assert_eq!(snapshot.expansions().len(), 1);
    assert!(snapshot.formula_input(snapshot.source().find('$').unwrap()).is_none());
    let at = snapshot.source().find("#1#1").unwrap();
    snapshot.apply_edit(&SourceEdit {
        range: SourceRange::new(at, at + 2),
        replacement: String::new(),
    }).unwrap();
    let formula = snapshot.formula_input(snapshot.source().find('$').unwrap()).unwrap();
    assert_eq!(formula.latex().len(), 875_000);
}

#[test]
fn declared_operators_keep_limits_and_invocation_origins_after_edits() {
    use ratex_parser::ParseNode;

    let source = concat!(
        r"\DeclareMathOperator{\spread}{spread}",
        r"\DeclareMathOperator* \best {arg\,best}",
        r"\newcommand{\measure}[1]{\spread(#1)}",
        r"$\spread+\best+\measure{力}$",
    );
    let mut snapshot = Snapshot::parse(source.into());
    let start = source.find('$').unwrap();
    let input = snapshot.formula_input(start).unwrap();
    let parsed = ratex_parser::parse(input.latex()).unwrap();
    let limits: Vec<_> = parsed
        .iter()
        .filter_map(|node| match node {
            ParseNode::OperatorName {
                always_handle_sup_sub,
                ..
            } => Some(*always_handle_sup_sub),
            _ => None,
        })
        .collect();
    assert_eq!(limits, [false, true, false]);
    let hit = |name| {
        input
            .source_range(span(input.latex(), name))
            .unwrap()
            .slice(source)
    };
    assert_eq!(hit(r"\operatorname"), Some(r"\spread"));
    assert_eq!(hit("arg"), Some(r"\best"));
    assert_eq!(hit("力"), Some("力"));
    let prefix = input.latex().rfind(r"\operatorname").unwrap();
    let nested = input
        .source_range(SourceRange::new(prefix, prefix + 1))
        .unwrap();
    assert_eq!(nested.slice(source), Some(r"\measure{力}"));

    snapshot
        .apply_edit(&SourceEdit {
            range: span(source, "*"),
            replacement: String::new(),
        })
        .unwrap();
    let input = snapshot.formula_input(start - 1).unwrap();
    assert!(!input.latex().contains('*'));
    assert_eq!(
        input.source_range(span(input.latex(), "力")),
        Some(span(snapshot.source(), "力"))
    );
}

#[test]
fn expansion_accepts_math_atoms_and_keeps_unsupported_calls_as_source() {
    let source = concat!(
        r"\newcommand{\family}{\mathcal F_i}",
        r"\newcommand{\pairing}[2]{\langle #1,#2\rangle}",
        r"\newcommand{\thing}{\mathsf T+\mathbb{Q}+\varepsilon}",
        r"$\pairing{\family}{\thing}$",
    );
    let snapshot = Snapshot::parse(source.into());
    let input = snapshot.formula_input(source.find('$').unwrap()).unwrap();
    assert_eq!(
        input.latex().split_whitespace().collect::<String>(),
        r"\langle\mathcalF_i,\mathsfT+\mathbb{Q}+\varepsilon\rangle"
    );
    assert!(ratex_parser::parse(input.latex()).is_ok());
    for definition in [
        r"\newcommand{\probe}{\mathcal}",
        r"\newcommand{\probe}{\mathsf\missingSymbol}",
        r"\newcommand{\probe}{\operatorname*}",
        r"\newcommand{\probe}{\def\oops{x}}",
        r"\DeclareMathOperator{\probe}{\unknownOp}",
        r"\DeclareMathOperator{\probe}{#1}",
        r"\DeclareMathOperator{\probe}{\probe}",
    ] {
        let source = format!(r"{definition}$\probe$ $x$");
        let snapshot = Snapshot::parse(source.clone());
        assert!(
            snapshot.formula_input(source.find('$').unwrap()).is_none(),
            "{definition}"
        );
        assert_eq!(
            snapshot
                .formula_input(source.find("$x$").unwrap())
                .unwrap()
                .latex(),
            "x"
        );
    }
}

#[test]
fn math_class_accent_and_delimiters_work_inside_macro_arguments() {
    let source = r"\newcommand{\sizeOf}[1]{\lvert #1\rvert}
\newcommand{\setname}{\mathcal U}
$\sizeOf{\mathord\cdot}+\sizeOf{\left(\widetilde P+\widetilde\setname\right)}$";
    let snapshot = Snapshot::parse(source.into());
    let input = snapshot.formula_input(source.find('$').unwrap()).unwrap();
    assert!(
        ratex_parser::parse(input.latex()).is_ok(),
        "{}",
        input.latex()
    );
    for name in [r"\mathord", r"\left", r"\widetilde", r"\mathcal", r"\right"] {
        assert!(input.latex().contains(name));
    }
}
