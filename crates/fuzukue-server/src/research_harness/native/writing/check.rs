use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{self, Write};
use std::sync::LazyLock;

use anyhow::{bail, ensure, Context, Result};
use fancy_regex::Regex as FancyRegex;
use regex::Regex;
use serde::Serialize;

use super::{files, read, resolve, style, truthy, xref, Harness, WritingCard, STATUSES};
use super::structure::Structure;
use crate::research_harness::native::method;

#[derive(Serialize)]
pub(super) struct Diagnostics {
    cards: usize,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

pub(super) fn command(
    harness: &Harness, cards: &[WritingCard], errors: Vec<String>, json: bool,
) -> Result<i32> {
    let mut diagnostics = check(harness, cards, errors, Structure::load(harness)?.as_ref())?;
    diagnostics.warnings.extend(outdated(harness)?);
    if json {
        let mut output = io::stdout().lock();
        let formatting = serde_json::ser::PrettyFormatter::with_indent(b" ");
        diagnostics.serialize(&mut serde_json::Serializer::with_formatter(&mut output, formatting))?;
        writeln!(output)?;
    } else {
        for warning in &diagnostics.warnings {
            println!("warn: {warning}");
        }
        for error in &diagnostics.errors {
            println!("error: {error}");
        }
        println!("{} cards, {} errors, {} warnings", cards.len(), diagnostics.errors.len(), diagnostics.warnings.len());
    }
    Ok(i32::from(!diagnostics.errors.is_empty()))
}

pub(super) fn outdated(harness: &Harness) -> Result<Vec<String>> {
    let stamps = harness.stamps()?;
    if stamps.is_empty() {
        return Ok(Vec::new());
    }
    let source = harness.source_hash()?;
    let mut warnings = Vec::new();
    for (name, stamp) in stamps {
        let time = stamp["time"].as_str().unwrap_or("None");
        if stamp["ok"] == false {
            warnings.push(format!("OUTDATED {name}: the last build failed ({time})"));
        } else if stamp["source"] != source {
            warnings.push(format!("OUTDATED {name}: built {time} from older cards (run fuzukue-server research-harness writing build)"));
        }
    }
    Ok(warnings)
}

pub(super) fn check(
    harness: &Harness, cards: &[WritingCard], errors: Vec<String>, structure: Option<&Structure>,
) -> Result<Diagnostics> {
    validate(harness, cards, errors, structure, false)
}

pub(super) fn validate(
    harness: &Harness, cards: &[WritingCard], mut errors: Vec<String>, structure: Option<&Structure>,
    local_only: bool,
) -> Result<Diagnostics> {
    let lookup = cards.iter().map(|card| (card.id.as_str(), card)).collect::<BTreeMap<_, _>>();
    let mut warnings = Vec::new();
    check_evidence(harness, cards, &mut errors, &mut warnings, local_only);
    for card in cards {
        let id = &card.id;
        if card.kind == "explanation" {
            if !matches!(card.get("role").as_str(), Some("intro" | "motivation" | "proof" | "remark" | "transition")) {
                errors.push(format!("{id}: role must be one of ['intro', 'motivation', 'proof', 'remark', 'transition']"));
            }
            for target in card.declared("explains") {
                match lookup.get(target).filter(|fact| fact.is_fact()) {
                    None => errors.push(format!("{id}: explains unknown fact card {target}")),
                    Some(fact) => check_anchor(id, target, "anchors", &fact.fingerprint(), card, &mut warnings),
                }
            }
        } else if card.is_fact() {
            let status = card.get("status").as_str();
            if !status.is_some_and(|status| STATUSES.contains(&status)) {
                errors.push(format!("{id}: status must be one of ['stated', 'drafted', 'gap-free', 'verified', 'lean']"));
            }
            if card.section("Statement").is_empty() {
                errors.push(format!("{id}: empty Statement"));
            }
            if !matches!(status, None | Some("stated")) && card.is_proposition() && card.section("Proof").is_empty() {
                errors.push(format!("{id}: status {} but no Proof", status.unwrap()));
            }
            let lean = card.get("lean");
            if !lean.is_null() && !lean.as_sequence().is_some_and(|values| {
                values.iter().all(|name| name.as_str().is_some_and(|name| !name.is_empty()))
            }) {
                errors.push(format!("{id}: lean must be a list of declaration names"));
            }
            if status == Some("lean") && !truthy(lean) {
                errors.push(format!("{id}: status lean but no lean declarations"));
            }
            for target in card.declared("requires").filter(|target| !lookup.contains_key(target)) {
                let external = target.split_once(':').filter(|(_, target)| !target.is_empty())
                    .and_then(|(namespace, target)| {
                        let path = harness.cfg.get("external_harnesses")?.get(namespace)?.as_str()?;
                        Some((path, target))
                    });
                if let Some((path, name)) = external {
                    if local_only {
                        warnings.push(format!("{id}: external requirement {target} deferred to check"));
                        continue;
                    }
                    let directory = harness.root.join(path).join("cards");
                    if files(&directory, &format!("*/{name}.md"))?.is_empty() {
                        errors.push(format!("{id}: requires {target}, but {path}/cards has no card {name}"));
                    }
                } else {
                    errors.push(format!("{id}: requires unknown card {target}"));
                }
            }
        } else {
            errors.push(format!("{id}: unknown kind {}", card.get("kind").as_str().unwrap_or("None")));
        }
    }

    let mut visited = HashSet::new();
    let mut stack = Vec::new();
    for (&id, card) in &lookup {
        if card.is_fact() && !visited.contains(id) {
            cycles(id, &lookup, &mut visited, &mut stack, &mut errors);
        }
    }
    if let Some(structure) = structure {
        check_structure(structure, &lookup, &mut errors, &mut warnings)?;
    }
    warnings.extend(xref::warnings(cards, structure));
    warnings.extend(style::warnings(harness, cards)?);
    warnings.extend(display_warnings(cards)?);
    Ok(Diagnostics { cards: cards.len(), errors, warnings })
}

fn cycles<'a>(
    id: &'a str, cards: &BTreeMap<&'a str, &WritingCard>, visited: &mut HashSet<&'a str>,
    stack: &mut Vec<&'a str>, errors: &mut Vec<String>,
) {
    visited.insert(id);
    stack.push(id);
    for next in cards[id].declared("requires") {
        let Some((&next, _)) = cards.get_key_value(next) else { continue };
        if let Some(start) = stack.iter().position(|&id| id == next) {
            errors.push(format!("cycle: {} -> {next}", stack[start..].join(" -> ")));
        } else if !visited.contains(next) {
            cycles(next, cards, visited, stack, errors);
        }
    }
    stack.pop();
}

type Positions<'a> = HashMap<&'a str, (usize, Option<usize>)>;

fn check_structure(
    structure: &Structure, cards: &BTreeMap<&str, &WritingCard>,
    errors: &mut Vec<String>, warnings: &mut Vec<String>,
) -> Result<()> {
    let (mut positions, mut proof_positions) = (Positions::new(), Positions::new());
    let mut order = Vec::new();
    let mut later = BTreeSet::new();
    for (index, item) in structure.items.iter().enumerate() {
        if item.heading().is_some() {
            continue;
        }
        let id = item.id.as_str();
        if !cards.contains_key(id) {
            errors.push(format!("structure: unknown card {id}"));
            continue;
        }
        let position = (index, item.section);
        if item.proof_only {
            if proof_positions.insert(id, position).is_some() {
                errors.push(format!("structure: proof of {id} appears twice"));
            }
            continue;
        }
        if item.proof == "later" {
            later.insert(id);
        }
        if positions.insert(id, position).is_some() {
            errors.push(format!("structure: {id} appears twice"));
        } else {
            order.push(id);
        }
        if !matches!(item.proof.as_str(), "" | "appendix" | "author" | "fact" | "later" | "omit") {
            errors.push(format!("structure: {id}: proof must be one of ['appendix', 'author', 'fact', 'later', 'omit']"));
        }
    }
    let proofs = proof_positions.keys().copied().collect::<BTreeSet<_>>();
    for id in later.difference(&proofs) {
        errors.push(format!("structure: {id} has proof: later but no {{proof_of: {id}}} item"));
    }
    for id in proofs.difference(&later) {
        errors.push(format!("structure: {{proof_of: {id}}} needs {{card: {id}, proof: later}}"));
    }
    for id in proofs.intersection(&later) {
        if proof_positions[id].0 < positions[id].0 {
            errors.push(format!("structure: the proof of {id} comes before its statement"));
        }
    }
    let at = |id: &str| proof_positions.get(id).copied().unwrap_or_else(|| positions[id]);
    for id in &order {
        for dependency in cards[id].declared("requires") {
            if structure.external.iter().any(|external| external == dependency) {
                continue;
            }
            match positions.get(dependency) {
                None => warnings.push(format!("MISSING {id} needs {dependency}, which is not in the structure")),
                Some((index, section)) if *index > at(id).0 => {
                    let location = if section.is_none() { "appendix" } else { "later" };
                    warnings.push(format!("FORWARD {id} uses {dependency} ({location})"));
                }
                _ => {}
            }
        }
    }
    let proof_sections = order.iter().filter(|id| cards[**id].kind == "theorem")
        .map(|id| at(id).1).collect::<HashSet<_>>();
    for &id in &order {
        let card = cards[id];
        if !card.is_proposition() || card.kind == "theorem" {
            continue;
        }
        let (index, section) = positions[id];
        let reference = Regex::new(&format!(r"\\[cC]?ref\{{[^}}]*\b{}\b", regex::escape(&card.label())))?;
        let users = order.iter().copied().filter(|user| {
            let candidate = cards[user];
            *user != id && (section.is_none() || at(user).0 > index)
                && candidate.kind != "remark" && candidate.get("role").as_str() != Some("remark")
                && (candidate.declared("requires").any(|target| target == id) || reference.is_match(&candidate.body))
        }).collect::<Vec<_>>();
        let Some(first) = users.iter().min_by_key(|user| at(user).0) else { continue };
        let first_section = at(first).1;
        if (section.is_some() && first_section == section)
            || users.iter().any(|user| at(user).1 != first_section)
            || (users.len() > 1 && proof_sections.contains(&first_section)) {
            continue;
        }
        let last = order.iter().filter(|id| positions[*id].1 == section && cards[*id].is_proposition())
            .max_by_key(|id| positions[*id].0);
        if last == Some(&id) && users.iter().any(|user| cards[user].kind == "theorem") {
            continue;
        }
        warnings.push(format!("PLACEMENT {id} is first used by {first} in another section; place it just before that use"));
    }
    let unused = cards.keys().copied().filter(|id| cards[id].is_fact() && !positions.contains_key(id)).collect::<Vec<_>>();
    if !unused.is_empty() {
        warnings.push(format!("UNUSED fact cards ({}): {}", unused.len(), unused.join(", ")));
    }
    Ok(())
}

pub(super) fn evidence(harness: &Harness, namespace: &str) -> Result<BTreeMap<String, String>> {
    let configuration = evidence_source(harness, namespace)?;
    let fingerprints = if let Some(root) = configuration.get("method_root").and_then(toml::Value::as_str) {
        let root = resolve(&harness.root.join(root))?;
        ensure!(root.starts_with(&harness.workspace), "method_root must stay inside the workspace");
        method::fingerprints(&root)?
    } else if let Some(file) = configuration.get("fingerprints").and_then(toml::Value::as_str) {
        let path = resolve(&harness.root.join(file))?;
        ensure!(path.starts_with(&harness.workspace), "fingerprints must stay inside the workspace");
        serde_json::from_str(&read(&path)?)
            .context("expected an object mapping card IDs to 8-digit fingerprints")?
    } else {
        bail!("set method_root or fingerprints in [evidence.{namespace}]");
    };
    ensure!(fingerprints.values().all(|value| {
        value.len() == 8 && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }), "expected an object mapping card IDs to 8-digit fingerprints");
    Ok(fingerprints)
}

pub(super) type EvidenceCache<'a> = HashMap<&'a str, Result<BTreeMap<String, String>, String>>;

pub(super) fn evidence_fingerprint<'a>(
    harness: &Harness, reference: &'a str, cache: &mut EvidenceCache<'a>,
) -> Result<Option<String>, String> {
    let (namespace, id) = reference.split_once(':').filter(|(_, id)| !id.is_empty())
        .ok_or_else(|| format!("evidence {reference} must be ns:id"))?;
    match cache.entry(namespace).or_insert_with(|| {
        evidence(harness, namespace).map_err(|error| format!("evidence source {namespace} failed: {error}"))
    }) {
        Ok(fingerprints) => Ok(fingerprints.get(id).cloned()),
        Err(error) => Err(error.clone()),
    }
}

fn check_evidence(
    harness: &Harness, cards: &[WritingCard], errors: &mut Vec<String>, warnings: &mut Vec<String>,
    local_only: bool,
) {
    let mut cache = EvidenceCache::new();
    for card in cards {
        let id = &card.id;
        if card.meta.contains_key("evidence") && !card.get("evidence").is_sequence() {
            errors.push(format!("{id}: evidence must be a list of ns:id"));
            continue;
        }
        if card.meta.contains_key("evidence_anchors") && !card.get("evidence_anchors").is_mapping() {
            errors.push(format!("{id}: evidence_anchors must be a mapping"));
            continue;
        }
        for reference in card.get("evidence").as_sequence().into_iter().flatten() {
            let Some(reference) = reference.as_str() else {
                errors.push(format!("{id}: evidence {} must be ns:id", super::yaml_display(reference)));
                continue;
            };
            if local_only {
                match reference.split_once(':') {
                    Some((namespace, name)) if !namespace.is_empty() && !name.is_empty() => {
                        if evidence_source(harness, namespace).is_ok() {
                            warnings.push(format!("{id}: evidence {reference} deferred to check"));
                        } else {
                            errors.push(format!("{id}: set method_root or fingerprints in [evidence.{namespace}]"));
                        }
                    }
                    _ => errors.push(format!("{id}: evidence {reference} must be ns:id")),
                }
                continue;
            }
            match evidence_fingerprint(harness, reference, &mut cache) {
                Err(error) => errors.push(format!("{id}: {error}")),
                Ok(None) => errors.push(format!("{id}: evidence {reference} not found")),
                Ok(Some(fingerprint)) => check_anchor(id, reference, "evidence_anchors", &fingerprint, card, warnings),
            }
        }
    }
}

fn evidence_source<'a>(harness: &'a Harness, namespace: &str) -> Result<&'a toml::Table> {
    harness.cfg.get("evidence").and_then(|table| table.get(namespace))
        .and_then(toml::Value::as_table).filter(|table| table.len() == 1)
        .filter(|table| ["method_root", "fingerprints"].iter().any(|key| {
            table.get(*key).and_then(toml::Value::as_str).is_some_and(|path| !path.is_empty())
        }))
        .with_context(|| format!("set method_root or fingerprints in [evidence.{namespace}]"))
}

fn check_anchor(id: &str, target: &str, field: &str, fingerprint: &str, card: &WritingCard, warnings: &mut Vec<String>) {
    let display = if field == "anchors" { target.to_owned() } else { format!("evidence {target}") };
    match card.get(field).get(target) {
        None => warnings.push(format!("{id}: no anchor for {display} (run anchor)")),
        Some(anchor) if anchor.as_str() != Some(fingerprint) => {
            warnings.push(format!("STALE {id}: {display} changed since this text was written"));
        }
        _ => {}
    }
}

pub(super) static DISPLAY: LazyLock<FancyRegex> = LazyLock::new(|| {
    FancyRegex::new(r"(?s)\\\[(.*?)\\\]|\\begin\{(equation|align|gather|multline)\*?\}(.*?)\\end\{\2\*?\}").unwrap()
});

fn display_warnings(cards: &[WritingCard]) -> Result<Vec<String>> {
    static TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\text(?:up|rm)?\{([^{}]*)\}").unwrap());
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z]+(?:\.[A-Za-z]+)*").unwrap());
    let mut warnings = Vec::new();
    for card in cards {
        for display in DISPLAY.captures_iter(&card.body) {
            let display = display?;
            let content = display.get(1).or_else(|| display.get(3)).unwrap().as_str();
            for line in content.split(r"\\") {
                let texts = TEXT.captures_iter(line).map(|text| text.get(1).unwrap().as_str()).collect::<Vec<_>>();
                let count = texts.iter().map(|text| WORD.find_iter(text).count()).sum::<usize>();
                if count > 4 {
                    let words = texts.iter().map(|text| text.trim()).collect::<Vec<_>>().join(" ");
                    warnings.push(format!(
                        "DISPLAYTEXT {}: \"{words}\" puts {count} words of prose in a display; move the condition into the sentence", card.id
                    ));
                }
            }
        }
    }
    Ok(warnings)
}
