use proptest::prelude::*;
use sudare_core::{DiagnosticKind, HeadingLevel, MathKind, Node, NodeKind, OpaqueReason};
use sudare_core::{Snapshot, SourceRange, TokenKind};

fn assert_partition(source: &str, spans: impl IntoIterator<Item = SourceRange>) {
    let mut next = 0;
    let mut rebuilt = String::new();
    for span in spans {
        assert_eq!(span.start, next);
        assert!(span.start < span.end);
        rebuilt.push_str(span.slice(source).unwrap());
        next = span.end;
    }
    assert_eq!(next, source.len());
    assert_eq!(rebuilt.as_bytes(), source.as_bytes());
}

fn assert_children(source: &str, node: &Node) {
    let mut next = node.span.start;
    for child in &node.children {
        assert!(next <= child.span.start);
        assert!(child.span.end <= node.span.end);
        assert!(!child.span.slice(source).unwrap().is_empty());
        assert_children(source, child);
        next = child.span.end;
    }
}

fn assert_lossless(source: &str) {
    let parsed = Snapshot::parse(source.to_owned());
    assert_eq!(parsed.source().as_bytes(), source.as_bytes());
    assert_partition(source, parsed.tokens().iter().map(|token| token.span));
    assert_partition(source, parsed.nodes().iter().map(|node| node.span));
    for node in parsed.nodes() {
        assert_children(source, node);
    }
    for diagnostic in parsed.diagnostics() {
        assert!(diagnostic.span.slice(source).is_some());
    }
    for expansion in parsed.expansions() {
        assert!(!expansion.invocation.slice(source).unwrap().is_empty());
        for token in &expansion.tokens {
            assert!(!token.origin.slice(source).unwrap().is_empty());
            if let Some(argument) = token.argument {
                assert!(argument.slice(source).is_some());
                assert!(expansion.invocation.start <= argument.start);
                assert!(argument.end <= expansion.invocation.end);
                assert!(argument.start <= token.origin.start);
                assert!(token.origin.end <= argument.end);
            }
            if let Some(definition) = token.definition {
                assert!(!definition.slice(source).unwrap().is_empty());
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn arbitrary_utf8_partitions_source(source in any::<String>()) {
        assert_lossless(&source);
    }

    #[test]
    fn arbitrary_tex_fragments_partition_source(
        pieces in prop::collection::vec(
            prop::sample::select(vec![
                "{", "}", "[", "]", "$", "\\(", "\\)", "\\[", "\\]", "\\verb|",
                "|", "\\begin{custom}", "\\end{custom}", "\\unknown", "\\catcode",
                "\\newcommand", "\\sqrt", "\\%", "% comment $ {", "\r\n", "\0", "字", "🦊",
                "e\u{301}", "\\", "*", "#",
                r"\newcommand{\swap}[2]{#2#1}", r"\swap{猫}{x}", r"\swap{",
            ]),
            0..200,
        )
    ) {
        assert_lossless(&pieces.concat());
    }
}

#[test]
fn synthetic_fixture_recognizes_headings_math_and_opaque_constructs() {
    let source = include_str!("fixtures/mixed.tex");
    assert_lossless(source);
    let parsed = Snapshot::parse(source.into());
    assert!(
        parsed.diagnostics().is_empty(),
        "{:?}",
        parsed.diagnostics()
    );

    let headings: Vec<_> = parsed
        .nodes()
        .iter()
        .filter(|node| node.kind == NodeKind::Heading(HeadingLevel::Subsection))
        .map(|node| node.span.slice(source).unwrap())
        .collect();
    assert_eq!(
        headings,
        [
            r"\subsection* [短い]{長い \emph{見出し}}",
            r"\subsection{最後}"
        ]
    );

    let math: Vec<_> = parsed
        .nodes()
        .iter()
        .filter_map(|node| match node.kind {
            NodeKind::Math(kind) => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(
        math,
        [
            MathKind::InlineDollar,
            MathKind::DisplayDollar,
            MathKind::Parentheses,
            MathKind::Brackets
        ]
    );

    let opaque: Vec<_> = parsed
        .nodes()
        .iter()
        .filter_map(|node| match node.kind {
            NodeKind::Opaque(reason) => Some((reason, node.span.slice(source).unwrap())),
            _ => None,
        })
        .collect();
    assert_eq!(
        opaque,
        [
            (
                OpaqueReason::UnknownCommand,
                r"\unknown [a{]}b] {字 \subsection{隠す}}"
            ),
            (
                OpaqueReason::UnknownEnvironment,
                "\\begin{outer}\n  \\begin{inner} $not math$ \\end{inner}\n  % \\end{outer}\n\\end{outer}"
            ),
            (
                OpaqueReason::UnknownEnvironment,
                "\\begin{verbatim}\n% \\catcode { $ \\begin{inner}\n\\end{verbatim}"
            ),
            (OpaqueReason::Verbatim, r"\verb*|$ % }|"),
        ]
    );
}

#[test]
fn math_closers_inside_comments_escapes_and_opaque_arguments_are_ignored() {
    let source = "$ \\$ \\unknown[$] % $ \r\n x $$y$";
    let parsed = Snapshot::parse(source.into());
    assert_lossless(source);
    assert!(parsed.diagnostics().is_empty());
    assert_eq!(parsed.nodes().len(), 2);
    assert_eq!(
        parsed.nodes()[0].kind,
        NodeKind::Math(MathKind::InlineDollar)
    );
    assert_eq!(parsed.nodes()[1].span.slice(source), Some("$y$"));
    assert!(parsed.nodes()[0].children.iter().any(|node| {
        node.kind == NodeKind::Opaque(OpaqueReason::UnknownCommand)
            && node.span.slice(source) == Some(r"\unknown[$]")
    }));
    assert!(parsed.tokens().iter().any(|token| {
        token.kind == TokenKind::Newline && token.span.slice(source) == Some("\r\n")
    }));
}

#[test]
fn environment_closers_inside_opaque_arguments_are_ignored() {
    let environment = r"\begin{outer}\unknown[\end{outer}]{x}\subsection{hidden}\end{outer}";
    let source = format!(r"{environment}\section{{visible}}");
    let snapshot = Snapshot::parse(source.clone());
    assert_lossless(&source);
    assert!(snapshot.diagnostics().is_empty());
    assert_eq!(snapshot.nodes().len(), 2);
    assert_eq!(
        snapshot.nodes()[0].kind,
        NodeKind::Opaque(OpaqueReason::UnknownEnvironment)
    );
    assert_eq!(snapshot.nodes()[0].span.slice(&source), Some(environment));
    assert_eq!(
        snapshot.nodes()[1].kind,
        NodeKind::Heading(HeadingLevel::Section)
    );
}

#[test]
fn ambiguous_suffixes_remain_source_and_line_local_verb_recovers() {
    for (source, kind) in [
        ("$ x % $\r\n \\\\ \r\n", DiagnosticKind::UnclosedMath),
        ("\\unknown {字", DiagnosticKind::UnclosedGroup),
        (
            r"\begin{outer}\end{inner}\section{hidden}",
            DiagnosticKind::UnclosedEnvironment,
        ),
        (
            r"\catcode37=12 % \section{hidden}",
            DiagnosticKind::UnsafeSyntax,
        ),
        (r"\verb|unclosed", DiagnosticKind::UnclosedVerbatim),
    ] {
        let parsed = Snapshot::parse(source.into());
        assert_eq!(parsed.nodes().len(), 1);
        assert!(matches!(parsed.nodes()[0].kind, NodeKind::Opaque(_)));
        assert_eq!(parsed.nodes()[0].span.slice(source), Some(source));
        assert!(
            parsed
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind == kind)
        );
        assert_lossless(source);
    }
    let source = "\\verb|open\r\n\\section{Recovered}";
    let parsed = Snapshot::parse(source.into());
    assert_eq!(parsed.nodes()[1].kind, NodeKind::Trivia);
    assert_eq!(
        parsed.nodes()[2].kind,
        NodeKind::Heading(HeadingLevel::Section)
    );
}

#[test]
fn deeply_nested_source_has_bounded_tree_depth() {
    let source = format!("{}x{}", "{".repeat(20_000), "}".repeat(20_000));
    assert_lossless(&source);
    let parsed = Snapshot::parse(source);
    assert_eq!(parsed.diagnostics()[0].kind, DiagnosticKind::NestingLimit);
}

#[test]
fn verbatim_environment_with_commented_begin_keeps_the_suffix_visible() {
    for name in ["verbatim", "verbatim*"] {
        let source =
            format!("\\begin\t% comment\r\n\x0c% {{\n {{{name}}}\n{{\n\\end{{{name}}}\n$x$");
        assert_lossless(&source);
        let snapshot = Snapshot::parse(source.clone());
        assert_eq!(snapshot.tokens()[0].kind, TokenKind::RawEnvironment);
        assert!(
            snapshot.diagnostics().is_empty(),
            "{:?}",
            snapshot.diagnostics()
        );
        assert_eq!(
            snapshot.nodes().last().unwrap().span.slice(&source),
            Some("$x$")
        );
        assert!(snapshot.nodes().last().unwrap().math_spans().is_some());
    }
}

#[test]
fn delimiter_spelling_survives_comments_and_opaque_arguments() {
    for (expected, body, kind) in [
        (
            "$x% $ ignored\r\n+y$",
            "x% $ ignored\r\n+y",
            MathKind::InlineDollar,
        ),
        (
            r"$$\text{$} + \$$$",
            r"\text{$} + \$",
            MathKind::DisplayDollar,
        ),
        (
            r"\(\text{\)} + x\)",
            r"\text{\)} + x",
            MathKind::Parentheses,
        ),
        (r"\[\text{\]} + x\]", r"\text{\]} + x", MathKind::Brackets),
    ] {
        let source = format!("前 {expected} 後");
        assert_lossless(&source);
        let snapshot = Snapshot::parse(source.clone());
        let math = snapshot
            .nodes()
            .iter()
            .find(|node| node.math_spans().is_some())
            .unwrap();
        let spans = math.math_spans().unwrap();
        assert_eq!(math.kind, NodeKind::Math(kind));
        assert_eq!(spans.whole.slice(&source), Some(expected));
        assert_eq!(spans.body.slice(&source), Some(body));
    }
}

#[test]
fn incomplete_constructs_keep_the_original_bytes() {
    for (source, kind) in [
        ("前 $x% no closing dollar\r\n", DiagnosticKind::UnclosedMath),
        ("\\(x\\]", DiagnosticKind::UnclosedMath),
        ("\\begin{equation}α\n", DiagnosticKind::UnclosedEnvironment),
        ("\\verb|猫\r\n$y$", DiagnosticKind::UnclosedVerbatim),
        ("\\section{見出し", DiagnosticKind::UnclosedGroup),
    ] {
        assert_lossless(source);
        let snapshot = Snapshot::parse(source.into());
        assert!(
            snapshot
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind == kind),
            "{source:?}"
        );
    }
}

#[test]
fn very_deep_groups_remain_lossless() {
    let closed = format!("{}x{} $y$", "{".repeat(100_000), "}".repeat(100_000));
    let unterminated = format!("{}x\\verb|oops\r\n$x$", "{".repeat(100_000));
    for (source, kind) in [
        (closed, DiagnosticKind::NestingLimit),
        (unterminated, DiagnosticKind::UnclosedGroup),
    ] {
        assert_lossless(&source);
        let snapshot = Snapshot::parse(source);
        assert!(
            snapshot
                .diagnostics()
                .iter()
                .any(|diagnostic| diagnostic.kind == kind)
        );
    }
}

#[test]
fn a_later_bracket_cannot_extend_an_interval_across_a_formula_or_an_environment() {
    for first in [
        r"$x\in[a,b)$",
        r"$x\unknown[j\delta,(j+1)\delta)$",
        r"$$x\unknown[a,f(t))$$",
        r"\(x\unknown[{a},b)\)",
        r"\[x\unknown[a,b)\]",
        r"\begin{equation}x\unknown[a,b)\end{equation}",
    ] {
        let source =
            format!(r"前 \begin{{proof}}{first} $u$\end{{proof}} \section{{次}} $y\in(c,d]$ $v$");
        assert_lossless(&source);
        let snapshot = Snapshot::parse(source.clone());
        assert!(snapshot.diagnostics().is_empty(), "{first}");
        for formula in [first, "$u$", r"$y\in(c,d]$", "$v$"] {
            let start = source.find(formula).unwrap();
            let node = snapshot.math_at(start).unwrap();
            assert_eq!(node.span.slice(&source), Some(formula));
            assert_eq!(snapshot.formula_input(start).is_some(), !formula.contains(r"\unknown"));
        }
        assert!(snapshot.nodes().iter().any(|node| node.heading_title().is_some()));
    }
}

#[test]
fn real_options_still_protect_brackets_and_delimiters() {
    for option in [
        r"\unknown[mode=(a,b), key={]}]{value}",
        r"\unknown[first [nested] and $x$]{value}",
        r"\unknown[{$a,b)$}]{value}",
        r"\unknown[$]",
        r"\unknown[\end{proof}]{value}",
    ] {
        let source = format!(r"\begin{{proof}}{option} $\sqrt[3]{{x}}$\end{{proof}} $z$");
        let snapshot = Snapshot::parse(source.clone());
        assert!(snapshot.diagnostics().is_empty(), "{option}");
        let proof = &snapshot.nodes()[0];
        assert_eq!(proof.kind, NodeKind::Environment);
        assert_eq!(proof.children[1].kind, NodeKind::Opaque(OpaqueReason::UnknownCommand));
        assert_eq!(proof.children[1].span.slice(&source), Some(option));
        let root = source.find(r"$\sqrt").unwrap();
        assert_eq!(snapshot.formula_input(root).unwrap().latex(), r"\sqrt[3]{x}");
        assert_eq!(snapshot.formula_input(source.rfind("$z$").unwrap()).unwrap().latex(), "z");
    }
}

#[test]
fn unknown_command_before_a_half_open_interval_does_not_swallow_the_block() {
    for source in [
        r"\[a\unknown[0,1)\]",
        "\\[\na\\unknown[0\n\\]\n\nafter",
        r"$a\unknown[0,1)$ and $b$",
    ] {
        let parsed = Snapshot::parse(source.into());
        let malformed = parsed
            .nodes()
            .iter()
            .any(|n| n.kind == NodeKind::Opaque(OpaqueReason::Malformed));
        assert!(!malformed, "{source}");
        assert!(
            parsed
                .nodes()
                .iter()
                .any(|n| matches!(n.kind, NodeKind::Math(_))),
            "{source}"
        );
    }
}
