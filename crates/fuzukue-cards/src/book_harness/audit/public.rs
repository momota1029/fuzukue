//! Rebuild the reader-facing digest. The private file and the version reviewed
//! for release intentionally have different fields, headings and links.
use super::*;
use std::sync::LazyLock;

const FIELDS: &[&str] = &[
    "id",
    "kind",
    "title",
    "env",
    "label",
    "legacy",
    "requires",
    "proves",
    "index",
    "formula_index",
    "source_attribution",
    "reader_include",
];

fn headings(card: &review::Item) -> Result<Vec<&'static str>> {
    let meta = &card.meta;
    if let Some(include) = meta.get("reader_include") {
        let (key, fields) = match card.kind() {
            "A3" => ("plan", vec!["証明の概略", "方針", "段階"]),
            "A6" => ("scope", vec!["規約", "適用範囲"]),
            _ => bail!("unexpected reader_include"),
        };
        ensure!(
            include == &json!([key]) && !card.field(key).is_empty() && meta["legacy"] != true,
            "invalid reader_include"
        );
        return Ok(fields);
    }
    if meta["legacy"] == true && !card.field("body").is_empty() {
        return Ok(vec!["本文"]);
    }
    Ok(match card.kind() {
        "A1" => vec!["定義", "記法"],
        "A2" => vec!["仮定", "結論", "使いどころ"],
        "A3" => vec!["証明の概略", "段階"],
        "A4" => vec!["設定", "確認"],
        "A5" => vec!["問", "解答"],
        "A6" if meta["id"] == "conv-set-proof-writing" => vec!["規約", "適用範囲"],
        "A6" => vec!["規約"],
        "B5" => vec!["問いと終点", "前提とする既知事実", "規約", "想定する読者"],
        kind @ ("B1" | "B2" | "B3" | "B4") => {
            let names = [
                "問い",
                "なぜ自然か",
                "次に導くもの",
                "済んだこと",
                "足りないこと",
                "次にすること",
                "後で示すこと",
                "今は使わない旨",
                "確立したこと",
                "残ったこと",
                "本文",
            ];
            let mut keys = Vec::new();
            for (heading, _) in crate::markdown::card_sections(&card.body) {
                if let Some(key) = review::section_key(kind, heading) {
                    let title = names
                        .iter()
                        .find(|title| review::section_key(kind, title) == Some(key))
                        .context("unknown public heading")?;
                    if !keys.contains(title) {
                        keys.push(*title);
                    }
                }
            }
            keys
        }
        _ => bail!("not a reader card"),
    })
}

fn prose(text: &str) -> Result<String> {
    static BY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[by:\s*([^\]]+)\]").unwrap());
    static LINKS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\[\[([a-z][a-z0-9-]*)(?:\|([^\]\n]+))?\]\]").unwrap());
    // The formula syntax allows a numbered or starred environment, whose
    // closing name must match. A reference inside it is TeX, not a card.
    static MATH: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
        fancy_regex::Regex::new(
        r"(?s)\\\[.*?\\\]|\$\$.*?\$\$|\\begin\{((?:equation|align|gather|multline)\*?)\}.*?\\end\{\1\}|\\\(.*?\\\)|(?<!\\)\$[^$\n]+?(?<!\\)\$"
    ).unwrap()
    });
    let rendered = BY.replace_all(text, |c: &regex::Captures<'_>| {
        let ids = c[1].split(',').map(str::trim).collect::<Vec<_>>();
        if !ids
            .iter()
            .all(|id| valid_id(id) && id.as_bytes()[0].is_ascii_lowercase())
        {
            return c[0].to_owned();
        }
        format!(
            "（{}）",
            ids.iter()
                .map(|id| format!("[{id}](./{id}.md)"))
                .collect::<Vec<_>>()
                .join("、")
        )
    });
    if !rendered.contains("[[") {
        return Ok(rendered.into_owned());
    }
    let spans = MATH
        .find_iter(&*rendered)
        .map(|m| m.map(|m| m.range()))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut i = 0;
    Ok(LINKS
        .replace_all(&rendered, |c: &regex::Captures<'_>| {
            let at = c.get(0).unwrap().start();
            while i < spans.len() && spans[i].end <= at {
                i += 1;
            }
            if i < spans.len() && spans[i].contains(&at) {
                return c[0].to_owned();
            }
            format!(
                "[{}](./{}.md)",
                c.get(2).map_or(&c[1], |m| m.as_str()),
                &c[1]
            )
        })
        .into_owned())
}

pub(super) fn version(book: &review::Book, id: &str) -> Result<String> {
    Ok(digest(markdown(book, id)?.as_bytes()))
}

pub(super) fn markdown(book: &review::Book, id: &str) -> Result<String> {
    let card = book.items.get(id).context("unknown public card")?;
    // Preserve mapping order inside index and source attribution fields.
    let source = book
        .route
        .metadata
        .get(id)
        .context("missing reader metadata")?;
    let mut meta = serde_yaml::Mapping::new();
    for &key in FIELDS {
        if let Some(value) = source.get(key) {
            meta.insert(serde_yaml::Value::String(key.into()), value.clone());
        }
    }
    let mut sections = Vec::new();
    for title in headings(card)? {
        let key = review::section_key(card.kind(), title).context("invalid public heading")?;
        if let Some(text) = card.sections.get(key) {
            sections.push(format!("## {title}\n\n{}", prose(text)?));
        }
    }
    let markdown = format!(
        "---\n{}---\n{}",
        serde_yaml::to_string(&meta)?,
        sections.join("\n\n")
    );
    Ok(markdown)
}
