use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use fancy_regex::Regex as FancyRegex;
use regex::{Captures, Regex};

use super::structure::{Item, Structure};
use super::{xref, WritingCard};

pub(super) fn kind_name(kind: &str) -> &str {
    match kind {
        "definition" => "Definition",
        "lemma" => "Lemma",
        "proposition" => "Proposition",
        "theorem" => "Theorem",
        "corollary" => "Corollary",
        "remark" => "Remark",
        _ => kind,
    }
}

pub(super) struct Paper<'a> {
    pub cards: HashMap<&'a str, &'a WritingCard>,
    pub numbers: HashMap<&'a str, String>,
    pub number_order: Vec<&'a str>,
    pub equations: BTreeMap<String, String>,
    pub targets: BTreeMap<String, Target>,
    author_proofs: HashMap<&'a str, &'a WritingCard>,
    stepped: HashSet<&'a str>,
}

pub(super) struct Target {
    pub kind: &'static str,
    pub number: String,
    pub anchor: String,
}

impl<'a> Paper<'a> {
    pub fn new(cards: &'a [WritingCard], structure: &Structure) -> Self {
        let mut paper = Self {
            cards: cards.iter().map(|card| (card.id.as_str(), card)).collect(),
            author_proofs: cards.iter().filter(|card| card.kind == "explanation" && card.text("role", "") == "proof")
                .flat_map(|card| card.declared("explains").map(move |target| (target, card))).collect(),
            numbers: HashMap::new(),
            number_order: Vec::new(),
            equations: BTreeMap::new(),
            targets: xref::section_numbers(structure).into_iter().map(|(label, number)| {
                let anchor = format!("sec-{}", number.replace('.', "-"));
                (label.to_owned(), Target { kind: "Section", number, anchor })
            }).collect(),
            stepped: stepped_ids(cards),
        };
        let mut previous = None;
        let (mut fact_count, mut equation_count) = (0, 0);
        for item in &structure.items {
            let Some(&card) = paper.cards.get(item.id.as_str()) else { continue };
            if previous != Some(item.section) {
                previous = Some(item.section);
                (fact_count, equation_count) = (0, 0);
            }
            let section = item.section.map(|section| (section + 1).to_string()).unwrap_or_else(|| "A".to_owned());
            if card.is_fact() && !item.proof_only {
                fact_count += 1;
                if paper.numbers.insert(&card.id, format!("{section}.{fact_count}")).is_none() {
                    paper.number_order.push(&card.id);
                }
            }
            let texts = if card.kind == "explanation" {
                if card.text("role", "") == "proof" { Vec::new() } else { vec![card.body.as_str()] }
            } else if item.proof_only {
                vec![paper.proof_source(card)]
            } else {
                let mut texts = vec![card.section("Statement")];
                if card.is_proposition() {
                    match paper.proof_mode(item) {
                        "fact" => texts.push(card.section("Proof")),
                        "author" => texts.push(paper.proof_source(card)),
                        _ => {}
                    }
                }
                texts
            };
            for text in texts {
                for display in xref::DISPLAY.captures_iter(text) {
                    let body = &display[1];
                    let Some(label) = xref::LABEL.captures(body) else { continue };
                    let number = xref::TAG.captures(body).map_or_else(|| {
                        equation_count += 1;
                        format!("{section}.{equation_count}")
                    }, |tag| tag[1].to_owned());
                    let anchor = if item.proof_only { format!("{}-proof", card.id) } else { card.id.clone() };
                    paper.targets.insert(label[1].to_owned(), Target { kind: "Equation", number: number.clone(), anchor });
                    paper.equations.insert(label[1].to_owned(), number);
                }
            }
        }
        paper
    }

    pub fn proof_mode<'b>(&self, item: &'b Item) -> &'b str {
        if item.proof.is_empty() {
            if self.author_proofs.contains_key(item.id.as_str()) { "author" } else { "fact" }
        } else {
            &item.proof
        }
    }

    fn proof_source(&self, card: &'a WritingCard) -> &'a str {
        self.author_proofs.get(card.id.as_str()).map_or_else(|| card.section("Proof"), |proof| proof.body.as_str())
    }

    pub fn author_proof(&self, card: &WritingCard) -> Option<&'a str> {
        self.author_proofs.get(card.id.as_str()).map(|proof| proof.body.as_str())
    }

    pub fn fact_proof(&self, card: &WritingCard) -> String {
        proof_display(card.section("Proof"), self.stepped.contains(card.id.as_str()))
    }

    pub fn external_steps(&self, text: &str) -> String {
        let lang = super::locale("ja");
        external_step().replace_all(text, |reference: &Captures<'_>| {
            if !self.stepped.contains(&reference[1]) {
                return reference[0].to_owned();
            }
            let description = reference[2].trim_end();
            let separator = if description.contains(lang["of_proof"].as_str().unwrap()) {
                lang["join_step"].as_str().unwrap()
            } else {
                " "
            };
            format!("{}{description}{separator}Step {}", &reference[1], &reference[3])
        }).into_owned()
    }

    pub fn plain_refs(&self, heading: &str) -> String {
        let references = split_refs(heading);
        xref::REFERENCE.replace_all(&references, |reference: &Captures<'_>| {
            let label = &reference[2];
            for id in self.number_order.iter().rev() {
                let card = self.cards[id];
                if card.label() == label {
                    return reference_text(&reference[1], kind_name(&card.kind), &self.numbers[id]);
                }
            }
            self.targets.get(label).map_or_else(|| reference[0].to_owned(), |target| {
                reference_text(&reference[1], target.kind, &target.number)
            })
        }).into_owned()
    }

    pub fn tag_displays(&self, text: &str, tex: bool) -> String {
        xref::DISPLAY.replace_all(text, |display: &Captures<'_>| {
            let body = &display[1];
            let label = xref::LABEL.captures(body);
            let numbered = label.as_ref().and_then(|label| self.equations.get(&label[1]).map(|number| (&label[1], number)));
            match numbered {
                Some((label, number)) if !xref::TAG.is_match(body) => {
                    let body = xref::LABEL.replace_all(body, "");
                    let label = if tex { format!("\\label{{{label}}}") } else { String::new() };
                    format!("\\[{}\n\\tag{{{number}}}{label}\n\\]", body.trim_end())
                }
                _ if !tex => format!("\\[{}\\]", xref::LABEL.replace_all(body, "")),
                _ => display[0].to_owned(),
            }
        }).into_owned()
    }
}

pub(super) fn split_refs(text: &str) -> String {
    xref::REFERENCE.replace_all(text, |reference: &Captures<'_>| {
        let labels = reference[2].split(',').map(str::trim).filter(|label| !label.is_empty())
            .map(|label| format!("\\{}{{{label}}}", &reference[1])).collect::<Vec<_>>();
        match labels.as_slice() {
            [] => reference[0].to_owned(),
            [one] => one.clone(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
        }
    }).into_owned()
}

pub(super) fn reference_text(command: &str, kind: &str, number: &str) -> String {
    match command {
        "ref" => number.to_owned(),
        "eqref" => format!("({number})"),
        _ => {
            let noun = if command == "cref" { kind.to_lowercase() } else { kind.to_owned() };
            if kind == "Equation" { format!("{noun} ({number})") } else { format!("{noun} {number}") }
        }
    }
}

static STEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\((\d+)\)[ \t]*").unwrap());
static STEP_NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\((\d+)\)").unwrap());
static STEP_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\((\d+)\)").unwrap());
static INLINE_STEP: LazyLock<FancyRegex> =
    LazyLock::new(|| FancyRegex::new(r"(?<=[^\n])\((\d+)\)").unwrap());
static MATH: LazyLock<FancyRegex> = LazyLock::new(|| {
    FancyRegex::new(r"(?s)\$\$.*?\$\$|\$[^$]*\$|\\\[.*?\\\]|\\begin\{(equation|align|gather|multline)\*?\}.*?\\end\{\1\*?\}").unwrap()
});

fn external_step() -> &'static Regex {
    static EXTERNAL: LazyLock<Regex> = LazyLock::new(|| {
        let prefix = regex::escape(super::locale("ja")["of_proof"].as_str().unwrap());
        Regex::new(&format!(r"([a-z][a-z0-9-]*)([ \t]*(?:{prefix}|proof)[ \t]*)\((\d+)\)")).unwrap()
    });
    &EXTERNAL
}

fn stepped_ids(cards: &[WritingCard]) -> HashSet<&str> {
    let mut external = HashMap::<&str, HashSet<&str>>::new();
    for card in cards {
        for reference in external_step().captures_iter(&card.body) {
            external.entry(reference.get(1).unwrap().as_str()).or_default()
                .insert(reference.get(3).unwrap().as_str());
        }
    }
    cards.iter().filter(|card| card.is_fact()).filter_map(|card| {
        let proof = card.section("Proof");
        let steps = STEP.captures_iter(proof).map(|step| step.get(1).unwrap().as_str()).collect::<HashSet<_>>();
        if steps.is_empty() {
            return None;
        }
        if external.get(card.id.as_str()).is_some_and(|refs| !steps.is_disjoint(refs)) {
            return Some(card.id.as_str());
        }
        let mut last = 0;
        for equation in MATH.find_iter(proof).filter_map(Result::ok).map(Some).chain(std::iter::once(None)) {
            let end = equation.as_ref().map_or(proof.len(), |equation| equation.start());
            let referenced = STEP_NUMBER.captures_iter(&proof[last..end]).any(|step| {
                let start = last + step.get(0).unwrap().start();
                start > 0 && proof.as_bytes()[start - 1] != b'\n' && steps.contains(&step[1])
            });
            if referenced {
                return Some(card.id.as_str());
            }
            last = equation.map_or(end, |equation| equation.end());
        }
        None
    }).collect()
}

fn proof_display(proof: &str, stepped: bool) -> String {
    let proof = STEP_LINE.replace_all(proof, "\n\n($1)");
    if !stepped {
        return STEP.replace_all(&proof, "").into_owned();
    }
    let steps = STEP.captures_iter(&proof).map(|step| step.get(1).unwrap().as_str()).collect::<HashSet<_>>();
    let mut text = String::with_capacity(proof.len());
    let mut last = 0;
    for equation in MATH.find_iter(proof.as_ref()).filter_map(Result::ok).map(Some).chain(std::iter::once(None)) {
        let end = equation.as_ref().map_or(proof.len(), |equation| equation.start());
        text.push_str(&INLINE_STEP.replace_all(&proof[last..end], |step: &fancy_regex::Captures<'_, str>| {
            if steps.contains(&step[1]) { format!("Step {}", &step[1]) } else { step[0].to_owned() }
        }));
        if let Some(equation) = equation {
            text.push_str(equation.as_str());
            last = equation.end();
        }
    }
    STEP.replace_all(&text, |step: &Captures<'_>| format!("\\emph{{Step {}.}} ", &step[1])).into_owned()
}

pub(super) fn replace_bare(
    text: &str, word: &str, before: &str, after: &str, replacement: &str,
) -> String {
    let rx = FancyRegex::new(&format!(r"(?<![{before}]){}(?![{after}])", regex::escape(word)))
        .expect("escaped word and static boundaries");
    rx.replace_all(text, |_: &fancy_regex::Captures<'_, str>| replacement.to_owned()).into_owned()
}
