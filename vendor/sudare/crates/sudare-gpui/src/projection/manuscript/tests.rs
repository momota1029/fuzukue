use super::*;

fn preview(source: &str, chapters: bool) -> Vec<Part> {
    let parts = manuscript(&Snapshot::parse(source.into()), chapters, true);
    let mut last = 0;
    for part in &parts {
        assert!(part.span.start >= last);
        last = part.span.end;
        let original = part.span.slice(source).unwrap();
        if !matches!(part.kind, PartKind::Generated(_)) {
            assert_eq!(original, part.text);
        }
    }
    parts
}

fn generated(parts: &[Part]) -> Vec<&str> {
    parts
        .iter()
        .filter_map(|p| {
            matches!(p.kind, PartKind::Generated(_))
                .then_some(p.text.trim())
                .filter(|s| !s.is_empty())
        })
        .collect()
}

fn equations(parts: &[Part]) -> Vec<(&str, Option<&str>)> {
    parts
        .iter()
        .filter_map(|p| match &p.kind {
            PartKind::Math { body, number, .. } => Some((body.trim(), number.as_deref())),
            _ => None,
        })
        .collect()
}

#[test]
fn abstract_has_a_generated_heading_and_source_backed_prose_and_math() {
    let source = r"\begin{abstract}[概要] A path $x$.
See \ref{intro}.\end{abstract}
\section{Introduction}\label{intro}";
    let parts = preview(source, false);
    assert_eq!(generated(&parts), ["Abstract", "1", "1"]);
    let opening = &parts[0];
    assert_eq!(opening.span.slice(source), Some(r"\begin{abstract}"));
    assert!(opening.block == Block::Both);
    assert!(
        parts.iter().any(
            |p| p.text.starts_with("[概要] A path") && matches!(p.kind, PartKind::Text(TextStyle::Prose))
        )
    );
    assert_eq!(equations(&parts), [("x", None)]);
    assert!(
        parts
            .iter()
            .any(|p| p.span.slice(source) == Some(r"\end{abstract}")
                && p.text.is_empty()
                && p.block == Block::End)
    );
    assert!(
        !parts
            .iter()
            .any(|p| matches!(p.kind, PartKind::Text(TextStyle::Source)))
    );
}

#[test]
fn numbered_headings_forward_refs_and_missing_targets_are_source_backed() {
    let source = r"参照 \ref{sec:next}, \autoref{sub}, \eqref{a}, \ref{bad}, \cite{foo,bar}.
\section*[short]{Preface}\label{bad}
\section{First}\label{first}
\subsection{Details\label{sub}}
\begin{equation}x+y=2\label{a}\end{equation}
\section[short]{次}\label{sec:next}
\subsection{More} \ref{first}";
    let parts = preview(source, false);
    assert_eq!(
        generated(&parts),
        [
            "2",
            "Subsection 1.1",
            "(1)",
            "??",
            "[foo, bar]",
            "1",
            "1.1",
            "2",
            "2.1",
            "1"
        ]
    );
    assert_eq!(equations(&parts), [("x+y=2", Some("1"))]);
    let missing = parts.iter().find(|p| p.text == "??").unwrap();
    assert!(matches!(
        missing.kind,
        PartKind::Generated(TextStyle::Missing)
    ));
    assert_eq!(missing.span.slice(source), Some(r"\ref{bad}"));
    assert_eq!(
        parts
            .iter()
            .find(|p| p.text == "次")
            .unwrap()
            .span
            .slice(source),
        Some("次")
    );
}

#[test]
fn suppressed_starred_and_nested_rows_do_not_increment_equations() {
    let source = r"\eqref{two} \autoref{three} \ref{no} \ref{star}
\begin{equation*}s\label{star}\end{equation*}
\begin{align}
a&=b\label{one}\\[2pt]
c&=d\label{no}\nonumber\\
e&=f\notag\\*
g&=\begin{matrix}1&2\\3&4\end{matrix}\label{two}\\
\end{align}
\begin{align*}x&=1\\y&=2\end{align*}
\begin{equation}u\notag\end{equation}
\begin{equation}v\label{three}\end{equation}";
    let parts = preview(source, false);
    assert_eq!(generated(&parts), ["(2)", "Equation 3", "??", "??"]);
    let rows = equations(&parts);
    assert_eq!(
        rows,
        [
            ("s", None),
            ("a{}=b", Some("1")),
            ("c{}=d", None),
            ("e{}=f", None),
            (r"g{}=\begin{matrix}1&2\\3&4\end{matrix}", Some("2")),
            ("x{}=1", None),
            ("y{}=2", None),
            ("u", None),
            ("v", Some("3")),
        ]
    );
    for (body, _) in rows {
        assert!(ratex_parser::parse(body).is_ok(), "{body}");
    }
}

#[test]
fn book_resets_and_shared_declared_theorems() {
    let source = r"\newtheorem{thm}{Theorem}[section]
\newtheorem{lem}[thm]{補題}
\newtheorem{fact}{Fact}
\newtheorem*{note}{Note}
\chapter{One}\section{A}\subsection{Details}
\autoref{lemma} \ref{note} \eqref{next}
\begin{thm}A\end{thm}
\begin{lem}[B]\label{lemma}$x$ \ref{last}
\begin{equation}y=1\end{equation}\end{lem}
\begin{fact}C\end{fact}
\begin{note}\label{note}D\end{note}
\chapter*{Aside}\chapter{Two}\section{B}
\begin{lem}\label{last}E\end{lem}
\begin{fact}F\end{fact}
\begin{equation}z=2\label{next}\end{equation}";
    let parts = preview(source, true);
    assert_eq!(
        generated(&parts),
        [
            "1",
            "1.1",
            "1.1.1",
            "補題 1.1.2",
            "??",
            "(2.1)",
            "Theorem 1.1.1.",
            "補題 1.1.2 (B).",
            "2.1.1",
            "Fact 1.",
            "Note.",
            "2",
            "2.1",
            "補題 2.1.1.",
            "Fact 2."
        ]
    );
    assert_eq!(
        equations(&parts),
        [("x", None), ("y=1", Some("1.1")), ("z=2", Some("2.1"))]
    );
}

#[test]
fn ignores_nonexecuting_examples_and_preserves_malformed_source() {
    let source = r"% \section{No}\label{bad}
\verb|\ref{bad}|
\newcommand{\fake}{\section{No}\label{bad}}
\begin{verbatim}\begin{equation}x\end{equation}\end{verbatim}
\section{Yes} \ref{bad}
\begin{equation}a % \notag \label{bad}
+b\end{equation}
\begin{align}unfinished";
    let parts = preview(source, false);
    assert_eq!(generated(&parts), ["1", "??"]);
    assert_eq!(equations(&parts), [("a \n+b", Some("1"))]);
    assert!(
        parts
            .last()
            .unwrap()
            .text
            .contains(r"\begin{align}unfinished")
    );
}

#[test]
fn forward_references_in_a_proof_and_in_math() {
    let source = r"\begin{proof}By \eqref{b} and $x_{\ref{a}}$,
\begin{equation}a=\eqref{b}\label{a}\end{equation}
\begin{equation}b=c\label{b}\end{equation}
\end{proof}";
    let parts = preview(source, false);
    assert_eq!(generated(&parts), ["Proof.", "(2)"]);
    assert_eq!(
        equations(&parts),
        [
            (r"x_{\text{1}}", None),
            (r"a=\text{(2)}", Some("1")),
            ("b=c", Some("2"))
        ]
    );
}

#[test]
fn inherited_calls_expand_before_alignment_and_obey_definition_order() {
    let source = r"\newcommand{\metric}[1]{d_{\mathrm{#1}}}
\newtheorem{claim}{Claim}
\begin{claim}See $\Box,\metric{a}$.
\begin{proof}\[\metric{b}\preceq y\]\end{proof}
\end{claim}
\begin{align}\metric{c}&=x\label{a}\\y&=\metric{d}\end{align}
\renewcommand{\metric}[1]{r_{#1}}
\begin{equation}\metric{z}=\eqref{a}\end{equation}";
    let parts = preview(source, false);
    let rows = equations(&parts);
    assert_eq!(rows.len(), 5);
    for ((body, _), arg) in rows.iter().zip(["a", "b", "c", "d"]) {
        assert!(
            body.contains(&format!(r"d_{{\mathrm {{{arg}}}}}")),
            "{body}"
        );
        assert!(ratex_parser::parse(body).is_ok(), "{body}");
    }
    assert_eq!(rows[4], (r"r_{z}=\text{(1)}", Some("3")));
    let row = parts
        .iter()
        .find(|p| p.text.starts_with(r"\begin{align}"))
        .unwrap();
    let PartKind::Math {
        body,
        align: Some(at),
        ..
    } = &row.kind
    else {
        panic!()
    };
    assert_eq!(&body[*at..], "{}=x ");
    assert_eq!(row.text, r"\begin{align}\metric{c}&=x\label{a}\\");
}

#[test]
fn recursive_and_incomplete_macros_fall_back_without_crossing_rows() {
    let source = r"\newcommand{\bad}{\bad}\newcommand{\pair}[2]{#1+#2}
\begin{align}\bad&=x\\y&=\pair{a}\\z&=\pair{b}{c}\end{align}";
    let parts = preview(source, false);
    assert_eq!(equations(&parts), [("z{}= b+c", Some("3"))]);
    for raw in [r"\begin{align}\bad&=x\\", r"y&=\pair{a}\\"] {
        assert!(
            parts
                .iter()
                .any(|p| p.text == raw && matches!(p.kind, PartKind::Text(TextStyle::Source)))
        );
    }
}

#[test]
fn literal_tag_replaces_automatic_number_and_resolves_references() {
    let parts = preview(
        r"\eqref{key} \begin{equation}\label{key}a=b\tag{AB}\end{equation}
\begin{equation}b=c\end{equation}",
        false,
    );
    assert_eq!(equations(&parts), [("a=b", Some("AB")), ("b=c", Some("1"))]);
    assert_eq!(generated(&parts), ["(AB)"]);
}

#[test]
fn custom_atoms_and_operators_reach_ratex_in_headings_proofs_and_rows() {
    let source = r"\newcommand{\Pyr}{\mathcal P}
\newcommand{\Hamm}{\mathsf H}
\newcommand{\GammaTensor}[1]{\Gamma^{\otimes_2 #1}_{1/3}}
\DeclareMathOperator{\spread}{spread}
\DeclareMathOperator*{\choosebest}{arg\,max}
\newcommand{\score}[1]{\operatorname{score}(#1)}
\section{Test $\Pyr$}
\begin{proof}\(\spread(\Hamm)\)
\begin{align}\GammaTensor{n+1}&=\Pyr\label{a}\\
\choosebest_{k}&=\score{\Hamm}\end{align}
\end{proof}
\renewcommand{\spread}{\mathbb E}
\begin{equation}\spread X=\eqref{a}\end{equation}";
    let parts = preview(source, false);
    let rows = equations(&parts);
    assert_eq!(rows.len(), 5);
    for (body, _) in &rows {
        assert!(ratex_parser::parse(body).is_ok(), "{body}");
    }
    let compact: Vec<_> = rows
        .iter()
        .map(|(body, _)| body.split_whitespace().collect::<String>())
        .collect();
    assert_eq!(
        compact,
        [
            r"\mathcalP",
            r"\operatorname{spread}(\mathsfH)",
            r"\Gamma^{\otimes_2n+1}_{1/3}{}=\mathcalP",
            r"\operatorname*{arg\,max}_{k}{}=\operatorname{score}(\mathsfH)",
            r"\mathbbEX=\text{(1)}",
        ]
    );
    let first = parts
        .iter()
        .find(|p| p.text.starts_with(r"\begin{align}"))
        .unwrap();
    let PartKind::Math {
        body,
        align: Some(at),
        ..
    } = &first.kind
    else {
        panic!()
    };
    assert!(body[*at..].starts_with("{}="));
    assert!(first.text.contains(r"\GammaTensor{n+1}"));
}

#[test]
fn an_accent_takes_the_whole_macro_in_both_projection_paths() {
    let parts = preview(
        r"\newcommand{\family}{\mathcal U}
$\widetilde\family_i$
\begin{equation}\widehat \family_j\end{equation}",
        false,
    );
    let rows = equations(&parts);
    assert_eq!(rows.len(), 2);
    for (body, _) in rows {
        assert!(
            body.split_whitespace()
                .collect::<String>()
                .contains(r"{\mathcalU}_"),
            "{body}"
        );
        assert!(ratex_parser::parse(body).is_ok(), "{body}");
    }
}
