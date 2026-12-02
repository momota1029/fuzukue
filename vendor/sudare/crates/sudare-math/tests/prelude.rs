use sudare_core::{FileProvider, Limits, Snapshot, SourceRange, resolve_preamble};
use sudare_math::{layout, parse, parse_range_with};

struct Two;
impl FileProvider for Two {
    fn read(&self, path: &str) -> Option<String> {
        match path {
            "main.tex" => Some(
                concat!(
                    "\\documentclass{x}\n",
                    "\\newcommand{\\RR}{\\mathbb{R}}\n",
                    "\\newcommand{\\f}[1]{#1^2}\n",
                    "\\newcommand{\\option}[ 1 ][{]}]{\\ensuremath{#1}\\xspace}\n",
                    "\\newcommand{\\openinterval}[1][a[b]{#1}\n",
                    "\\DeclareMathOperator{\\probe}{p_{\\mathrm{test}}}\n",
                    "\\input{part}\n",
                )
                .into(),
            ),
            "part.tex" => Some("$\\RR$".into()),
            _ => None,
        }
    }
    fn tex_files(&self) -> Vec<String> {
        vec!["main.tex".into(), "part.tex".into()]
    }
}

#[test]
fn outside_definitions_expand_and_own_ones_win() {
    let part = "$\\RR+\\f{x}$ \\newcommand{\\RR}{Z}";
    let pre = resolve_preamble(&Two, "part.tex", part, 0, &Limits::default());
    assert!(
        pre.source.contains("\\RR"),
        "{:?} {:?}",
        pre.source,
        pre.diagnostics
    );
    let src = "\\RR+\\f{x}";
    let snapshot = Snapshot::parse(src.to_owned());
    let range = SourceRange::new(0, src.len());
    // Without the prelude the macros are unknown.
    assert!(parse(src).is_err());
    let node = parse_range_with(&snapshot, range, &pre.source).unwrap();
    let laid = layout(&node, false).unwrap();
    assert!(laid.width > 0.);
    // The call keeps the source range of the call, not of the other file.
    assert!(node.children.iter().all(|c| c.span.end <= src.len()));
    // A definition in the document itself overrides the outside one.
    let own = "\\newcommand{\\RR}{Z}\\RR";
    let snapshot = Snapshot::parse(own.to_owned());
    let node = parse_range_with(
        &snapshot,
        SourceRange::new(own.len() - 3, own.len()),
        &pre.source,
    )
    .unwrap();
    assert!(layout(&node, false).is_ok());
}

#[test]
fn resolved_optional_arguments_preserve_brackets_inside_groups() {
    let pre = resolve_preamble(&Two, "part.tex", "", 0, &Limits::default());
    assert!(pre.diagnostics.is_empty());
    for (formula, expected) in [
        (r"\option", "{]}"),
        (r"\option[{[}]", "{[}"),
        (r"\option[a[b]", "a[b"),
        (r"\openinterval", "a[b"),
        (r"\probe", r"\operatorname{p_{\mathrm{test}}}"),
    ] {
        let snapshot = Snapshot::parse(formula.to_owned());
        let span = SourceRange::new(0, formula.len());
        let node = parse_range_with(&snapshot, span, &pre.source).unwrap();
        let actual = layout(&node, false).unwrap();
        let expected = layout(&parse(expected).unwrap(), false).unwrap();
        assert_eq!(
            (actual.width, actual.ascent, actual.descent),
            (expected.width, expected.ascent, expected.descent)
        );
        assert_eq!(node.leaves(), vec![span]);
    }
}
