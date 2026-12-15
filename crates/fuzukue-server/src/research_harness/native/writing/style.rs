use std::sync::LazyLock;

use anyhow::{Context, Result};
use fancy_regex::Regex as FancyRegex;
use regex::Regex;
use serde::Deserialize;

use super::{read_toml, Harness, WritingCard};

#[derive(Deserialize)]
pub(super) struct PhraseRule {
    avoid: String,
    #[serde(rename = "use", default = "unknown_replacement")]
    replacement: String,
    section: Option<String>,
}

fn unknown_replacement() -> String {
    "?".to_owned()
}

pub(super) fn phrase_rules(h: &Harness) -> Result<Vec<PhraseRule>> {
    #[derive(Deserialize)]
    struct Style {
        #[serde(default)]
        phrase: Vec<PhraseRule>,
    }
    let path = h.root.join("style.toml");
    if path.exists() {
        Ok(read_toml::<Style>(&path)?.phrase)
    } else {
        Ok(Vec::new())
    }
}

pub(super) fn warnings(h: &Harness, cards: &[WritingCard]) -> Result<Vec<String>> {
    let mut warnings = Vec::new();
    for rule in phrase_rules(h)? {
        let regex = FancyRegex::new(&rule.avoid)
            .with_context(|| format!("style.toml: invalid phrase pattern {:?}", rule.avoid))?;
        for card in cards {
            let text = match rule.section.as_deref().filter(|section| !section.is_empty()) {
                Some(section) => prose(card.section(section)),
                None => card_prose(card),
            };
            for found in regex.find_iter(&text) {
                warnings.push(format!(
                    "PHRASE {}: \"{}\"; the exemplar writes: {}", card.id, found?.as_str(), rule.replacement
                ));
            }
        }
    }
    Ok(warnings)
}

fn card_prose(card: &WritingCard) -> String {
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^## .*$").unwrap());
    static OMIT: LazyLock<FancyRegex> = LazyLock::new(|| {
        FancyRegex::new(r"(?ms)^## (?:Shortcuts|Notes)\b.*?(?=^## |\z)").unwrap()
    });
    prose(&HEADING.replace_all(&OMIT.replace_all(&card.body, ""), ""))
}

fn prose(text: &str) -> String {
    static COMMENT: LazyLock<FancyRegex> =
        LazyLock::new(|| FancyRegex::new(r"(?m)(?<!\\)%.*$").unwrap());
    static BIBLIOGRAPHY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)\\begin\{thebibliography\}.*").unwrap());
    static MATH_ENV: LazyLock<FancyRegex> = LazyLock::new(|| {
        FancyRegex::new(r"(?s)\\begin\{(equation|align|gather|aligned|gathered|multline|eqnarray)\*?\}.*?\\end\{\1\*?\}").unwrap()
    });
    static DISPLAY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)\\\[.*?\\\]|\$\$.*?\$\$").unwrap());
    static INLINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\$[^$]*\$|\\\(.*?\\\)").unwrap());
    static REFERENCES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\\(?:[Cc]ref|eqref|ref|cite)(?:\[[^\]]*\])?\{[^}]*\}").unwrap()
    });
    static COMMANDS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\\[a-zA-Z]+\*?").unwrap());

    let text = COMMENT.replace_all(text, "");
    let text = BIBLIOGRAPHY.replace_all(&text, "");
    let text = MATH_ENV.replace_all(&text, " M ");
    let text = DISPLAY.replace_all(&text, " M ");
    let text = INLINE.replace_all(&text, " M ");
    let text = REFERENCES.replace_all(&text, " R ");
    COMMANDS.replace_all(&text, " ").replace(['{', '}', '~'], " ")
}

const MARKERS: &[&str] = &[
    r"\bgives?\b", r"\bwe have\b", r"\bwe obtain\b", r"\bit holds that\b", r"\bit follows\b",
    r"\bwe deduce\b", r"\bThen\b", r"\bHence\b", r"\bThus\b", r"\bTherefore\b", r"\bMoreover\b",
    r"\bFurthermore\b", r"\bSince\b", r"\bsuch that\b", r"\bsatisfying\b", r"\bthe following\b",
    r"\bcompletes the proof\b",
];

pub(super) fn compare(harness: &Harness, cards: &[WritingCard], args: &super::Args<'_>) -> Result<i32> {
    use std::collections::HashSet;
    use std::path::PathBuf;

    let width = args.get("-n").unwrap_or("3").parse::<usize>();
    let minimum = args.get("--min").unwrap_or("3").parse::<i64>();
    let (Ok(width), Ok(minimum)) = (width, minimum) else {
        eprintln!("-n requires a nonnegative integer and --min requires an integer");
        return Ok(2);
    };
    let paths = if args.pos.is_empty() {
        harness.cfg.get("exemplar").and_then(toml::Value::as_array).into_iter().flatten()
            .map(|entry| entry.as_str().context("exemplar entries must be file names")
                .map(|path| harness.root.join(path))).collect::<Result<Vec<_>>>()?
    } else {
        args.pos.iter().map(PathBuf::from).collect()
    };
    if paths.is_empty() {
        println!("no exemplar: name files on the command line or set exemplar = [...] in harness.toml");
        return Ok(1);
    }
    let exemplar = paths.iter().map(|path| super::read(path).map(|text| prose(&text)))
        .collect::<Result<Vec<_>>>()?.join("\n");
    let manuscript = cards.iter().map(card_prose).collect::<Vec<_>>().join("\n");
    let exemplar_words = exemplar.split_whitespace().count().max(1);
    let manuscript_words = manuscript.split_whitespace().count().max(1);
    let rules = phrase_rules(harness)?;
    let mut seen = HashSet::new();
    let patterns = rules.iter().map(|rule| rule.avoid.as_str()).chain(MARKERS.iter().copied())
        .filter(|pattern| seen.insert(*pattern));

    println!("words: exemplar {exemplar_words}, cards {manuscript_words}");
    println!("rate per 1000 words (exemplar / cards):");
    for pattern in patterns {
        let regex = FancyRegex::new(pattern).with_context(|| format!("invalid phrase pattern {pattern:?}"))?;
        let exemplar_count = regex.find_iter(&exemplar).try_fold(0, |count, found| found.map(|_| count + 1))?;
        let manuscript_count = regex.find_iter(&manuscript).try_fold(0, |count, found| found.map(|_| count + 1))?;
        let before = exemplar_count as f64 / exemplar_words as f64;
        let after = manuscript_count as f64 / manuscript_words as f64;
        let ratio = after / before;
        let flag = if manuscript_count > 0 && (exemplar_count == 0 || ratio <= 0.33 || ratio >= 3.0) { "  <--" } else { "" };
        let before = 1000.0 * exemplar_count as f64 / exemplar_words as f64;
        let after = 1000.0 * manuscript_count as f64 / manuscript_words as f64;
        println!("  {pattern:32} {before:5.1} / {after:5.1}{flag}");
    }
    let exemplar = grams(&exemplar, width);
    let manuscript = grams(&manuscript, width);
    let mut absent = manuscript.into_iter().filter(|(gram, count)| *count >= minimum && !exemplar.contains_key(gram))
        .map(|(gram, count)| (count, gram)).collect::<Vec<_>>();
    absent.sort_unstable_by(|a, b| b.cmp(a));
    println!("{width}-grams used at least {minimum} times in the cards and never in the exemplar:");
    for (count, gram) in absent.into_iter().take(60) {
        println!("  {count:3}  {gram}");
    }
    Ok(0)
}

fn grams(text: &str, width: usize) -> std::collections::HashMap<String, i64> {
    static BREAK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.;:]\s").unwrap());
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z][A-Za-z'-]*").unwrap());
    let mut counts = std::collections::HashMap::new();
    for sentence in BREAK.split(text) {
        let words = WORD.find_iter(sentence).map(|word| match word.as_str() {
            "M" | "R" => word.as_str().to_owned(),
            word => word.to_ascii_lowercase(),
        }).collect::<Vec<_>>();
        if width == 0 {
            *counts.entry(String::new()).or_insert(0) += words.len() as i64 + 1;
        } else {
            for group in words.windows(width) {
                if group.iter().filter(|word| matches!(word.as_str(), "M" | "R")).count() <= 1 {
                    *counts.entry(group.join(" ")).or_insert(0) += 1;
                }
            }
        }
    }
    counts
}
