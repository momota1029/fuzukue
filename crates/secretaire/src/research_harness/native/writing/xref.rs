use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use fancy_regex::Regex as FancyRegex;
use regex::Regex;

use super::{structure::Structure, WritingCard};

pub(super) static DISPLAY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)\\\[(.*?)\\\]").unwrap());
pub(super) static LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\label\{([^}]*)\}").unwrap());
pub(super) static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\tag\*?\{([^}]*)\}").unwrap());
pub(super) static REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\\(ref|eqref|Cref|cref)\{([^}]*)\}").unwrap());

pub(super) fn section_numbers(structure: &Structure) -> BTreeMap<&str, String> {
    let mut numbers = BTreeMap::new();
    let mut subsections = vec![0; structure.sections.len()];
    for (index, section) in structure.sections.iter().enumerate() {
        if section.numbered && !section.label.is_empty() {
            numbers.insert(section.label.as_str(), (index + 1).to_string());
        }
    }
    for item in &structure.items {
        if let Some(index) = item.section.filter(|&index| structure.sections[index].numbered) {
            if item.subsection.is_some() {
                subsections[index] += 1;
                if !item.label.is_empty() {
                    numbers.insert(&item.label, format!("{}.{}", index + 1, subsections[index]));
                }
            }
        }
    }
    numbers
}

pub(super) fn warnings(cards: &[WritingCard], structure: Option<&Structure>) -> Vec<String> {
    let mut warnings = Vec::new();
    let mut known = cards.iter().map(|card| card.id.clone()).collect::<HashSet<_>>();
    known.extend(cards.iter().filter(|card| card.is_fact()).map(WritingCard::label));
    for card in cards {
        for display in DISPLAY.captures_iter(&card.body) {
            let labels = LABEL.captures_iter(&display[1]).map(|label| {
                label.get(1).unwrap().as_str()
            }).collect::<Vec<_>>();
            known.extend(labels.iter().map(|label| label.to_string()));
            if labels.len() > 1 {
                warnings.push(format!(
                    "{}: one display carries several labels ({}); split it", card.id, labels.join(", ")
                ));
            }
        }
    }
    let mut texts = cards.iter().map(|card| (card.id.as_str(), card.body.as_str())).collect::<Vec<_>>();
    if let Some(structure) = structure {
        known.extend(section_numbers(structure).into_keys().map(str::to_owned));
        texts.extend(structure.sections.iter().map(|section| ("structure", section.title.as_str())));
        texts.extend(structure.items.iter().filter_map(|item| item.subsection.as_deref())
            .map(|heading| ("structure", heading)));
    }
    for (source, text) in texts {
        for number in hand_numbers(text) {
            warnings.push(format!("HANDNUM {source}: \"{number}\" is typed by hand; refer by label (\\Cref, \\eqref)"));
        }
        for reference in REFERENCE.captures_iter(text) {
            for label in reference[2].split(',').map(str::trim) {
                if !known.contains(label) {
                    warnings.push(format!("UNRESOLVED {source}: \\{}{{{label}}} matches no label", &reference[1]));
                }
            }
        }
    }
    warnings
}

fn hand_numbers(text: &str) -> Vec<String> {
    static DIGIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d").unwrap());
    static PARAGRAPH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\s*\n").unwrap());
    static BIBLIOGRAPHY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\[\d+\]").unwrap());
    static MATH: LazyLock<FancyRegex> = LazyLock::new(|| {
        FancyRegex::new(r"(?s)\$\$.*?\$\$|\$[^$]*\$|\\\[.*?\\\]|\\\(.*?\\\)|\\begin\{(equation|align|gather|multline)\*?\}.*?\\end\{\1\*?\}").unwrap()
    });
    static CITATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\[\]]*\]").unwrap());
    static HAND: LazyLock<FancyRegex> = LazyLock::new(|| FancyRegex::new(concat!(
        r"(?<![\w\\])(?:(?:Sections?|Subsections?|Theorems?|Lemmas?|Propositions?|Definitions?",
        r"|Corollar(?:y|ies)|Remarks?|Examples?|Equations?)(?:~|\s)+\d+(?:\.\d+)*",
        r"|\x{A7}+\s*\d+(?:\.\d+)*|\(\d+\.\d+\)",
        r"|(?:\x{5B9A}\x{7406}|\x{88DC}\x{984C}|\x{547D}\x{984C}|\x{5B9A}\x{7FA9})\s*\d+(?:\.\d+)*",
        r"|\x{7B2C}\s*\d+\s*\x{7BC0})"
    )).unwrap());

    let mut found = TAG.captures_iter(text).filter(|tag| DIGIT.is_match(&tag[1]))
        .map(|tag| format!("\\tag{{{}}}", &tag[1])).collect::<Vec<_>>();
    let paragraphs = PARAGRAPH.split(text).filter(|text| !BIBLIOGRAPHY.is_match(text))
        .collect::<Vec<_>>().join("\n\n");
    let text = MATH.replace_all(&paragraphs, " ");
    let text = CITATION.replace_all(&text, " ");
    found.extend(HAND.find_iter(text.as_ref()).filter_map(Result::ok).map(|m| m.as_str().replace('\n', " ")));
    found
}
