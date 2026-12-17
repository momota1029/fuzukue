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

fn assert_partition(source: &str, parts: &[Part]) {
    let mut at = 0;
    for part in parts {
        assert_eq!(part.span.start, at, "gap before {:?}", part.text);
        assert!(part.span.end > at);
        at = part.span.end;
        if let PartKind::Math { spans, .. } = &part.kind {
            assert_eq!(spans.whole, part.span);
            assert!(part.span.start < spans.body.start && spans.body.end < part.span.end);
        }
    }
    assert_eq!(at, source.len());
}

#[test]
fn comments_keep_their_exact_lexer_spans_and_leave_literals_alone() {
    let source = concat!(
        "  % 全行 $not_math$ \\section{ignored}\r\n",
        "本文 50\\% と \\verb|% literal| % trailing % too\r",
        "\\begin{verbatim}\n% raw\n\\end{verbatim}\n",
        "\\verb*+%+ \\\\% after line break\n",
        "\\begin{abstract}本文% 要旨\n続き\\end{abstract}\n",
        "$x$%\n%末尾",
    );
    let parts = preview(source, false);
    assert_partition(source, &parts);
    assert_eq!(equations(&parts), [("x", None)]);
    let comments: Vec<_> = parts
        .iter()
        .filter(|part| part.kind == PartKind::Text(TextStyle::Comment))
        .map(|part| part.text.as_str())
        .collect();
    assert_eq!(
        comments,
        [
            r"% 全行 $not_math$ \section{ignored}",
            "% trailing % too",
            "% after line break",
            "% 要旨",
            "%",
            "%末尾",
        ]
    );
}

#[test]
fn only_the_printed_heading_branch_supplies_math_and_text() {
    let source = r"\newcommand{\unitvec}{\mathbf u}
\section[short $s$]{観測 \texorpdfstring{axis $\unitvec_i$}{bookmark $b$} after}\label{axes}
\subsection*{\texorpdfstring{Text alone}{hidden $h$}} See \ref{axes}.";
    let parts = preview(source, false);
    assert_partition(source, &parts);
    let rows = equations(&parts);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].0.contains(r"\mathbf"));
    assert!(
        parts.iter().any(|part| part.text == r"$\unitvec_i$"
            && part.block == Block::Heading(HeadingLevel::Section))
    );
    let shown = parts.iter().map(|p| p.text.as_str()).collect::<String>();
    assert!(shown.contains(r"観測 axis $\unitvec_i$ after"));
    assert!(shown.contains("Text alone See 1."));
    for hidden in [
        "short",
        "bookmark",
        "hidden",
        "texorpdfstring",
        "$s$",
        "$b$",
        "$h$",
    ] {
        assert!(!shown.contains(hidden));
    }
    let bookmark = parts
        .iter()
        .find(|p| p.span.slice(source).unwrap().contains("$b$"))
        .unwrap();
    assert!(matches!(bookmark.kind, PartKind::Generated(_)) && bookmark.text.is_empty());
}

#[test]
fn emphasized_math_in_an_item_keeps_host_offsets_and_literal_unknown_commands() {
    let source = r"\begin{itemize}\item 日本語 \emph{first $x_i$ and \(y^2\)}.
\emph{plain} \emph{\odd{$skip$} $z$}\end{itemize}";
    let parts = preview(source, false);
    assert_partition(source, &parts);
    assert_eq!(
        equations(&parts),
        [("x_i", None), ("y^2", None), ("z", None)]
    );
    for text in ["first ", "plain"] {
        assert!(
            parts
                .iter()
                .any(|p| matches!(p.kind, PartKind::Text(TextStyle::Emphasis)) && p.text == text)
        );
    }
    assert!(
        parts
            .iter()
            .any(|p| matches!(p.kind, PartKind::Text(TextStyle::Source))
                && p.text.contains(r"\emph{\odd{$skip$}"))
    );
}

#[test]
fn only_math_in_citation_notes_changes_the_source_fallback() {
    let source = r"\cite{a,b} \cite[p.~7]{c} \cite[see $x$][{p.~]} $2\frac13$]{c, d}
\cite[page $z$]{e} \cite[no key $q$] \citep[$r$]{x} \cite[$u$]{$key$}";
    let parts = preview(source, false);
    assert_partition(source, &parts);
    assert_eq!(generated(&parts), ["[a, b]"]);
    assert_eq!(
        equations(&parts),
        [("x", None), (r"2\frac13", None), ("z", None)]
    );
    let shown = parts.iter().map(|p| p.text.as_str()).collect::<String>();
    assert_eq!(shown, source.replacen(r"\cite{a,b}", "[a, b]", 1));
}

#[test]
fn tikz_labels_and_bibliography_math_leave_every_other_byte_visible() {
    let source = r"\newcommand{\field}{\mathbb F}
\begin{figure}[h]
\begin{tikzpicture}[execute at end picture= node {$option$}]
% node[left] {$comment$}
\draw[style={$style$}] (0,0) -- (1,0) node[right] {$x_1$};
\draw (0,0) -- (0,1) node[above=2pt] {値 \(x_2\)};
\node[below] {$q$}; \verb|node {$literal$}|
\end{tikzpicture}
\caption{Unprojected $caption$}\label{f}
\end{figure}
\begin{thebibliography}{99}
\bibitem[Ref $label$]{first} A title with $n^2$ and $\field$. \href{$url$}{link}
\bibitem{next} \verb|$v$| More $d$.
\end{thebibliography}";
    let parts = preview(source, false);
    assert_partition(source, &parts);
    assert_eq!(
        parts.iter().map(|p| p.text.as_str()).collect::<String>(),
        source
    );
    let math: Vec<_> = parts
        .iter()
        .filter_map(|p| match p.kind {
            PartKind::Math { .. } => Some(p.text.as_str()),
            _ => {
                assert!(p.text == "\n" || matches!(p.kind, PartKind::Text(TextStyle::Source)));
                None
            }
        })
        .collect();
    assert_eq!(
        math,
        ["$x_1$", r"\(x_2\)", "$q$", "$n^2$", r"$\field$", "$d$"]
    );
    assert!(equations(&parts)[4].0.contains(r"\mathbb"));
}

#[test]
fn incomplete_or_unrelated_wrappers_do_not_swallow_source() {
    for source in [
        r"\emph{open $x$",
        r"\texorpdfstring{$x$}{text}",
        r"\cite[p.~$x$]{unfinished",
        r"\begin{figure}\begin{tikzpicture}node {$x$};\end{figure}",
        r"\begin{thebibliography}{9}\bibitem{a} $x$",
        r"\begin{picture}node {$x$};\end{picture}",
    ] {
        let parts = preview(source, false);
        assert_partition(source, &parts);
        assert!(equations(&parts).is_empty(), "{source}");
        assert_eq!(
            parts.iter().map(|p| p.text.as_str()).collect::<String>(),
            source
        );
    }
    let parts = preview(r"\section{A \texorpdfstring{$x$} title}", false);
    assert!(
        parts
            .iter()
            .any(|p| p.text.contains(r"\texorpdfstring{$x$}"))
    );
}

#[test]
fn nested_items_keep_labels_equation_counters_and_parent_macros() {
    let source = r"\newcommand{\score}[1]{s_{#1}}
\eqref{middle} \ref{first}
\begin{proof}
\begin{enumerate}[start=4,label=\textup{(\roman*)}]
\item \label{first}測定 $\score{j}$.
  \begin{enumerate}
  \item \(x\) \verb|\item| % \item $ignored$
  \item[Hint] \[y\]
  \item \begin{equation}\label{middle}z=\score{k}\end{equation}
  \end{enumerate}
\item \begin{itemize}\item $t$\end{itemize}
\end{enumerate}
\end{proof}
\begin{equation}u=1\end{equation}
\begin{enumerate}\item Done.\end{enumerate}";
    let parts = preview(source, false);
    assert_partition(source, &parts);
    assert_eq!(
        generated(&parts),
        [
            "(1)", "iv", "Proof.", "(iv)", "(a)", "Hint", "(b)", "(v)", "•", "1."
        ]
    );
    assert_eq!(
        equations(&parts),
        [
            ("s_{j}", None),
            ("x", None),
            ("y", None),
            ("z= s_{k}", Some("1")),
            ("t", None),
            ("u=1", Some("2"))
        ]
    );
    assert!(parts.iter().any(|p| p.text == r"$\score{j}$"));
}

#[test]
fn decorated_columns_rules_nested_separators_and_caption_keep_each_span() {
    let source = r"\newcommand{\val}{\mathcal V}
\autoref{results}
\begin{table}[ht]
\centering
\renewcommand{\arraystretch}{1.2}
\begin{tabular}{|l >{\centering\arraybackslash}p{.32\linewidth} r|}
\toprule
A \& B & Center & Last \\
\midrule
$\val$ & $\begin{matrix}a&b\\c&d\end{matrix}$ & $r$ \\[2pt]
\verb|&| & & \(u\) \\
\bottomrule
\end{tabular}
\caption[Short]{Results for $\val_i$ and $\frac{1}{2}$.}\label{results}
\end{table}";
    let parts = preview(source, false);
    assert_partition(source, &parts);
    let cells: Vec<_> = parts
        .iter()
        .filter_map(|p| match p.block {
            Block::Cell {
                column,
                first,
                rule,
            } => Some((column, first, rule)),
            _ => None,
        })
        .collect();
    assert_eq!(cells.len(), 9);
    for row in cells.chunks_exact(3) {
        assert!(row[0].1 && !row[1].1 && !row[2].1);
        assert!(row[0].0.alignment == Alignment::Left);
        assert!(row[1].0.alignment == Alignment::Center && row[1].0.width == 320);
        assert!(row[2].0.alignment == Alignment::Right);
    }
    assert!(cells[0].2 && cells[3].2 && !cells[6].2);
    assert!(
        parts
            .iter()
            .any(|p| p.block == Block::TableEnd { rule: true })
    );
    assert_eq!(generated(&parts), ["Table 1", "Table 1."]);
    let rows = equations(&parts);
    assert_eq!(rows.len(), 6);
    assert_eq!(rows[1].0, r"\begin{matrix}a&b\\c&d\end{matrix}");
    assert!(rows[0].0.contains(r"\mathcal") && rows[4].0.contains(r"\mathcal"));
    assert!(!parts.iter().any(|p| p.text.contains("arraystretch")));
}

#[test]
fn incomplete_structures_and_unsupported_columns_stay_editable_source() {
    for source in [
        r"\begin{enumerate}\item $x$",
        r"\begin{enumerate}no marker $x$\end{enumerate}",
        r"\begin{tabular}{lr}a & b & $c$\end{tabular}",
        r"\begin{tabular}{Z}$x$\end{tabular}",
        r"\begin{table}\begin{tabular}{c}$x$\end{table}",
    ] {
        let parts = preview(source, false);
        assert_eq!(parts.len(), 1);
        assert!(matches!(parts[0].kind, PartKind::Text(TextStyle::Source)));
        assert_eq!(parts[0].text, source);
    }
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
    assert!(parts.iter().any(|p| p.text.starts_with("[概要] A path")
        && matches!(p.kind, PartKind::Text(TextStyle::Prose))));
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
