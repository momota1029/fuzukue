use super::{read_card_tex, BTreeMap, DocReference, DocReferences, TexMarkdown, ITEM_LABEL_PREFIX};
use ::markdown::{mdast::Node, Constructs, ParseOptions};

fn rendered(markdown: &str) -> Node {
    ::markdown::to_mdast(
        markdown,
        &ParseOptions {
            constructs: Constructs {
                math_flow: true,
                math_text: true,
                ..Constructs::gfm()
            },
            ..ParseOptions::default()
        },
    )
    .unwrap()
}

fn walk(node: &Node) -> Box<dyn Iterator<Item = &Node> + '_> {
    Box::new(std::iter::once(node).chain(node.children().into_iter().flatten().flat_map(walk)))
}

fn plain(node: &Node) -> String {
    walk(node)
        .filter_map(|node| match node {
            Node::Text(text) => Some(text.value.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn manuscript_math_selection_maps_to_literal_tex() {
    let tex = "Before $a+b+c$ after.\n\n\\[\\frac{bc}{de}\\]";
    let (display, raw) = super::read_manuscript_tex(tex);
    assert!(!raw, "{}", display.markdown);
    for (needle, quote) in [("b+c", "$b+c$"), ("bc", "$bc$"), ("$a+b+c$", "$a+b+c$")] {
        let start = display.markdown.find(needle).unwrap();
        let range = display.tex_range(start..start + needle.len()).unwrap();
        assert_eq!(&tex[range.clone()], needle);
        assert_eq!(display.math_quote(range).as_deref(), Some(quote));
    }
}

#[test]
fn renders_amsart_opening_in_source_order_without_page_commands() {
    let tex = r"
\begin{abstract}
A short abstract with $x^2$.
\end{abstract}
\maketitle
Before the first section.
\clearpage
More running prose.
";
    let md = read_card_tex(tex, None, &[]).markdown;
    let rendered = rendered(&md);
    let positions = ["Abstract", "A short abstract", "Before the first section", "More running prose"]
        .map(|text| md.find(text).unwrap());
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(walk(&rendered).any(|node| matches!(node, Node::InlineMath(math) if math.value == "x^2")));
    assert!(!md.contains("maketitle") && !md.contains("clearpage"));
}

#[test]
fn labelled_enumerate_keeps_math_in_its_items() {
    // The layout of (c), (d), and (e) in a nested list,
    // with the supported display delimiters represented in the same list.
    let tex = r"
    次が成り立つ．
    \begin{enumerate}
        \item[(c)] 評価 $a\le b$ が成り立つ．
        \[
            a\le b
        \]
        \item[(d)] \(b=c\) とおくと
        $$
            c=d
        $$
        続きの本文．
        \begin{equation*}
            a=d
        \end{equation*}
        \item[(e)] 最後に $d=e$ について
        \begin{align*}
            x&=y\\
            y&=z
        \end{align*}
    \end{enumerate}
    ";
    let md = read_card_tex(tex, None, &[]);
    let tree = rendered(&md.markdown);
    assert!(!walk(&tree).any(|node| matches!(node, Node::List(_))));
    let items: Vec<_> = walk(&tree)
        .filter(|node| matches!(node, Node::Blockquote(_)))
        .collect();
    assert_eq!(items.len(), 3);
    for (item, (label, displays)) in items.into_iter().zip([("(c)", 1), ("(d)", 2), ("(e)", 1)]) {
        let rendered_label = walk(item).find_map(|node| match node {
            Node::InlineCode(code) => code.value.strip_prefix(ITEM_LABEL_PREFIX),
            _ => None,
        });
        assert_eq!(rendered_label, Some(label));
        assert_eq!(
            walk(item)
                .filter(|node| matches!(node, Node::Math(_)))
                .count(),
            displays,
            "{}",
            md.markdown
        );
        assert_eq!(
            walk(item)
                .filter(|node| matches!(node, Node::InlineMath(_)))
                .count(),
            1
        );
    }
    assert!(!walk(&tree).any(|node| matches!(node, Node::Code(_))));
    assert!(md.markdown.contains(r"\begin{aligned}x&=y\\"));
}

#[test]
fn ordered_nested_description_code_and_quote() {
    let tex = r"
\begin{enumerate}[start=3]
  \item
    \begin{description}
      \item[Name] a value
      \begin{minted}{rust}
      if ok {
          println!(`x`);
      }
      \end{minted}
    \end{description}
  \item
    \begin{quote}A \textbf{bold} word.\end{quote}
\end{enumerate}
\begin{enumerate}[label=(\alph*),start=3]
    \item First.
    \item Second.
\end{enumerate}

\begin{lstlisting}[language=Python]
# a literal \emph{command}
    do_something()
\end{lstlisting}
\begin{verbatim}
a % b $ c ```
\end{verbatim}
\begin{center}Centered content\end{center}
";
    let md = read_card_tex(tex, None, &[]);
    let tree = rendered(&md.markdown);
    let mut nodes = walk(&tree);
    let first_list = nodes
        .find_map(|node| match node {
            Node::List(list) => Some(list),
            _ => None,
        })
        .unwrap();
    assert_eq!(first_list.start, Some(3));
    assert_eq!(first_list.children.len(), 2);
    assert!(walk(&first_list.children[0]).any(|node| matches!(node, Node::Blockquote(_))));
    assert!(walk(&first_list.children[1]).any(|node| matches!(node, Node::Blockquote(_))));
    let code = walk(&tree)
        .filter_map(|node| match node {
            Node::Code(code) => Some((code.lang.as_deref(), code.value.as_str())),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        code,
        vec![
            (Some("rust"), "if ok {\n    println!(`x`);\n}"),
            (
                Some("python"),
                "# a literal \\emph{command}\n    do_something()"
            ),
            (None, "a % b $ c ```"),
        ],
        "{}",
        md.markdown
    );
    let plain = plain(&tree);
    for label in ["Name", "(c)", "(d)"] {
        assert!(walk(&tree).any(|node| matches!(node, Node::InlineCode(code)
            if code.value.strip_prefix(ITEM_LABEL_PREFIX) == Some(label))));
    }
    assert!(plain.contains("First."));
    assert!(plain.contains("Second."));
    assert!(plain.contains("Centered content"));
}

#[test]
fn tex_text_is_literal_and_unknown_commands_keep_their_content() {
    let tex = r"
        # literal *stars* _under_ ---
        1. no Markdown list
        \par
        A% \fake command
        B \% \& \_ \{ \} a~b\,c
        \emph{重点} \textit{斜体} \textbf{太字} \texttt{a_b} \mathrm{立体}
        \footnote{説明に $x$} \unknown{引数} \begin{other}内容\end{other}
    ";
    let md = read_card_tex(tex, None, &[]);
    let tree = rendered(&md.markdown);
    assert!(
        !walk(&tree).any(|node| matches!(node, Node::Code(_) | Node::Heading(_) | Node::List(_)))
    );
    let text = plain(&tree);
    for part in [
        "# literal *stars* _under_ — 1. no Markdown list",
        "AB % & _ { } a\u{a0}b\u{2009}c",
        "立体",
        "〔注 説明に ",
        "⟨unknown⟩引数",
        "⟨other⟩内容",
    ] {
        assert!(text.contains(part), "{part:?} absent from {text:?}");
    }
    assert!(!text.contains("fake"));
}

#[test]
fn card_sections_keep_literal_headings_in_code() {
    for literal in ["\\begin{verbatim}\n## Proof\n\\end{verbatim}", "~~~~sh\n## Proof\n~~~~"] {
        let card = format!("## Statement\n{literal}\n## Proof\nProof text.");
        let sections = crate::card_section_ranges(&card);
        assert_eq!(sections.len(), 2);
        let statement = read_card_tex(&card[sections[0].1.clone()], None, &[]);
        assert!(matches!(
            walk(&rendered(&statement.markdown)).find(|node| matches!(node, Node::Code(_))),
            Some(Node::Code(code)) if code.value == "## Proof"
        ));
        assert_eq!(&card[sections[1].1.clone()], "Proof text.");
    }
}

#[test]
fn protects_inline_code_before_parsing_tex_groups_and_math() {
    let input = "$5 \\textbf{``前} $HOME\n[[literal]]`` と $x^2$}";
    let display = read_card_tex(input, None, &[]);
    let literals = "``前} $HOME\n[[literal]]``";
    assert!(display.markdown.contains(literals));
    let start = display.markdown.find("$HOME").unwrap();
    let original = input.find("$HOME").unwrap();
    assert_eq!(display.tex_range(start..start + 5), Some(original..original + 5));
    let tree = rendered(&display.markdown);
    assert!(walk(&tree).any(|node| matches!(node, Node::InlineCode(code) if code.value == "前} $HOME\n[[literal]]")));
    let math: Vec<_> = walk(&tree).filter_map(|node| match node {
        Node::InlineMath(math) => Some(math.value.as_str()),
        _ => None,
    }).collect();
    assert_eq!(math, ["x^2"]);
}

#[test]
fn references_are_resolved_and_mapped_to_original_source() {
    let reference = |kind: &str, number: &str, card: Option<&str>| DocReference {
        kind: kind.into(),
        number: number.into(),
        card: card.map(str::to_owned),
        page: String::new(),
        title: String::new(),
    };
    let refs = DocReferences {
        labels: BTreeMap::from([
            ("custom".into(), reference("定理", "3.2", Some("x"))),
            ("eq:main".into(), reference("Equation", "4", None)),
        ]),
        citations: BTreeMap::from([("source".into(), "7".into())]),
    };
    let card = "## Statement\n日本語 日本語 \\Cref{custom} \\cref{custom} \\ref{custom} \\eqref{eq:main} \\cite[p.~3]{source}";
    let mut md = TexMarkdown::default();
    for (_, range) in crate::card_section_ranges(card) {
        md.append(
            read_card_tex(&card[range.clone()], Some(&refs), &[]),
            range.start,
        );
    }
    let tree = rendered(&md.markdown);
    assert!(plain(&tree).contains("定理 3.2 定理 3.2 3.2 (4) [7, p.\u{a0}3]"));
    assert_eq!(
        walk(&tree)
            .filter(|node| matches!(node, Node::Link(link) if link.url == "fuzukue-card:x"))
            .count(),
        3
    );
    let second = md.markdown.rfind("日本語").unwrap();
    let range = md.tex_range(second..second + "日本".len()).unwrap();
    assert_eq!(range.start, card.rfind("日本語").unwrap());
    assert_eq!(&card[range.clone()], "日本");
    assert_eq!(
        md.markdown_range(range).unwrap(),
        second..second + "日本".len()
    );
    let link = md.markdown.find("定理 3").unwrap();
    let range = md.tex_range(link..link + "定理".len()).unwrap();
    assert_eq!(&card[range], r"\Cref{custom}");
}

#[test]
#[ignore = "Run with FUZUKUE_TEX_TEST_CARDS pointing to the harness cards directory"]
fn compact_target_gds_cards_parse() {
    use std::{fs, path::Path};
    fn cards(path: &Path, count: &mut usize) {
        for entry in fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                cards(&path, count);
            } else if path.extension().is_some_and(|ext| ext == "md") {
                *count += 1;
                let source = fs::read_to_string(&path).unwrap();
                let (_, body) = source
                    .trim_start_matches('\u{feff}')
                    .split_once('\n')
                    .unwrap()
                    .1
                    .split_once("\n---\n")
                    .unwrap();
                for (_, range) in crate::card_section_ranges(body) {
                    let md = read_card_tex(&body[range], None, &[]);
                    let parsed = rendered(&md.markdown);
                    for node in walk(&parsed) {
                        if let Node::Text(text) = node {
                            assert!(
                                !text.value.as_bytes().windows(2).any(
                                    |bytes| bytes[0] == b'\\' && bytes[1].is_ascii_alphabetic()
                                ),
                                "{}: literal command in {:?}",
                                path.display(),
                                text.value,
                            );
                        }
                        assert!(
                            !matches!(node, Node::Code(_)),
                            "{}: unexpected code block",
                            path.display()
                        );
                    }
                    if path.file_stem().is_some_and(|stem| stem == "fp-lem-law")
                        && md.markdown.contains(&format!("{ITEM_LABEL_PREFIX}(e)"))
                    {
                        let items = walk(&parsed)
                            .filter(|node| matches!(node, Node::Blockquote(quote)
                                if quote.children.first().is_some_and(|first| walk(first).any(|node|
                                    matches!(node, Node::InlineCode(code) if code.value.starts_with(ITEM_LABEL_PREFIX))))))
                            .collect::<Vec<_>>();
                        assert_eq!(items.len(), 5);
                        assert_eq!(
                            walk(items[2])
                                .filter(|node| matches!(node, Node::Math(_)))
                                .count(),
                            2
                        );
                        assert_eq!(
                            walk(items[3])
                                .filter(|node| matches!(node, Node::Math(_)))
                                .count(),
                            2
                        );
                        assert_eq!(
                            walk(items[4])
                                .filter(|node| matches!(node, Node::Math(_)))
                                .count(),
                            1
                        );
                    }
                }
            }
        }
    }
    let directory = fuzukue_proto::compat::env_os("FUZUKUE_TEX_TEST_CARDS").expect("FUZUKUE_TEX_TEST_CARDS");
    let mut count = 0;
    cards(Path::new(&directory), &mut count);
    assert!(count >= 100, "checked {count} cards");
    eprintln!("Checked {count} cards");
}

#[test]
fn source_card_expands_math_and_prose_at_original_tex_ranges() {
    use super::{read_manuscript_tex_with_macros, MathMacros};
    use fuzukue_proto::{MathMacro, MathMacroParameter::*};

    let named = |name: &str, body: &str, args| MathMacro::new(name.into(), body.into(), args);
    let special = |name: &str, body: &str, parameters: Vec<_>| MathMacro {
        name: name.into(), body: body.into(), arguments: parameters.len() as u8, parameters,
    };
    let defs = MathMacros::new(&[
        named("Real", r"\mathbb{R}", 0),
        named("Alias", r"\Power", 0),
        named("Operator", r"\operatorname*{Ext}", 0),
        special("Power", "#1^{#2}", vec![Optional(Some("n".into())), Required]),
        special("Abs", r"\IfBooleanTF{#1}{\left\lvert#3\right\rvert}{#2\lvert#3#2\rvert}",
            vec![Star, Optional(Some(String::new())), Required]),
        special("Prose", r"\IfBooleanTF{#1}{\emph{#2}}{#2}: \textbf{#3}",
            vec![Star, Optional(Some("term".into())), Required]),
        special("Choice", r"\IfNoValueTF{#1}{x}{#1}", vec![Optional(None)]),
        named("Space", r"\ensuremath{\Real^2}", 0),
    ]);
    let tex = r"\Prose*{example} in \Space and $\Alias{2}+\Power[x]{3}+\Operator_i+\Choice$.
\[\Abs*{x+y}+\Abs[\big]{x}+\Abs{y}\]
\citep{sample2024} and \cref{def:sample}.";
    let (output, raw) = read_manuscript_tex_with_macros(tex, &defs);
    assert!(!raw, "{}", output.markdown);
    let nodes = rendered(&output.markdown);
    let inline: Vec<_> = walk(&nodes).filter_map(|node| match node {
        Node::InlineMath(node) => Some(node.value.as_str()),
        _ => None,
    }).collect();
    assert_eq!(inline, [r"\mathbb{R}^2", r"n^{2}+x^{3}+\operatorname*{Ext}_i+x"]);
    assert_eq!(defs.expand_math(r"\Space+\Real"), r"\mathbb{R}^2+\mathbb{R}");
    assert!(walk(&nodes).any(|node| matches!(node, Node::Math(math) if math.value
        == r"\left\lvert x+y\right\rvert+\big\lvert x\big\rvert+\lvert y\rvert")));
    assert!(output.markdown.contains("<em>term</em>"));
    assert!(output.markdown.contains("<strong>example</strong>"));
    assert!(output.markdown.contains("` sample2024 `"));
    assert!(output.markdown.contains("` [def:sample] `"));
    let example = output.markdown.find("example").unwrap();
    assert_eq!(output.tex_range(example..example + 7), Some(0..r"\Prose*{example}".len()));
}

#[test]
fn source_card_leaves_unsupported_and_recursive_invocations_readable() {
    use super::{read_manuscript_tex_with_macros, MathMacros};
    use fuzukue_proto::MathMacro;

    let defs = MathMacros::new(&[
        MathMacro::new("Loop".into(), r"\Other".into(), 0),
        MathMacro::new("Other".into(), r"\Loop".into(), 0),
        MathMacro::new("Double".into(), r"#1#1".into(), 1),
    ]);
    let tex = r"Before \Unknown[one]{two}, \Loop, and $\Loop+x$.";
    let (output, raw) = read_manuscript_tex_with_macros(tex, &defs);
    assert!(raw);
    assert!(output.markdown.contains(r"\Unknown[one]{two}"));
    assert!(output.markdown.contains(r"$\Loop+x$"));
    let mut exponential = "x".to_owned();
    for _ in 0..40 {
        exponential = format!(r"\Double{{{exponential}}}");
    }
    assert_eq!(defs.expand_math(&exponential), exponential);
}


#[test]
fn manuscript_run_in_headings_and_captions_preserve_source_ranges() {
    let tex = r"\begin{lemma}[A bound]
The result holds for $x^2$.

\[
y = x^2.
\]
\end{lemma}
\begin{proof}[Proof of the bound]
Apply the estimate.
\end{proof}
\begin{figure}
\caption{Measured values for $x^2$.}
\end{figure}";
    let (output, raw) = super::read_manuscript_tex(tex);
    assert!(!raw, "{}", output.markdown);
    let nodes = rendered(&output.markdown);
    let headings: Vec<_> = walk(&nodes)
        .filter(|node| matches!(node, Node::Strong(_)))
        .map(plain)
        .collect();
    assert_eq!(headings, ["Lemma (A bound).", "Proof of the bound.", "Figure."]);
    for opening in ["Lemma (A bound). The result holds", "Proof of the bound. Apply the estimate."] {
        assert!(walk(&nodes).any(|node| matches!(node, Node::Paragraph(_))
            && plain(node).starts_with(opening)));
    }
    let formula = walk(&nodes).find_map(|node| match node {
        Node::Math(math) => math.position.as_ref(),
        _ => None,
    }).unwrap();
    let range = output.tex_range(formula.start.offset..formula.end.offset).unwrap();
    assert_eq!(&tex[range], "\\[\ny = x^2.\n\\]");
    for needle in ["The result holds", "$x^2$", "Apply the estimate", "Measured values"] {
        let start = output.markdown.find(needle).unwrap();
        let range = start..start + needle.len();
        let source = output.tex_range(range.clone()).unwrap();
        assert_eq!(&tex[source.clone()], needle);
        assert_eq!(output.markdown_range(source), Some(range));
    }
}

#[test]
fn manuscript_table_cells_and_caption_map_to_tex() {
    use fuzukue_proto::MathMacro;
    use super::{MathMacros, read_manuscript_tex_with_macros};

    let macros = MathMacros::new(&[MathMacro::new("Scale".into(), r"\mathsf{S}".into(), 0)]);
    let tex = r"
\renewcommand{\arraystretch}{1.3}
\begin{table}[ht]
\centering
\small
\caption[Short]{Measured values}
\label{tab:measure}
\begin{tabularx}{\textwidth}{l>{\raggedright\arraybackslash}Xp{4cm}}
\toprule
Model & Parameter & Outcome \\[2pt]
\midrule
\multicolumn{2}{l}{Merged explanation} & $|\Scale|$ \\
\multirow{2}{*}{Group} & Stable & Good \\
 & Changing & Better \\
\bottomrule
\end{tabularx}
\end{table}
";
    let (output, raw) = read_manuscript_tex_with_macros(tex, &macros);
    assert!(!raw, "{}", output.markdown);
    let nodes = rendered(&output.markdown);
    let table = walk(&nodes).find_map(|node| match node {
        Node::Table(table) => Some(table),
        _ => None,
    }).unwrap();
    assert_eq!(table.align.len(), 3);
    assert_eq!(table.children.len(), 4);
    assert!(walk(&nodes).any(|node| matches!(node, Node::InlineMath(math)
        if math.value == r"\vert \mathsf{S}\vert ")));
    assert!(output.markdown.contains("<!--gpui-cell:2:1-->"));
    for needle in ["Measured values", "Merged explanation", "Group"] {
        let start = output.markdown.find(needle).unwrap();
        let range = output.tex_range(start..start + needle.len()).unwrap();
        assert_eq!(&tex[range.clone()], needle);
        assert_eq!(output.markdown_range(range), Some(start..start + needle.len()));
    }
    let start = output.markdown.find(r"$\vert").unwrap();
    let end = output.markdown[start + 1..].find('$').unwrap() + start + 2;
    assert_eq!(&tex[output.tex_range(start..end).unwrap()], r"$|\Scale|$");
}

#[test]
fn manuscript_displays_and_layout_directives_are_readable() {
    use super::read_manuscript_tex;
    let tex = r"
\maketitle
\tableofcontents
\noindent
\renewcommand{\arraystretch}{1.3}
\setlength{\parindent}{0pt}
\newpage

Before \begin{equation*} a=b\label{eq:test}\tag*{A}\end{equation*} after.
\begin{align} a&=b \nonumber\\ c&=d\tag{B}\end{align}
\begin{gather*} a=b \\ c=d \end{gather*}
\begin{multline} a+b \\ +c=d \end{multline}
\[ \begin{cases}1&x>0\\0&x=0\end{cases} \]
$$\begin{pmatrix} 1&2\\3&4\end{pmatrix}$$
\begin{tabular*}{\linewidth}[t]{r@{}l} a&b\\ c&d\end{tabular*}
\begin{longtable}{lX} \caption{Values}\\ a&b\\\end{longtable}
\begin{array}{lc} x&\mathbb{R}\\ y&z\end{array}
";
    let (output, raw) = read_manuscript_tex(tex);
    assert!(!raw, "{}", output.markdown);
    let nodes = rendered(&output.markdown);
    let displays: Vec<&str> = walk(&nodes).filter_map(|node| match node {
        Node::Math(math) => Some(math.value.as_str()),
        _ => None,
    }).collect();
    assert_eq!(displays.len(), 6);
    assert_eq!(displays[0], r"a=b\tag*{A}");
    assert!(displays[1].contains(r"\nonumber"));
    assert!(displays[3].contains(r"\begin{gathered}"));
    assert_eq!(walk(&nodes).filter(|node| matches!(node, Node::Table(_))).count(), 3);
    assert!(!output.markdown.contains("arraystretch"));
    let (empty, raw) = read_manuscript_tex(r"\renewcommand{\arraystretch}{1.3}\centering\small\label{x}\hline");
    assert!(!raw && empty.markdown.is_empty());
}

#[test]
fn manuscript_references_and_title_use_resolved_resources() {
    use super::{ManuscriptText, MathMacros, manuscript_bibitems, manuscript_resources, read_manuscript_document};
    use fuzukue_proto::SourceCardResources;
    let tex = r"\title{A Model}\author{A. Researcher \and B. Reader}\addbibresource{source.bib}
\maketitle
See \cite{result}.

\bibliographystyle{abbrv}
\printbibliography[heading=bibintoc]";
    let metadata = manuscript_resources(tex);
    assert_eq!(metadata.bibliography, ["source.bib"]);
    let entries = manuscript_bibitems(r"\begin{thebibliography}{1}
\bibitem[Proof]{result} A. Researcher. \emph{The result}. \newblock 2026.
\end{thebibliography}");
    let labels = entries.iter().map(|entry| (entry.key.clone(), entry.label.clone())).collect();
    let resources = SourceCardResources {
        stale_numbers: false,
        title: metadata.title.unwrap().into(),
        author: metadata.author.unwrap().into(),
        bibliography: entries,
    };
    let (output, raw) = read_manuscript_document(tex, &MathMacros::default(), Some(ManuscriptText {
        resources: &resources, labels: &labels, references_heading: "References",
        references_empty: "No entries available.",
    }));
    assert!(!raw, "{}", output.markdown);
    assert!(output.markdown.contains("# A Model"));
    assert!(plain(&rendered(&output.markdown)).contains("A. Researcher, B. Reader"));
    assert!(output.markdown.contains("## References"));
    assert!(output.markdown.contains("<em>The result</em>"));
    assert!(!output.markdown.contains("source.bib"));
    let position = output.markdown.find("The result").unwrap();
    let span = output.tex_range(position..position + "The result".len()).unwrap();
    assert_eq!(&tex[span], r"\printbibliography[heading=bibintoc]");
    let (empty, raw) = super::read_manuscript_tex(r"\bibliographystyle{abbrv}\bibliography{absent}");
    assert!(!raw);
    assert_eq!(empty.markdown, "## References\n\nNo bibliography entries available.");
}

#[test]
fn display_numbers_keep_original_selection_ranges() {
    use super::read_numbered_manuscript;

    let tex = r"\section{Bounds}

\begin{theorem}[Estimate] The result holds. \end{theorem}

\begin{align} x &= 1\\ y &= 2 \end{align}

\begin{equation} x=3 \end{equation}

See \eqref{eq:bound}.";
    let numbers = [
        (tex.find(r"\section").unwrap(), "A"),
        (tex.find(r"\begin{theorem}").unwrap(), "A.1"),
        (tex.find(r"\\ y").unwrap(), "A.1"),
        (tex.find(r"\end{align}").unwrap(), "A.2"),
        (tex.find(r"\end{equation}").unwrap(), "A.3"),
        (tex.find(r"\eqref").unwrap(), "(A.1)"),
    ].into_iter().map(|(offset, number)| (offset, number.to_owned())).collect::<Vec<_>>();

    let (display, raw) = read_numbered_manuscript(tex, &Default::default(), None, Some(&numbers));
    assert!(!raw, "{}", display.markdown);
    assert!(display.markdown.contains("A Bounds"));
    assert!(display.markdown.contains(r"Theorem A\.1"), "{}", display.markdown);
    assert!(display.markdown.contains(r"\tag{A.1}\\"));
    assert!(display.markdown.contains(r"\tag{A.2}\end{aligned}"));
    assert!(display.markdown.contains(r"\qquad\tag{A.3}"));
    let prose_text = r"The result holds\.";
    let prose = display.markdown.find(prose_text).unwrap();
    let quote = display.tex_range(prose..prose + prose_text.len()).unwrap();
    assert_eq!(&tex[quote], "The result holds.");
    let reference_text = r"\(A\.1\)";
    let reference = display.markdown.rfind(reference_text).unwrap();
    let quote = display.tex_range(reference..reference + reference_text.len()).unwrap();
    assert_eq!(&tex[quote], r"\eqref{eq:bound}");
}

#[test]
fn manuscript_preview_maps_formulas_and_graphics_to_their_source() {
    let tex = "前文\r\n\r\n\\[\r\na^2 + b^2 = c^2\r\n\\]\r\n\r\n\\includegraphics[width=4cm]{figures/diagram}";
    let (display, graphics) = super::read_manuscript_preview(
        tex,
        &super::MathMacros::default(),
        super::ManuscriptText {
            resources: &Default::default(),
            labels: &Default::default(),
            references_heading: "References",
            references_empty: "No references",
        },
    );
    assert_eq!(graphics, ["figures/diagram"]);
    for (rendered, original) in [
        ("$$\na^2 + b^2 = c^2\n$$", "\\[\r\na^2 + b^2 = c^2\r\n\\]"),
        ("![diagram](fuzukue-tex-figure:0)", "\\includegraphics[width=4cm]{figures/diagram}"),
    ] {
        let start = display.markdown.find(rendered).unwrap();
        let range = display.tex_range(start..start + rendered.len()).unwrap();
        assert_eq!(&tex[range], original);
    }
}
