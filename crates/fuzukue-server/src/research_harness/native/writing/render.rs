use std::fmt::Write as _;
use std::sync::LazyLock;

use anyhow::{ensure, Result};
use fancy_regex::Regex;

use super::paper::{kind_name, replace_bare, Paper};
use super::structure::{Item, Structure};
use super::{locale, read, resolve, xref, yaml_display, Harness, WritingCard};

const THEOREMS: &str = r"\theoremstyle{plain}
\newtheorem{theorem}{Theorem}[section]
\newtheorem{proposition}[theorem]{Proposition}
\newtheorem{lemma}[theorem]{Lemma}
\newtheorem{corollary}[theorem]{Corollary}
\theoremstyle{definition}
\newtheorem{definition}[theorem]{Definition}
\theoremstyle{remark}
\newtheorem{remark}[theorem]{Remark}
";

pub(super) fn render(
    harness: &Harness, cards: &[WritingCard], structure: &Structure,
    output: &str, sections: Option<i64>, source: &str,
) -> Result<()> {
    let (path, text) = document(harness, cards, structure, output, sections)?;
    let stamp = format!("tex:{}", path.file_name().unwrap_or_default().to_string_lossy());
    harness.publish(&path, &stamp, &text, source, sections)
}

pub(super) fn document(
    harness: &Harness, cards: &[WritingCard], structure: &Structure, output: &str, sections: Option<i64>,
) -> Result<(std::path::PathBuf, String)> {
    let output = if output.is_empty() { "cards.tex" } else { output };
    let target = std::path::Path::new(output);
    ensure!(!target.file_name().is_some_and(|name| name.eq_ignore_ascii_case("main.tex")),
        "refusing to write main.tex: it would clash with a hand-written root; choose another name");
    ensure!(target.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("tex")), "expected a .tex output");
    let directory = harness.path("paper_dir", "paper");
    let path = super::editor::scoped(&directory, target)?;
    let destination = resolve(&path)?;
    for (key, default) in [("preamble", ""), ("macros", "macros.tex"), ("bibliography", "")] {
        ensure!(destination != resolve(&harness.path(key, default))?, "refusing to overwrite {key}");
    }
    let paper = Paper::new(cards, structure);
    let lang = harness.language();
    let ref_command = harness.setting("ref_command", "ref");
    let mut facts = cards.iter().filter(|card| card.is_fact()).collect::<Vec<_>>();
    facts.sort_by_key(|card| std::cmp::Reverse(card.id.len()));
    let references = |text: &str| link_refs(text, &facts, ref_command);
    let mut body = Vec::new();
    let mut previous = None;
    let abstract_id = harness.setting("abstract_card", "");
    for item in &structure.items {
        let section = item.section;
        if sections.is_some_and(|limit| section.is_none_or(|section| section as i64 >= limit)) {
            continue;
        }
        let heading = item.heading();
        let card = paper.cards.get(item.id.as_str()).copied();
        if heading.is_none() && (card.is_none() || item.id == abstract_id) {
            continue;
        }
        if previous != Some(section) {
            let header = if let Some(index) = section {
                let section = &structure.sections[index];
                let title = heading_tex(&paper, &section.title);
                let star = if section.numbered { "" } else { "*" };
                let label = if section.numbered { label_tex(&section.label) } else { String::new() };
                format!("\\section{star}{{{title}}}{label}\n")
            } else {
                let title = harness.setting("appendix_title", "Deferred proofs");
                format!("\\appendix\n\\section{{{title}}}\n")
            };
            body.push(header);
            previous = Some(section);
        }
        if let Some(heading) = heading {
            body.push(format!("\\subsection{{{}}}{}\n", heading_tex(&paper, heading), label_tex(&item.label)));
        } else if let Some(card) = card {
            body.push(render_card(&paper, item, card, lang, ref_command, &references));
        }
    }

    let mut text = preamble(harness, harness.title(Some(structure), "Draft"))?;
    text.push_str("\\begin{document}\n");
    if let Some(card) = paper.cards.get(abstract_id) {
        writeln!(text, "\\begin{{abstract}}\n{}\n\\end{{abstract}}", references(card.body.trim()))?;
    }
    text.push_str("\\maketitle\n\n");
    text.push_str(&paper.tag_displays(&body.join("\n"), true));
    if !harness.setting("bibliography", "").is_empty() {
        let bibliography = resolve(&harness.path("bibliography", ""))?.with_extension("");
        writeln!(text, "\n\\bibliographystyle{{amsplain}}\n\\bibliography{{{}}}", super::portable_path(&bibliography))?;
    }
    text.push_str("\\end{document}\n");
    Ok((path, text))
}

fn preamble(harness: &Harness, title: &str) -> Result<String> {
    if !harness.setting("preamble", "").is_empty() {
        return Ok(format!("{}\n", read(&harness.path("preamble", ""))?.trim_end()));
    }
    let lang = harness.language();
    ensure!(
        matches!(lang, "en" | "ja"),
        "no built-in preamble for language '{lang}'; set preamble = \"FILE\" in harness.toml"
    );
    let head = locale(lang)["preamble"].as_str().unwrap();
    let macros = harness.path("macros", "macros.tex");
    let extra = if !harness.setting("macros", "").is_empty() || macros.exists() { read(&macros)? } else { String::new() };
    let author = harness.setting("author", "");
    Ok(format!("{head}\n{THEOREMS}\n{extra}\n\\title{{{title}}}\n\\author{{{author}}}\n\\date{{\\today}}\n"))
}

fn label_tex(label: &str) -> String {
    if label.is_empty() { String::new() } else { format!("\\label{{{label}}}") }
}

fn heading_tex(paper: &Paper<'_>, title: &str) -> String {
    if xref::REFERENCE.is_match(title) {
        format!("\\texorpdfstring{{{title}}}{{{}}}", paper.plain_refs(title))
    } else {
        title.to_owned()
    }
}

fn link_refs(text: &str, facts: &[&WritingCard], command: &str) -> String {
    static LABEL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?<![{A-Za-z0-9_:-])([a-z]+:[a-z0-9-]+)(?![A-Za-z0-9_}-])").unwrap()
    });
    let mut text = LABEL.replace_all(text, |found: &fancy_regex::Captures<'_, str>| {
        let label = &found[1];
        if facts.iter().any(|card| card.label() == label) {
            format!("\\{command}{{{label}}}")
        } else {
            label.to_owned()
        }
    }).into_owned();
    for card in facts {
        text = replace_bare(
            &text, &card.id, "{A-Za-z0-9_:\\-", "A-Za-z0-9_}\\-", &format!("\\{command}{{{}}}", card.label()),
        );
    }
    text
}

fn render_card(
    paper: &Paper<'_>, item: &Item, card: &WritingCard, lang: &str, ref_command: &str,
    references: &impl Fn(&str) -> String,
) -> String {
    let (id, kind) = (&card.id, &card.kind);
    if kind == "explanation" {
        return if card.text("role", "") == "proof" { String::new() } else { format!("% card {id}\n{}\n", card.body.trim()) };
    }
    let label = card.label();
    let fact_proof = || references(&paper.external_steps(&paper.fact_proof(card)));
    if item.proof_only {
        let body = paper.author_proof(card).map_or_else(fact_proof, |text| text.trim().to_owned());
        let name = kind_name(kind);
        let head = if lang == "ja" {
            let locale = locale("ja");
            let name = if ref_command == "ref" { locale["kinds"].get(kind.as_str()).and_then(toml::Value::as_str).unwrap_or("") } else { "" };
            format!("{name}\\{ref_command}{{{label}}}{}", locale["of_proof"].as_str().unwrap())
        } else {
            format!("Proof of {name}~\\ref{{{label}}}")
        };
        return format!("% proof of {id}\n\\begin{{proof}}[{{{head}}}]\n{body}\n\\end{{proof}}\n");
    }

    let title = card.text("title", "");
    let title = if title.is_empty() { String::new() } else { format!("[{{{title}}}]") };
    let statement = references(&paper.external_steps(card.section("Statement")));
    let status = yaml_display(card.get("status"));
    let mut tex = format!("% card {id} ({status})\n\\begin{{{kind}}}{title}\\label{{{label}}}\n{statement}\n\\end{{{kind}}}\n");
    if card.is_proposition() {
        let mode = paper.proof_mode(item);
        match (mode, paper.author_proof(card)) {
            ("author", Some(body)) => tex.push_str(&format!("\\begin{{proof}}\n{}\n\\end{{proof}}\n", body.trim())),
            ("fact" | "author", _) if !card.section("Proof").is_empty() => {
                tex.push_str(&format!("% agent reference proof ({id})\n\\begin{{proof}}\n{}\n\\end{{proof}}\n", fact_proof()));
            }
            ("appendix", _) => tex.push_str("\\noindent\\emph{Proof in the appendix.}\n"),
            _ => {}
        }
    }
    tex
}
