use std::collections::BTreeSet;
use std::io::{self, Write};
use std::sync::LazyLock;

use anyhow::Result;
use fancy_regex::Regex as FancyRegex;
use regex::Regex;
use serde::Serialize;

use super::{check::DISPLAY, WritingCard};

static SENTENCE: LazyLock<FancyRegex> = LazyLock::new(|| {
    FancyRegex::new(r"(?<=[.!?])\s+(?=[A-Z\\$])").unwrap()
});

#[derive(Serialize)]
struct ProofLoad<'a> {
    id: &'a str,
    words: usize,
    displays: usize,
    symbols: Vec<(&'a str, usize)>,
    named_ahead: Vec<&'a str>,
    tools: BTreeSet<&'a str>,
    opens_by_naming: bool,
}

pub(super) fn command(cards: &[WritingCard], json: bool) -> Result<()> {
    let mut rows = cards.iter().filter(|card| card.is_proposition() && !card.section("Proof").is_empty())
        .map(proof_load).collect::<Result<Vec<_>>>()?;
    rows.sort_by_key(|row| std::cmp::Reverse((row.symbols.len() + row.tools.len(), row.words)));
    if json {
        let mut output = io::stdout().lock();
        let formatter = serde_json::ser::PrettyFormatter::with_indent(b" ");
        rows.serialize(&mut serde_json::Serializer::with_formatter(&mut output, formatter))?;
        writeln!(output)?;
        return Ok(());
    }
    for row in rows {
        let symbols = row.symbols.iter().map(|(symbol, uses)| format!("{symbol}\u{d7}{uses}")).collect::<Vec<_>>();
        let tools = row.tools.iter().copied().collect::<Vec<_>>();
        let once = row.symbols.iter().filter(|(_, uses)| *uses <= 1)
            .map(|(symbol, _)| *symbol).collect::<Vec<_>>();
        let symbols_display = if symbols.is_empty() { "-".to_owned() } else { symbols.join(", ") };
        let tools_display = if tools.is_empty() { "-".to_owned() } else { tools.join("; ") };
        print!("{}: {} words, {} displays, {} named [{symbols_display}], {} tools [{tools_display}]",
            row.id, row.words, row.displays, symbols.len(), tools.len());
        if !row.named_ahead.is_empty() {
            print!(" NAMEAHEAD [{}]", row.named_ahead.join(", "));
        }
        if !once.is_empty() {
            print!(" ONCESYMBOL [{}]", once.join(", "));
        }
        if row.opens_by_naming {
            print!(" NAMEFIRST");
        }
        println!();
    }
    Ok(())
}

fn proof_load(card: &WritingCard) -> Result<ProofLoad<'_>> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z]+").unwrap());
    static MATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)\$[^$]*\$|\\\[.*?\\\]").unwrap());
    static TOOL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b(?:[A-Z][a-z]+(?:--[A-Z][a-z]+)?(?:'s)? (?:theorem|lemma|inequality|formula|principle)",
            r"|the [a-z-]+ (?:convergence|selection|fixed-point|closed graph) theorem",
            r"|(?:Fubini|Tonelli|Fatou)'s (?:theorem|lemma))"
        )).unwrap()
    });
    let proof = card.section("Proof");
    let mut symbols = Vec::new();
    let mut named_ahead = Vec::new();
    for (symbol, uses, ahead) in proof_symbols(proof)? {
        symbols.push((symbol, uses));
        if ahead {
            named_ahead.push(symbol);
        }
    }
    let first = SENTENCE.find(proof)?.map_or(proof, |found| &proof[..found.start()]);
    Ok(ProofLoad {
        id: &card.id,
        words: WORD.find_iter(&MATH.replace_all(proof, " ")).count(),
        displays: DISPLAY.find_iter(proof).try_fold(0, |count, item| item.map(|_| count + 1))?,
        symbols, named_ahead,
        tools: TOOL.find_iter(proof).map(|tool| tool.as_str()).collect(),
        opens_by_naming: first.contains(r"\coloneqq"),
    })
}

fn proof_symbols(proof: &str) -> Result<Vec<(&str, usize, bool)>> {
    static SYMBOL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"((?:\\[A-Za-z]+|[A-Za-z])(?:_\{[^{}]*\}|_\\[A-Za-z]+|_[A-Za-z0-9])?)\s*(?:\([^()]*\))?\s*\\coloneqq").unwrap()
    });
    static RHS_END: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\$|\\\]|\\quad|,\s|\.\s").unwrap());
    let mut symbols = Vec::new();
    for definition in SYMBOL.captures_iter(proof) {
        let definition_span = definition.get(0).unwrap();
        let symbol = definition.get(1).unwrap().as_str();
        let boundary = if symbol.ends_with(|c: char| c.is_alphabetic()) { "(?![A-Za-z])" } else { "" };
        let expression = FancyRegex::new(&format!("{}{boundary}", regex::escape(symbol)))?;
        let occurrences = expression.find_iter(proof).collect::<std::result::Result<Vec<_>, _>>()?;
        let uses = occurrences.len().saturating_sub(1);
        let end = definition_span.end();
        let after = &proof[end..];
        let before = &proof[..definition_span.start()];
        let rhs = RHS_END.split(after).next().unwrap_or_default()
            .chars().filter(|c| !c.is_whitespace()).take(12).collect::<String>();
        let without_spaces = before.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let prior_use = expression.is_match(before)?;
        let mut ahead = false;
        if !rhs.is_empty() && !without_spaces.contains(&rhs) && !prior_use {
            if let Some(first) = occurrences.iter().find(|occurrence| occurrence.start() > end) {
                let gaps = SENTENCE.find_iter(&proof[end..first.start()]).take(2)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                ahead = gaps.len() >= 2;
            }
        }
        symbols.push((symbol, uses, ahead));
    }
    Ok(symbols)
}
