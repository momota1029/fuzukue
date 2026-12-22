//! Read the writing-harness order into a *derived* document. Keep metadata
//! and the Markdown source ranges separate from the printable manuscript.
//! Inputs are strings supplied by the project reader, never paths to open.
use super::*;
use crate::section_range;
use serde_json::{json, Value};

const LIMIT: usize = 4 * 1024 * 1024;

pub struct Manuscript {
    pub tex: String,
    /// One pair of UTF-8 offsets per part, including its TeX environment.
    pub boundaries: Vec<usize>,
    pub index: Value,
}

#[derive(Default, Deserialize)]
struct Options {
    language: Option<String>,
    title: Option<String>,
    author: Option<String>,
    abstract_card: Option<String>,
    appendix_title: Option<String>,
    ref_command: Option<String>,
    bibliography: Option<String>,
    preamble: Option<String>,
    macros: Option<String>,
}

fn safe_label(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 256
        && key
            .chars()
            .all(|c| c.is_alphanumeric() || "-_:.+/".contains(c))
}

fn heading(tex: &mut String, kind: &str, title: &str, label: Option<&str>) -> Result<()> {
    tex.push_str(&format!("\n\\{kind}{{{title}}}"));
    if let Some(name) = label.filter(|s| !s.is_empty()) {
        ensure!(safe_label(name), "見出しのラベルを確認してください");
        tex.push_str(&format!("\\label{{{name}}}"));
    }
    tex.push_str("\n\n");
    Ok(())
}

fn kind_name(kind: &str, ja: bool) -> &'static str {
    match (kind, ja) {
        ("definition", true) => "定義",
        ("theorem", true) => "定理",
        ("proposition", true) => "命題",
        ("lemma", true) => "補題",
        ("corollary", true) => "系",
        (_, true) => "注意",
        ("definition", false) => "Definition",
        ("theorem", false) => "Theorem",
        ("proposition", false) => "Proposition",
        ("lemma", false) => "Lemma",
        ("corollary", false) => "Corollary",
        (_, false) => "Remark",
    }
}

struct Source<'a> {
    text: &'a str,
    path: &'a str,
    start: usize,
}

mod reader;

struct Writer<'a> {
    sources: Map<String, Source<'a>>,
    labels: Map<String, String>,
    authors: Map<String, String>,
    command: &'a str,
    ja: bool,
    reader: reader::Reader,
    tex: String,
    boundaries: Vec<usize>,
    parts: Vec<Value>,
    notes: Vec<String>,
}

impl Writer<'_> {
    fn piece(&mut self, id: &str, part: &str, target: Option<&str>) -> Result<()> {
        let source = self.sources.get(id).context("参照先のカードがありません")?;
        let body = &source.text[source.start..];
        let range = if part == "Statement" || part == "Proof" {
            section_range(body, part).with_context(|| format!("{id} に {part} がありません"))?
        } else {
            let end = body
                .split_inclusive('\n')
                .take_while(|s| !matches!(s.trim_end(), "## Notes" | "## Shortcuts"))
                .map(str::len)
                .sum();
            0..end
        };
        let raw = &body[range.clone()];
        let text = raw.trim();
        ensure!(
            !text.is_empty(),
            "収録できる本文がありません ({id}, {part})"
        );
        ensure!(
            !text.contains(r"\end{document}") && !text.contains(r"\begin{document}"),
            "カード内に文書全体の区切りがあります ({id})"
        );
        let start = source.start + range.start + raw.len() - raw.trim_start().len();
        let line = 1 + source.text[..start].bytes().filter(|&c| c == b'\n').count();
        let mut excerpt = text.chars().take(96).collect::<String>();
        if text.len() > excerpt.len() {
            excerpt.push('…');
        }
        let excerpt = excerpt.split_whitespace().collect::<Vec<_>>().join(" ");
        self.parts.push(json!({
            "id":id,"path":source.path,"part":part,"proof_of":target,"line":line,
            "start":start,"end":start+text.len(),"excerpt":excerpt,
        }));
        let offset = self.tex.len();
        self.tex.push_str(text);
        self.reader.include(id, part, offset..self.tex.len());
        self.tex.push_str("\n\n");
        ensure!(
            self.tex.len() <= LIMIT,
            "カード本文の合計が 4 MiB を超えています"
        );
        Ok(())
    }

    fn proof(&mut self, card: &Card, mode: &str, deferred: bool) -> Result<()> {
        let id = &card.meta.id;
        let author = if mode == "fact" {
            None
        } else {
            self.authors.get(id).cloned()
        };
        if author.is_none() && !card.has_proof {
            self.notes.push(format!("証明の本文なし: {id}"));
            return Ok(());
        }
        if mode == "author" && author.is_none() {
            self.notes
                .push(format!("著者の証明がなく Proof を使用: {id}"));
        }
        self.boundaries.push(self.tex.len());
        self.tex.push_str(r"\begin{proof}");
        if deferred {
            let label = self
                .labels
                .get(id)
                .context("証明の対象は主張のカードにしてください")?;
            let name = kind_name(&card.meta.kind, self.ja);
            let head = if self.ja {
                if self.command == "ref" {
                    format!("{name}\\ref{{{label}}}の証明")
                } else {
                    format!("\\{}{{{label}}}の証明", self.command)
                }
            } else {
                format!("Proof of {name}~\\ref{{{label}}}")
            };
            self.tex.push_str(&format!("[{{{head}}}]"));
        }
        self.tex.push('\n');
        if let Some(author) = author {
            self.piece(&author, "author", Some(id))?;
        } else {
            self.piece(id, "Proof", Some(id))?;
        }
        self.tex.push_str("\\end{proof}\n\n");
        self.boundaries.push(self.tex.len());
        Ok(())
    }

    fn item(&mut self, card: &Card, mode: Option<&str>) -> Result<()> {
        let meta = &card.meta;
        let id = &meta.id;
        if meta.kind == "explanation" {
            if meta.role.as_deref() != Some("proof") {
                self.boundaries.push(self.tex.len());
                self.piece(id, "body", None)?;
                self.boundaries.push(self.tex.len());
            }
            return Ok(());
        }
        let title = if meta.title.is_empty() {
            String::new()
        } else {
            format!("[{{{}}}]", meta.title)
        };
        self.boundaries.push(self.tex.len());
        self.tex.push_str(&format!(
            "\\begin{{{}}}{title}\\label{{{}}}\n",
            meta.kind,
            self.labels.get(id).context("主張のラベルがありません")?
        ));
        self.piece(id, "Statement", None)?;
        self.tex.push_str(&format!("\\end{{{}}}\n\n", meta.kind));
        self.boundaries.push(self.tex.len());
        if !matches!(meta.kind.as_str(), "definition" | "remark") {
            match mode {
                Some("omit" | "later" | "appendix") => (),
                _ => self.proof(card, mode.unwrap_or("auto"), false)?,
            }
        }
        Ok(())
    }
}

/// Assemble a single reading order, keeping unplaced cards and private
/// working sections in Markdown. No file or command comes from the TOML.
pub fn manuscript(
    sources: &Map<String, String>,
    structure: &str,
    config: Option<&str>,
    preamble: Option<&str>,
    macros: Option<&str>,
) -> Result<Manuscript> {
    let opts: Options = toml::from_str(config.unwrap_or(""))?;
    let ja = opts.language.as_deref().unwrap_or("en").starts_with("ja");
    let command = match opts.ref_command.as_deref() {
        Some(c @ ("Cref" | "cref" | "ref" | "autoref")) => c,
        _ => "ref",
    };
    let mut writer = Writer {
        sources: Map::new(),
        labels: Map::new(),
        authors: Map::new(),
        command,
        ja,
        reader: reader::Reader::default(),
        tex: String::new(),
        boundaries: vec![],
        parts: vec![],
        notes: vec![],
    };
    let mut documents = Map::new();
    let mut kinds = Set::new();
    for (path, text) in sources {
        let card = Card::parse(text).with_context(|| format!("カードを読めません ({path})"))?;
        let meta = &card.meta;
        let id = &meta.id;
        ensure!(
            !documents.contains_key(id),
            "カード ID が重複しています ({id})"
        );
        if meta.kind != "explanation" {
            kinds.insert(meta.kind.clone());
            let label = meta
                .label
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("card:{id}"));
            ensure!(
                safe_label(&label),
                "カードのラベルを確認してください ({id})"
            );
            for key in std::iter::once(id).chain((&label != id).then_some(&label)) {
                ensure!(
                    writer.labels.insert(key.clone(), label.clone()).is_none(),
                    "カードのラベルと ID が重複しています ({id})"
                );
            }
        } else if meta.role.as_deref() == Some("proof") {
            for target in &meta.explains {
                ensure!(
                    writer.authors.insert(target.clone(), id.clone()).is_none(),
                    "著者の証明が複数あります ({target})"
                );
            }
        }
        writer.sources.insert(
            id.clone(),
            Source {
                path,
                text,
                start: card.body_start,
            },
        );
        documents.insert(id.clone(), card);
    }
    let order = analyze(&documents, Some(structure), config)?;
    let layout: order::Structure = serde_yaml::from_str(structure)?;
    let name = layout
        .title
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(opts.title.as_deref())
        .unwrap_or("Draft");
    let pre = preamble.unwrap_or("").trim_start_matches('\u{feff}');
    ensure!(
        !pre.contains(r"\begin{document}") && !pre.contains(r"\end{document}"),
        "preamble.tex に本文が含まれています"
    );
    if !pre.contains(r"\documentclass") {
        writer.tex.push_str(if ja {
            "\\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}\n"
        } else {
            "\\documentclass[11pt]{amsart}\n"
        });
        writer
            .tex
            .push_str("\\usepackage{amsmath,amsthm,amssymb,mathtools}\n");
    }
    for (configured, name, present) in [
        (opts.preamble.as_deref(), "preamble.tex", preamble.is_some()),
        (opts.macros.as_deref(), "macros.tex", macros.is_some()),
    ] {
        if configured
            .is_some_and(|s| !s.is_empty() && (!present || s.trim_start_matches("./") != name))
        {
            writer.notes.push(format!(
                "設定された {name} を読み込めません。原稿と同じ場所の固定名だけを使用します"
            ));
        }
    }
    let mut inserted = false;
    let defs = macros.unwrap_or("").trim_start_matches('\u{feff}');
    ensure!(
        !defs.contains(r"\begin{document}") && !defs.contains(r"\end{document}"),
        "macros.tex に本文が含まれています"
    );
    for line in pre.lines() {
        let input = line.split('%').next().unwrap_or("").trim();
        if matches!(
            input,
            r"\input{macros}"
                | r"\input{macros.tex}"
                | r"\input{./macros.tex}"
                | r"\input{./macros}"
        ) {
            if macros.is_none() {
                writer
                    .notes
                    .push("preamble.tex から参照する macros.tex がありません".into());
            } else if !inserted {
                writer.tex.push_str(defs);
                writer.tex.push('\n');
            }
            inserted = true;
        } else {
            writer.tex.push_str(line);
            writer.tex.push('\n');
        }
    }
    if !inserted && !defs.is_empty() {
        writer.tex.push_str(defs);
        writer.tex.push('\n');
    }
    // The harness uses one theorem counter per section, even in decks
    // which contain only definitions or lemmas. Keep any custom declarations.
    if !kinds.is_empty() {
        kinds.remove("theorem");
        for kind in std::iter::once("theorem").chain(kinds.iter().map(String::as_str)) {
            if writer.tex.contains(&format!("\\newtheorem{{{kind}}}"))
                || writer.tex.contains(&format!("\\newtheorem*{{{kind}}}"))
            {
                continue;
            }
            let title = kind_name(kind, ja);
            if kind == "theorem" {
                writer
                    .tex
                    .push_str(&format!("\\newtheorem{{theorem}}{{{title}}}[section]\n"));
            } else {
                writer
                    .tex
                    .push_str(&format!("\\newtheorem{{{kind}}}[theorem]{{{title}}}\n"));
            }
        }
    }
    if !writer.tex.contains(r"\title") {
        heading(&mut writer.tex, "title", name, None)?;
    }
    if !writer.tex.contains(r"\author") {
        heading(
            &mut writer.tex,
            "author",
            opts.author.as_deref().unwrap_or(""),
            None,
        )?;
    }
    if !writer.tex.contains(r"\date") {
        writer.tex.push_str("\\date{}\n");
    }
    writer.tex.push_str("\\begin{document}\n");
    if let Some(id) = &opts.abstract_card {
        let card = documents
            .get(id)
            .context("abstract_card のカードがありません")?;
        ensure!(
            card.meta.kind == "explanation",
            "abstract_card は説明カードにしてください"
        );
        writer.boundaries.push(writer.tex.len());
        writer.tex.push_str("\\begin{abstract}\n");
        writer.piece(id, "abstract", None)?;
        writer.tex.push_str("\\end{abstract}\n");
        writer.boundaries.push(writer.tex.len());
    }
    writer.tex.push_str("\\maketitle\n\n");
    let appendix_title = opts.appendix_title.as_deref().unwrap_or(if ja {
        "後置した証明"
    } else {
        "Deferred proofs"
    });
    let mut deferred = vec![];
    for (i, section) in layout
        .sections
        .iter()
        .enumerate()
        .map(|(i, s)| (Some(i), &s.items))
        .chain(std::iter::once((None, &layout.appendix)))
    {
        if i.is_none() && section.is_empty() && deferred.is_empty() {
            break;
        }
        let mut printed = false;
        for item in section {
            let value = |key: &str| item.get(key).and_then(|v| v.as_str());
            let id = value("proof_of").or(value("card")).or(item.as_str());
            if id.is_some() && id == opts.abstract_card.as_deref() {
                continue;
            }
            if !printed {
                printed = true;
                if let Some(i) = i {
                    let s = &layout.sections[i];
                    writer.reader.start(Some(i));
                    heading(
                        &mut writer.tex,
                        if s.numbered == Some(false) {
                            "section*"
                        } else {
                            "section"
                        },
                        &s.title,
                        s.label.as_deref().filter(|_| s.numbered != Some(false)),
                    )?;
                } else {
                    writer.tex.push_str("\\appendix\n");
                    if value("section").is_none() {
                        writer.reader.start(None);
                        heading(&mut writer.tex, "section", appendix_title, None)?;
                    }
                }
            }
            if let Some(name) = value("subsection") {
                heading(&mut writer.tex, "subsection", name, value("label"))?;
            } else if let Some(name) = value("section") {
                writer.reader.start(i);
                heading(&mut writer.tex, "section", name, value("label"))?;
            } else {
                let id = id.context("カード ID がありません")?;
                let card = documents.get(id).context("読順のカードが見つかりません")?;
                if value("proof_of").is_some() || value("proof").is_some() {
                    ensure!(
                        matches!(
                            card.meta.kind.as_str(),
                            "theorem" | "lemma" | "proposition" | "corollary"
                        ),
                        "証明を指定できないカードです ({id})"
                    );
                }
                if value("proof_of").is_some() {
                    writer.proof(card, "auto", true)?;
                } else {
                    writer.item(card, value("proof"))?;
                    if value("proof") == Some("appendix") {
                        deferred.push(card);
                    }
                }
            }
            ensure!(
                writer.tex.len() <= LIMIT,
                "カード本文の合計が 4 MiB を超えています"
            );
        }
        if i.is_none() && !deferred.is_empty() {
            if !printed {
                writer.tex.push_str("\\appendix\n");
                writer.reader.start(None);
                heading(&mut writer.tex, "section", appendix_title, None)?;
            }
            for card in deferred.drain(..) {
                writer.proof(card, "auto", true)?;
            }
        }
    }
    ensure!(
        !writer.parts.is_empty(),
        "structure.yaml の読順に本文がありません"
    );
    if opts.bibliography.as_deref().is_some_and(|s| !s.is_empty()) {
        writer
            .notes
            .push("外部の文献ファイルは取り込んでいません".into());
    }
    writer.tex.push_str("\\end{document}\n");
    writer.tex = writer.reader.render(
        &writer.tex,
        &mut writer.boundaries,
        &documents,
        &writer.labels,
        writer.command,
    )?;
    let shown = writer
        .parts
        .iter()
        .filter_map(|v| v["id"].as_str())
        .collect::<Set<_>>();
    let mut records = vec![];
    for e in order {
        let id = &e.id;
        let m = &documents[id].meta;
        records.push(json!({
            "id":id,"path":writer.sources[id].path,"kind":m.kind,"status":m.status,"role":m.role,
            "label":writer.labels.get(id),"requires":m.requires,"explains":m.explains,"lean":m.lean,
            "section":e.section,"position":e.position,"proof":e.proof,"proof_position":e.proof_position,
            "warnings":e.warnings,"printed":shown.contains(id.as_str()),
            "anchors":m.anchors,"fingerprint":documents[id].fingerprint
        }));
    }
    let index = json!({"version":1,"cards":records,"printed":shown.len(),"parts":writer.parts,"notes":writer.notes});
    Ok(Manuscript {
        tex: writer.tex,
        boundaries: writer.boundaries,
        index,
    })
}
