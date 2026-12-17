use proptest::prelude::*;
use sudare_core::{DiagnosticKind, MacroExpansion, NodeKind, OpaqueReason, Snapshot};

fn spelling(source: &str, expansion: &MacroExpansion) -> String {
    expansion
        .tokens
        .iter()
        .map(|token| token.origin.slice(source).unwrap())
        .collect()
}

#[test]
fn fixtures_keep_definitions_scopes_and_source_origins() {
    let source = include_str!("fixtures/macros.tex");
    let snapshot = Snapshot::parse(source.into());
    let expansions = snapshot.expansions();
    assert_eq!(expansions.len(), 2);
    assert_eq!(snapshot.source(), source);
    assert!(snapshot.diagnostics().is_empty());
    let formulae: Vec<_> = snapshot
        .nodes()
        .iter()
        .filter(|node| node.math_spans().is_some())
        .collect();
    assert_eq!(formulae.len(), 3);
    assert!(!formulae[0].math_has_supported_syntax());
    assert!(formulae[1].math_has_supported_syntax());
    assert!(!formulae[2].math_has_supported_syntax());
    assert_eq!(expansions[0].invocation.slice(source), Some(r"\sq{猫}"));
    assert_eq!(spelling(source, &expansions[0]), "猫^2");
    assert_eq!(expansions[1].invocation.slice(source), Some(r"\local{z}"));
    assert_eq!(spelling(source, &expansions[1]), "z^2");

    let token = expansions[1].tokens[0];
    assert_eq!(token.origin.slice(source), Some("z"));
    assert_eq!(token.argument.unwrap().slice(source), Some("z"));
    assert_eq!(token.definition.unwrap().slice(source), Some("#1"));
    assert_eq!(expansions[1].hit_span(0), Some(token.origin));
    assert_eq!(expansions[1].hit_span(1), Some(expansions[1].invocation));
    assert_eq!(expansions[1].hit_span(9), None);
}

#[test]
fn nested_calls_use_the_scope_at_the_call_and_accept_finite_self_nesting() {
    let source = r"\newcommand{\wrap}[1]{\id{#1}}\wrap{p}\newcommand{\id}[1]{#1}\wrap{\id{q}}";
    let snapshot = Snapshot::parse(source.into());
    assert_eq!(snapshot.diagnostics().len(), 1);
    let diagnostic = &snapshot.diagnostics()[0];
    assert_eq!(diagnostic.kind, DiagnosticKind::InvalidMacroExpansion);
    assert_eq!(diagnostic.span.slice(source), Some(r"\wrap{p}"));
    assert_eq!(snapshot.expansions().len(), 1);
    assert_eq!(spelling(source, &snapshot.expansions()[0]), "q");
}

#[test]
fn malformed_definitions_and_calls_preserve_the_original_ranges() {
    for (source, diagnostic) in [
        (r"\newcommand{\bad}[1]{#2}", DiagnosticKind::InvalidMacroDefinition),
        (r"\newcommand{\bad}[1][q]{#1}", DiagnosticKind::InvalidMacroDefinition),
        (r"\newcommand{\bad}[1]{#1", DiagnosticKind::InvalidMacroDefinition),
        (r"\newcommand{\bad}[1]{#1}\bad", DiagnosticKind::MissingArgument),
        (
            r"\newcommand{\bad}[1]{#1}\bad{\unknown{q}}",
            DiagnosticKind::InvalidMacroExpansion,
        ),
        (
            r"\newcommand{\bad}{\bad}\bad",
            DiagnosticKind::MacroCycle,
        ),
        (
            r"\newcommand{\leftside}{\rightside}\newcommand{\rightside}{\leftside}\leftside",
            DiagnosticKind::MacroCycle,
        ),
    ] {
        let snapshot = Snapshot::parse(source.into());
        assert_eq!(snapshot.source(), source);
        assert!(snapshot.expansions().is_empty(), "{source}");
        let opaque = snapshot.nodes().last().unwrap();
        assert_eq!(opaque.kind, NodeKind::Opaque(OpaqueReason::MacroExpansion), "{source}");
        assert_eq!(snapshot.diagnostics()[0].kind, diagnostic, "{source}");
        assert_eq!(snapshot.diagnostics()[0].span, opaque.span, "{source}");
    }
}

#[test]
fn failures_are_bounded_and_recover_after_the_invocation() {
    let names: Vec<_> = ('a'..='z').map(|ch| format!("\\layer{ch}"))
        .chain(('a'..='z').map(|ch| format!("\\layerz{ch}")))
        .collect();
    let mut source = String::new();
    for pair in names.windows(2) {
        source.push_str(&format!("\\newcommand{{{}}}{{{}}}", pair[0], pair[1]));
    }
    source.push_str(&format!("\\newcommand{{{}}}{{x}}", names.last().unwrap()));
    source.push_str(&names[0]);
    source.push_str(r"\newcommand{\wide}{");
    source.push_str(&"x ".repeat(5_000));
    source.push_str(r"}\wide \newcommand{\ok}{y}\ok");
    let snapshot = Snapshot::parse(source.clone());
    let problems: Vec<_> = snapshot.diagnostics().iter().map(|problem| {
        (problem.kind, problem.span.slice(&source).unwrap())
    }).collect();
    assert_eq!(problems, [
        (DiagnosticKind::MacroDepthLimit, names[0].as_str()),
        (DiagnosticKind::MacroTokenLimit, r"\wide"),
    ]);
    assert_eq!(snapshot.expansions().len(), 1);
    assert_eq!(spelling(&source, &snapshot.expansions()[0]), "y");
}

proptest! {
    #[test]
    fn repeated_arguments_preserve_utf8_origins_and_fall_back_to_the_call(
        argument in "[a-z猫🦊]{1,20}"
    ) {
        let source = format!(r"\newcommand{{\double}}[1]{{#1+#1}}\double{{{argument}}}");
        let snapshot = Snapshot::parse(source.clone());
        let expansion = &snapshot.expansions()[0];
        prop_assert_eq!(spelling(&source, expansion), format!("{argument}+{argument}"));
        prop_assert_eq!(snapshot.source(), &source);
        for (index, token) in expansion.tokens.iter().enumerate() {
            prop_assert_eq!(expansion.hit_span(index), Some(expansion.invocation));
            if let Some(span) = token.argument {
                prop_assert_eq!(span.slice(&source), Some(argument.as_str()));
                prop_assert!(span.start <= token.origin.start && token.origin.end <= span.end);
            }
        }
    }
}

#[test]
fn renewal_uses_the_new_definition_and_respects_scope() {
    let source = concat!(
        r"\newcommand{\foo}{a} $\foo$ ",
        r"{\renewcommand{\foo}[1]{#1^2} $\foo{x}$} $\foo$ ",
        r"\renewcommand{\foo}{b}$\foo$ tail",
    );
    let snapshot = Snapshot::parse(source.into());
    assert!(snapshot.diagnostics().is_empty());
    assert_eq!(snapshot.source(), source);
    let expanded: Vec<_> = snapshot.expansions().iter()
        .map(|expansion| spelling(source, expansion))
        .collect();
    assert_eq!(expanded, ["a", "x^2", "a", "b"]);
}

#[test]
fn unsupported_renewal_keeps_the_affected_scope_visible() {
    let source = r"\newcommand{\foo}{a}{\renewcommand{\foo}[1][x]{#1}$\foo$}$\foo$";
    let snapshot = Snapshot::parse(source.into());
    assert_eq!(snapshot.diagnostics().len(), 1);
    assert_eq!(snapshot.diagnostics()[0].kind, DiagnosticKind::InvalidMacroDefinition);
    assert_eq!(snapshot.expansions().len(), 1);
    let expansion = &snapshot.expansions()[0];
    assert_eq!(expansion.invocation.start, source.rfind(r"\foo").unwrap());
    assert_eq!(spelling(source, expansion), "a");
    assert_eq!(
        snapshot.nodes()[1].children[0].kind,
        NodeKind::Opaque(OpaqueReason::MacroExpansion)
    );
}

#[test]
fn known_macros_leave_literal_brackets_outside_their_arguments() {
    let cases = [
        (r"\newcommand{\z}{a}$\z[x$ tail", r"$\z[x$", "a"),
        (r"\newcommand{\id}[1]{#1}$\id{x}[y$ tail", r"$\id{x}[y$", "x"),
        (r"$\newcommand{\z}{b}\z[x$ tail", r"$\newcommand{\z}{b}\z[x$", "b"),
        (r"{\newcommand{\z}{c}$\z[x$ tail}", r"$\z[x$", "c"),
        (r"\newcommand{\z}[1]{#1}$\renewcommand{\z}{d}\z[x$ tail",
            r"$\renewcommand{\z}{d}\z[x$", "d"),
    ];
    for (source, formula, value) in cases {
        let snapshot = Snapshot::parse(source.into());
        assert_eq!(snapshot.source(), source);
        assert!(snapshot.diagnostics().is_empty(), "{source}");
        let nodes = if source.starts_with('{') {
            &snapshot.nodes()[0].children[..]
        } else {
            snapshot.nodes()
        };
        let index = nodes.iter().position(|node| node.math_spans().is_some()).unwrap();
        assert_eq!(nodes[index].span.slice(source), Some(formula));
        assert!(nodes[index].math_has_supported_syntax());
        assert_eq!(nodes[index + 1].kind, NodeKind::Trivia);
        assert_eq!(nodes[index + 2].span.slice(source), Some("tail"));
        assert_eq!(snapshot.expansions().len(), 1);
        assert_eq!(spelling(source, &snapshot.expansions()[0]), value);
    }

    let source = r"$\newcommand{\z}{a}\z[x$ $\z[x]$";
    let snapshot = Snapshot::parse(source.into());
    assert!(snapshot.nodes()[0].math_has_supported_syntax());
    assert!(!snapshot.nodes()[2].math_has_supported_syntax());
}

#[test]
fn newcommand_rejects_renderer_names_and_visible_macro_names() {
    for name in [r"\zeta", r"\overset", r"\dfrac", r"\newcommand", r"\renewcommand"] {
        let source = format!(r"\newcommand{{{name}}}{{X}} {name}");
        let snapshot = Snapshot::parse(source);
        assert_eq!(snapshot.diagnostics()[0].kind, DiagnosticKind::InvalidMacroDefinition);
        assert!(snapshot.expansions().is_empty(), "{name}");
    }

    let source = r"\newcommand{\foo}{a}{\newcommand{\foo}{b}$\foo$}$\foo$";
    let snapshot = Snapshot::parse(source.into());
    assert_eq!(snapshot.diagnostics()[0].kind, DiagnosticKind::InvalidMacroDefinition);
    assert_eq!(snapshot.expansions().len(), 2);
    assert!(snapshot.expansions().iter().all(|expansion| spelling(source, expansion) == "a"));
}

#[test]
fn replacement_can_take_group_arguments_from_its_callers_remaining_tokens() {
    let source = concat!(
        r"\newcommand{\id}[1]{#1}",
        r"\newcommand{\alias}{\id}",
        r"\newcommand{\wrap}[1]{\alias{#1}+{\alias{x}}}",
        r"$\wrap{y}$",
    );
    let snapshot = Snapshot::parse(source.into());
    assert!(snapshot.diagnostics().is_empty());
    assert_eq!(snapshot.expansions().len(), 1);
    let expansion = &snapshot.expansions()[0];
    assert_eq!(expansion.invocation.slice(source), Some(r"\wrap{y}"));
    assert_eq!(spelling(source, expansion), "y+{x}");
    let y = expansion.tokens[0];
    assert_eq!(y.origin.slice(source), Some("y"));
    assert_eq!(y.argument, Some(y.origin));
    assert_eq!(y.definition.unwrap().slice(source), Some("#1"));
    assert_eq!(expansion.hit_span(0), Some(y.origin));
    let x = expansion.tokens[3];
    assert_eq!(x.origin.slice(source), Some("x"));
    assert!(x.argument.is_none());
    assert_eq!(expansion.hit_span(3), Some(expansion.invocation));

    let source = r"\newcommand{\id}[1]{#1}\newcommand{\alias}{\id}\newcommand{\wrap}{\alias{x}}\wrap";
    let snapshot = Snapshot::parse(source.into());
    assert!(snapshot.diagnostics().is_empty());
    assert_eq!(spelling(source, &snapshot.expansions()[0]), "x");
}


#[test]
fn unsupported_renewal_uses_the_new_signature_only_within_the_formula() {
    for body in [
        r"\renewcommand{\foo}[1][0]{y}\foo[$] z",
        r"\renewcommand*\foo[2][0]{#2}\foo[{$}]{$} z",
    ] {
        let formula = format!("${body}$");
        let source = format!(r"\newcommand{{\foo}}{{x}}{formula} tail $\foo$");
        let snapshot = Snapshot::parse(source.clone());
        assert_eq!(snapshot.source(), source);
        let formulas: Vec<_> = snapshot.nodes().iter()
            .filter(|node| node.math_spans().is_some())
            .collect();
        assert_eq!(formulas.len(), 2, "{source}");
        assert_eq!(formulas[0].span.slice(&source), Some(formula.as_str()));
        assert!(!formulas[0].math_has_supported_syntax());
        assert!(formulas[1].math_has_supported_syntax());
        assert_eq!(snapshot.diagnostics().len(), 1);
        assert_eq!(snapshot.diagnostics()[0].kind, DiagnosticKind::InvalidMacroDefinition);
        assert_eq!(snapshot.expansions().len(), 1);
        assert_eq!(spelling(&source, &snapshot.expansions()[0]), "x");
    }
}

fn expansions_of(source: &str) -> Vec<String> {
    let snapshot = Snapshot::parse(source.into());
    assert_eq!(snapshot.source(), source);
    snapshot.expansions().iter().map(|expansion| spelling(source, expansion)).collect()
}

fn math_count(snapshot: &Snapshot) -> usize {
    snapshot.nodes().iter().filter(|node| node.math_spans().is_some()).count()
}

#[test]
fn star_and_bare_name_definitions_bind() {
    let source = r"\newcommand*{\a}[1]{#1^2}\newcommand\b{y}\renewcommand*\b{z} $\a{x}\b$";
    let snapshot = Snapshot::parse(source.into());
    assert!(snapshot.diagnostics().is_empty(), "{:?}", snapshot.diagnostics());
    assert_eq!(expansions_of(source), ["x^2", "z"]);
}

#[test]
fn renewing_an_unknown_or_builtin_name_binds_it() {
    let source = r"\renewcommand{\proofname}{Beweis}\renewcommand{\epsilon}{e} $\epsilon$ tail";
    let snapshot = Snapshot::parse(source.into());
    assert!(snapshot.diagnostics().is_empty());
    assert_eq!(expansions_of(source), ["e"]);
    assert_eq!(math_count(&snapshot), 1);
}

#[test]
fn rejected_definitions_stay_local_in_a_preamble() {
    // None of these may hide the formulas after them.
    for bad in [
        r"\newcommand{\R}{\mathbb{R}}",
        r"\newcommand{\zeta}{z}",
        r"\renewcommand{\q}[1][x]{#1}",
        r"\renewcommand\q[2][x]{#1}",
        r"\def\q#1.#2{#1}",
        r"\def\q#1 #2{#1}",
        r"\def\q{#1}",
        r"\edef\q{a}",
        r"\xdef\q{a}",
        r"\gdef\q#1#3{a}",
        r"\newcommand{\bt}{\begin{tikzpicture}}",
        r"\newcommand{\q}[1][x]{#1}",
    ] {
        let source = format!("{bad}\n\\newcommand{{\\ok}}{{y}}\n$\\ok$ tail $x$");
        let snapshot = Snapshot::parse(source.clone());
        assert_eq!(snapshot.source(), source, "{bad}");
        assert_eq!(math_count(&snapshot), 2, "{bad}");
        assert!(
            snapshot.nodes().iter().all(|node| !matches!(node.kind, NodeKind::Opaque(OpaqueReason::UnsafeTail))),
            "{bad}"
        );
        assert_eq!(expansions_of(&source), ["y"], "{bad}");
    }
}

#[test]
fn def_without_delimiters_binds_and_others_are_skipped() {
    let source = r"\def\sq#1{#1^2}\gdef\two#1#2{#1+#2} $\sq{a}\two{b}{c}$";
    let snapshot = Snapshot::parse(source.into());
    assert!(snapshot.diagnostics().is_empty(), "{:?}", snapshot.diagnostics());
    assert_eq!(expansions_of(source), ["a^2", "b+c"]);
    assert!(snapshot.nodes().iter().any(|node| node.kind == NodeKind::MacroDefinition));
}

#[test]
fn rejected_redefinition_of_a_visible_macro_keeps_the_scope_visible() {
    let source = r"\newcommand{\q}{a}\def\q#1.{b} $\q$ tail";
    let snapshot = Snapshot::parse(source.into());
    assert_eq!(snapshot.source(), source);
    assert_eq!(snapshot.diagnostics()[0].kind, DiagnosticKind::InvalidMacroDefinition);
    assert!(snapshot.expansions().is_empty());
}

#[test]
fn declare_math_operator_is_a_recorded_definition() {
    for decl in [
        r"\DeclareMathOperator{\supp}{supp}",
        r"\DeclareMathOperator*{\argmax}{arg\,max}",
        r"\DeclarePairedDelimiter\abs{\lvert}{\rvert}",
    ] {
        let source = format!("{decl} $x$ tail");
        let snapshot = Snapshot::parse(source.clone());
        assert_eq!(snapshot.nodes()[0].kind, NodeKind::MacroDefinition, "{decl}");
        assert_eq!(snapshot.nodes()[0].span.slice(&source), Some(decl));
        assert!(snapshot.diagnostics().is_empty());
        assert_eq!(math_count(&snapshot), 1);
    }
}

#[test]
fn operator_declarations_respect_definition_order_scope_and_collisions() {
    let source = r"$\probe$
{\DeclareMathOperator{\probe}{inside}$\probe$}
$\probe$
\DeclareMathOperator{\probe}{outside}
\DeclareMathOperator{\probe}{duplicate}
$\probe$";
    let snapshot = Snapshot::parse(source.into());
    let formulas: Vec<_> = snapshot
        .nodes()
        .iter()
        .filter(|n| n.math_spans().is_some())
        .collect();
    assert_eq!(formulas.len(), 3);
    assert!(!formulas[0].math_has_supported_syntax());
    assert!(!formulas[1].math_has_supported_syntax());
    assert_eq!(snapshot.expansions().len(), 2);
    assert_eq!(
        snapshot
            .formula_input(formulas[2].span.start)
            .unwrap()
            .latex(),
        r"\operatorname{outside}"
    );
    assert_eq!(
        snapshot.diagnostics()[0].kind,
        DiagnosticKind::InvalidMacroDefinition
    );
}
