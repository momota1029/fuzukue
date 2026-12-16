use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use anyhow::Result;
use fuzukue_cards::legacy_yaml_repr;
use regex::{Captures, Regex};
use serde::Deserialize;

use super::{read, resolve, sequence, yaml_text, Card, Root, Yaml, FACT, GLUE, ID, LEDGER, LOCALE, REFERENCES};

pub(super) mod claims;
mod closed_formula;
mod literature;
pub(super) use literature::external;
pub(super) mod passages;

pub(super) const STATUSES: &[&str] = &["stated", "traced", "reproduced", "checked"];

#[derive(Deserialize)]
struct Locale {
    status: BTreeMap<String, String>,
    text: BTreeMap<String, String>,
    sections: BTreeMap<String, Vec<String>>,
}

static MESSAGES: LazyLock<Locale> = LazyLock::new(|| {
    toml::from_str(include_str!("../../../../../../skills/method-harness/assets/native-check.toml"))
        .expect("method check messages")
});

pub(super) fn message(key: &str, args: &[&str]) -> String {
    static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([0-9]+)\}").unwrap());
    PLACEHOLDER.replace_all(&MESSAGES.text[key], |part: &Captures<'_>| {
        args[part[1].parse::<usize>().unwrap()].to_owned()
    }).into_owned()
}

pub(super) fn is_present(value: &Yaml) -> bool {
    match value {
        Yaml::Null => false,
        Yaml::Bool(value) => *value,
        Yaml::Number(value) => value.as_f64() != Some(0.0),
        Yaml::String(value) => !value.is_empty(),
        Yaml::Sequence(value) => !value.is_empty(),
        Yaml::Mapping(value) => !value.is_empty(),
        Yaml::Tagged(_) => true,
    }
}

pub(super) fn status_label(status: &str) -> &str {
    MESSAGES.status.get(status).map_or(status, String::as_str)
}

fn text(value: &Yaml) -> Option<&str> {
    value.as_str().filter(|value| !value.trim().is_empty())
}

fn only_fields(value: &Yaml, fields: &[&str]) -> bool {
    value.as_mapping().is_some_and(|fields_found| {
        fields_found.keys().all(|field| field.as_str().is_some_and(|field| fields.contains(&field)))
    })
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Level { Err, Warn, Info }

impl Level {
    fn label(self) -> &'static str {
        match self { Self::Err => "ERR", Self::Warn => "WARN", Self::Info => "INFO" }
    }
}

pub(super) struct Issue {
    pub level: Level,
    pub code: String,
    pub id: String,
    pub message: String,
}

impl Issue {
    fn new(level: Level, code: &str, id: &str, message: impl Into<String>) -> Self {
        Self { level, code: code.to_owned(), id: id.to_owned(), message: message.into() }
    }
}

pub(super) fn command(root: &Root, route: Option<&str>, verbose: bool, status: bool) -> Result<i32> {
    if status {
        for kind in FACT.iter().chain(GLUE).chain(LEDGER) {
            let mut total = 0;
            let mut counts = Vec::new();
            for state in STATUSES {
                let count = root.cards.iter().filter(|(_, card)| {
                    card.kind() == *kind && card.text("status", "stated") == *state
                }).count();
                if count > 0 {
                    total += count;
                    counts.push(format!("{}:{count}", MESSAGES.status[*state]));
                }
            }
            if total > 0 {
                println!("{kind:9} {total:3}  {}", counts.join("  "));
            }
        }
    }
    let issues = diagnostics(root, route)?;
    let counts = [Level::Err, Level::Warn, Level::Info].map(|level| {
        issues.iter().filter(|issue| issue.level == level).count()
    });
    let strings = counts.map(|count| count.to_string());
    let counts_text = strings.each_ref().map(String::as_str);
    if status {
        println!("{}", message("status_summary", &counts_text));
        let routes = root.routes.iter().map(|(name, route)| message("route_count", &[
            name, &root.route_ids(name).len().to_string(), route["order"].as_str().unwrap_or("strict"),
        ])).collect::<Vec<_>>();
        println!("routes: {}", if routes.is_empty() { LOCALE.none.clone() } else { routes.join(", ") });
        return Ok(0);
    }
    for issue in &issues {
        if verbose || issue.level != Level::Info {
            println!("{:4} {} {}: {}", issue.level.label(), issue.code, issue.id, issue.message);
        }
    }
    let tip = if !verbose && counts[2] != 0 { message("info_hint", &[]) } else { String::new() };
    println!("{}{tip}", message("check_summary", &counts_text));
    Ok(i32::from(counts[0] != 0))
}

pub(super) fn diagnostics(root: &Root, route: Option<&str>) -> Result<Vec<Issue>> {
    diagnostics_with_figures(root, route, None)
}

pub(super) fn diagnostics_with_figures(
    root: &Root, route: Option<&str>, figures: Option<&super::reader::figures::Figures>,
) -> Result<Vec<Issue>> {
    let mut issues = root.errors.iter().map(|error| {
        let (kind, rest) = error.split_once(' ').unwrap_or(("PARSE", error));
        let (id, detail) = rest.split_once(": ").unwrap_or((rest, ""));
        Issue::new(Level::Err, kind, id, detail)
    }).collect::<Vec<_>>();
    let config: toml::Table = toml::from_str(&read(&root.path.join("harness.toml"))?)?;
    let mut books = passages::Books::new(root, &config);
    let mut corpora = literature::Corpora::default();
    issues.extend(claims::diagnostics(root, &config)?);
    for (id, card) in &root.cards {
        check_card(root, id, card, &config, &mut books, &mut corpora, figures, &mut issues)?;
    }
    let mut visited = HashSet::new();
    let mut stack = Vec::new();
    for (id, _) in &root.cards {
        if !visited.contains(id.as_str()) {
            cycles(root, id, &mut visited, &mut stack, &mut issues);
        }
    }
    if let Some(route) = route {
        check_route(root, route, &mut issues);
    }
    Ok(issues)
}

fn check_card(
    root: &Root, id: &str, card: &Card, config: &toml::Table, books: &mut passages::Books<'_>,
    corpora: &mut literature::Corpora,
    figures: Option<&super::reader::figures::Figures>,
    issues: &mut Vec<Issue>,
) -> Result<()> {
    let mut add = |level, code, detail| issues.push(Issue::new(level, code, id, detail));
    use Level::{Err, Warn};
    if !card.get("id").as_str().is_some_and(|id| ID.is_match(id)) {
        add(Err, "BAD-ID", LOCALE.bad_id.clone());
        return Ok(());
    }
    if card.path.file_stem().is_none_or(|stem| stem != id) {
        add(Err, "ID-FILE", message("id_file", &[&card.path.file_name().unwrap_or_default().to_string_lossy()]));
    }
    let kind = card.kind();
    let Some(spec) = LOCALE.kinds.get(kind) else {
        add(Err, "BAD-KIND", message("bad_kind", &[&legacy_yaml_repr(card.get("kind"))]));
        return Ok(());
    };
    let relative = card.path.strip_prefix(&root.path)?;
    let directories = relative.iter().collect::<Vec<_>>();
    let correct_place = if FACT.contains(&kind) {
        directories.first().is_some_and(|directory| *directory == "pool")
    } else if kind == "source" {
        directories.first().is_some_and(|directory| *directory == "src")
    } else {
        let expected = if GLUE.contains(&kind) { "card" } else { kind };
        directories.first().is_some_and(|directory| *directory == "route")
            && directories.get(2).is_some_and(|directory| *directory == expected)
    };
    if !correct_place {
        add(Err, "WRONG-PLACE", message("wrong_place", &[kind, &relative.to_string_lossy()]));
    }
    if !is_present(card.get("title")) {
        add(Err, "NO-TITLE", message("no_title", &[]));
    }
    let status = card.text("status", "stated");
    if !STATUSES.contains(&status.as_str()) {
        add(Err, "BAD-STATUS", format!("status {}", legacy_yaml_repr(card.get("status"))));
    }
    let origin = card.get("origin").as_str().unwrap_or_default();
    if is_present(card.get("origin")) && !LOCALE.origins.contains_key(origin) {
        add(Err, "BAD-ORIGIN", message("bad_origin", &[&legacy_yaml_repr(card.get("origin"))]));
    }
    for section in &spec.sections {
        match card.sections.iter().find(|(name, _)| name == section) {
            None => add(Err, "NO-SECTION", message("no_section", &[section])),
            Some((_, body)) if matches!(body.as_str(), "" | "TODO") => {
                add(Warn, "PLACEHOLDER", message("placeholder", &[section]));
            }
            _ => {}
        }
    }
    for field in &spec.required {
        if !is_present(card.get(field)) {
            add(Err, "NO-FIELD", message("no_field", &[field]));
        }
    }
    for field in REFERENCES {
        let references = card.refs(field);
        if references.iter().copied().collect::<HashSet<_>>().len() != references.len() {
            add(Warn, "DUP-REF", message("dup_ref", &[field]));
        }
        for target in references {
            if let Some((namespace, key)) = external(field, target) {
                match corpora.contains(root, config, namespace, key)? {
                    Some(true) => {}
                    Some(false) => add(Err, "MISSING-LITERATURE", format!("{field}: {target}")),
                    None => add(Warn, "UNVERIFIED-LITERATURE", format!("{target}: set [literature_harnesses].{namespace} to verify")),
                }
            } else if root.card(target).is_none() {
                add(Err, "UNKNOWN-REF", format!("{field}: {target}"));
            } else if target == id && *field == "requires" {
                add(Err, "SELF-EDGE", message("self_edge", &[]));
            }
        }
    }
    for relation in sequence(card.get("relations")) {
        if relation["to"].as_str().and_then(|target| root.card(target)).is_none() {
            add(Err, "UNKNOWN-REF", format!("relations.to: {}", yaml_text(&relation["to"])));
        } else if relation["type"].as_str() == Some("variant") && !is_present(&relation["diff"]) {
            add(Err, "RELATION-DIFF", message("relation_diff", &[]));
        }
    }
    for source in sequence(card.get("sources")) {
        if source["src"].as_str().and_then(|target| root.card(target)).is_none() {
            add(Err, "UNKNOWN-REF", format!("sources.src: {}", legacy_yaml_repr(source)));
        }
    }
    if is_present(card.get("variant_of")) && root.card(&card.text("variant_of", "")).is_none() {
        add(Err, "UNKNOWN-REF", format!("variant_of: {}", card.text("variant_of", "")));
    }
    for (target, anchor) in card.get("anchors").as_mapping().into_iter().flatten() {
        let target = yaml_text(target);
        match root.card(&target) {
            None => add(Err, "UNKNOWN-REF", format!("anchors: {target}")),
            Some(card) if LOCALE.kinds.contains_key(card.kind()) => {
                match root.anchor_status(&target, card, figures, anchor.as_str())? {
                    super::AnchorStatus::Current => {}
                    super::AnchorStatus::Changed => add(Warn, "STALE", message("stale_anchor", &[&target])),
                    super::AnchorStatus::LegacyFigure => {
                        add(Warn, "LEGACY-FIGURE", message("legacy_figure", &[&target]));
                    }
                }
            }
            _ => {}
        }
    }
    if kind == "map" && card.meta.contains_key("passages") {
        issues.extend(passages::check(root, id, card, config, books, false)?);
    }
    let mut add = |level, code, detail| issues.push(Issue::new(level, code, id, detail));
    for target in mentions(card) {
        if root.card(target).is_none() {
            add(Err, "UNKNOWN-REF", format!("[[{target}]]"));
        }
    }
    if kind == "step" {
        match code_lines(root, card)? {
            Ok(code) => {
                let (first, last) = (code.first, code.last);
                let fingerprint = code.fingerprint();
                let saved = &card.get("code")["fp"];
                if !is_present(saved) {
                    add(Warn, "NO-CODE-FP", message("no_code_fp", &[]));
                } else if saved.as_str() != Some(&fingerprint) {
                    add(Warn, "CODE-CHANGED", message("code_changed", &[&yaml_text(saved), &fingerprint]));
                }
                static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*-?\s*(\d+)(?:-(\d+))?:\s").unwrap());
                let section = &MESSAGES.text["line_notes"];
                if let Some((_, notes)) = card.sections.iter().find(|(name, _)| name == section) {
                    for line in notes.lines().filter(|line| !line.trim().is_empty()) {
                        if let Some(number) = LINE.captures(line) {
                            if !number[1].parse::<i64>().is_ok_and(|line| (first..=last).contains(&line)) {
                                add(Err, "BAD-LINE-NOTE", message("line_note_range", &[&number[1], &first.to_string(), &last.to_string()]));
                            }
                        } else {
                            let snippet = line.chars().take(30).collect::<String>();
                            add(Warn, "BAD-LINE-NOTE", message("line_note_shape", &[&snippet]));
                        }
                    }
                }
            }
            std::result::Result::Err(issue) => add(Err, "CODE-MISSING", issue),
        }
        if origin == "ai-standin" && !is_present(card.get("variant_of")) {
            add(Warn, "STANDIN-NO-ORIGINAL", message("standin_no_original", &[]));
        }
    }
    if kind == "source" {
        if !is_present(card.get("edition")) && !is_present(card.get("sha256")) {
            add(Warn, "NO-EDITION", message("no_edition", &[]));
        }
        if let Some(path) = card.get("code_root").as_str().filter(|path| !path.is_empty()) {
            if !root.path.join(path).is_dir() {
                add(Err, "CODE-MISSING", message("no_code_root", &[path]));
            }
        }
    }
    if matches!(status.as_str(), "reproduced" | "checked") {
        let evidence = card.refs("evidence");
        if evidence.is_empty() {
            add(Err, "NO-EVIDENCE", message("no_evidence", &[&status]));
        }
        for run in evidence {
            match record_state(root, run)? {
                None => add(Err, "NO-RUN-RECORD", message("no_run_record", &[run])),
                Some("failed") => add(Err, "RUN-FAILED", message("run_failed", &[run])),
                Some("stale") => add(Warn, "STALE-RUN", message("stale_run", &[run])),
                _ => {}
            }
        }
    }
    if matches!(status.as_str(), "traced" | "reproduced" | "checked") && FACT.contains(&kind)
        && !is_present(card.get("sources")) && origin != "reader" && kind != "run" {
        add(Warn, "NO-SOURCE", message("no_source", &[&status]));
    }
    Ok(())
}

pub(super) struct CodeLines {
    pub first: i64,
    pub last: i64,
    pub lines: Vec<String>,
    pub path: std::path::PathBuf,
}

impl CodeLines {
    pub fn fingerprint(&self) -> String {
        let text = self.lines.iter().map(|line| line.trim_end()).collect::<Vec<_>>().join("\n");
        super::hash(text)[..8].to_owned()
    }
}

pub(super) fn code_lines(root: &Root, card: &Card) -> Result<Result<CodeLines, String>> {
    let code = card.get("code");
    let location = root.code_root(code["src"].as_str()).zip(code["file"].as_str());
    let Some((directory, file)) = location else { return Ok(Err(message("no_code_location", &[]))) };
    let path = resolve(&directory)?.join(file);
    if !path.is_file() {
        return Ok(Err(message("no_code_file", &[&path.to_string_lossy()])));
    }
    let text = read(&path)?;
    let lines = text.split('\n').collect::<Vec<_>>();
    let first = code["lines"][0].as_i64().unwrap_or(1);
    let last = code["lines"][1].as_i64().unwrap_or(0);
    if first < 1 || last < first || last as usize > lines.len() {
        return Ok(Err(message("code_range", &[&first.to_string(), &last.to_string(), &lines.len().to_string()])));
    }
    let lines = lines[first as usize - 1..last as usize].iter().map(|line| (*line).to_owned()).collect();
    Ok(Ok(CodeLines { first, last, lines, path }))
}

pub(super) fn record_state(root: &Root, id: &str) -> Result<Option<&'static str>> {
    let path = root.path.join("runs").join(format!("{id}.json"));
    if !path.exists() {
        return Ok(None);
    }
    let record: super::Json = serde_json::from_str(&read(&path)?)?;
    if let Some(card) = root.card(id) {
        return Ok(Some(root.run_state(card, &record)?));
    }
    Ok(Some(if record["exit"] == 0 { "stale" } else { "failed" }))
}

pub(super) fn mentions(card: &Card) -> impl Iterator<Item = &str> {
    static MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[([a-z][a-z0-9-]*)\]\]").unwrap());
    card.sections.iter().flat_map(|(_, text)| MENTION.captures_iter(text))
        .map(|mention| mention.get(1).unwrap().as_str())
}

fn cycles<'a>(
    root: &'a Root, id: &'a str, visited: &mut HashSet<&'a str>, stack: &mut Vec<&'a str>, issues: &mut Vec<Issue>,
) {
    visited.insert(id);
    stack.push(id);
    for target in root.card(id).unwrap().refs("requires") {
        if root.card(target).is_none() {
            continue;
        }
        if stack.contains(&target) {
            let path = stack.iter().copied().chain([target]).collect::<Vec<_>>().join(&MESSAGES.text["join_cycle"]);
            issues.push(Issue::new(Level::Err, "CYCLE", id, path));
        } else if !visited.contains(target) {
            cycles(root, target, visited, stack, issues);
        }
    }
    stack.pop();
}

pub(super) fn check_route(root: &Root, name: &str, issues: &mut Vec<Issue>) {
    use Level::{Err, Info, Warn};
    let mut add = |level, code, id, detail| issues.push(Issue::new(level, code, id, detail));
    let Some(route) = root.routes.get(name) else {
        add(Err, "NO-ROUTE", name, message("no_route", &[]));
        return;
    };
    let free = route["order"].as_str() == Some("free");
    let includes = sequence(&route["includes"]).filter_map(Yaml::as_str)
        .flat_map(|route| root.route_ids(route)).collect::<HashSet<_>>();
    let ids = sequence(&route["sections"]).flat_map(|section| sequence(&section["items"]))
        .filter_map(|item| item.as_str().or_else(|| item["card"].as_str())).collect::<Vec<_>>();
    let mut positions = HashMap::new();
    for (index, &id) in ids.iter().enumerate() {
        if root.card(id).is_none() {
            add(Err, "ROUTE-UNKNOWN", name, id.to_owned());
        } else {
            positions.entry(id).and_modify(|_| add(Warn, "DUPLICATE-IN-ROUTE", id, message("duplicate_in_route", &[])))
                .or_insert(index);
        }
    }
    let borrowed = ids.iter().filter_map(|id| root.card(id)).filter(|card| card.kind() == "entrance")
        .flat_map(|card| card.refs("borrows")).collect::<HashSet<_>>();
    for id in ids {
        let Some(card) = root.card(id) else { continue };
        for target in card.refs("requires") {
            if positions.get(target).is_some_and(|index| *index < positions[id])
                || includes.contains(target) || borrowed.contains(target) {
                continue;
            }
            if positions.contains_key(target) {
                let order = &MESSAGES.text[if free { "forward_free" } else { "forward_strict" }];
                add(if free { Info } else { Err }, if free { "FORWARD-OK" } else { "FORWARD" }, id, message("forward", &[target, order]));
            } else {
                add(Err, "UNLISTED-BORROW", id, message("unlisted_borrow", &[target]));
            }
        }
        match card.kind() {
            "bridge" => {
                let ends = card.refs("between");
                let bounds = ends.first().and_then(|left| positions.get(left)).zip(ends.get(1).and_then(|right| positions.get(right)));
                if !bounds.is_some_and(|(&left, &right)| left < positions[id] && positions[id] < right) {
                    add(Err, "BAD-BETWEEN", id, message("bad_between", &[]));
                }
                for target in ends.into_iter().take(2) {
                    if root.card(target).is_some() && card.get("anchors").get(target).is_none() {
                        add(Warn, "NO-ANCHOR", id, message("no_anchor", &[target]));
                    }
                }
            }
            "ask" if !card.refs("answered_by").iter().any(|target| positions.get(target).is_some_and(|index| *index > positions[id])) => {
                add(Warn, "OPEN-QUESTION", id, message("open_question", &[]));
            }
            "preview" => {
                for target in card.refs("forward") {
                    if positions.get(target).is_some_and(|index| *index < positions[id]) {
                        add(Warn, "PREVIEW-EARLIER", id, message("preview_earlier", &[target]));
                    }
                }
            }
            _ => {}
        }
        for target in mentions(card) {
            if root.card(target).is_some() && !positions.contains_key(target) && !includes.contains(target) && !borrowed.contains(target) {
                add(Warn, "REF-OUTSIDE-ROUTE", id, message("ref_outside_route", &[target]));
            }
        }
    }
    for (id, card) in &root.cards {
        if GLUE.contains(&card.kind()) && card.path.iter().rev().nth(2).is_some_and(|directory| directory == name)
            && !positions.contains_key(id.as_str()) {
            add(Warn, "UNUSED-GLUE", id, message("unused_glue", &[]));
        }
    }
}
