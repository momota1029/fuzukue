use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{ensure, Context, Result};
use regex::Regex;
use serde_json::{json, Value as Json};

use super::super::{hash, json_tokens, resolve, yaml_text, Card, Root, Yaml, ID};
use super::{message, record_state, text, Issue, Level, MESSAGES};
use crate::research_harness::native::writing::{self, WritingCard};

static FINGERPRINT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-f0-9]{8}$").unwrap());
static BOOK_VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^sha256:[a-f0-9]{64}$").unwrap());

pub(in crate::research_harness::native::method) struct Books<'a> {
    workspace: PathBuf,
    config: Option<&'a toml::Value>,
    facts: HashMap<String, (PathBuf, Json)>,
    routed: fuzukue_cards::book_harness::RouteEvidence,
    legacy_workspace: PathBuf,
}

impl<'a> Books<'a> {
    pub fn excerpts(&mut self, reference: &str) -> Result<Vec<(String, Json)>> {
        self.version(reference)?;
        let (namespace, id) = reference.split_once(':').context("book reference")?;
        if let Some((path, route)) = self.route(namespace)? {
            let fact = self.routed.excerpt(&path, &route, id)?;
            return Ok(vec![(reference.to_owned(), fact)]);
        }
        let (_, facts) = &self.facts[namespace];
        let mut pending = vec![id];
        let mut seen = HashSet::new();
        let mut excerpts = Vec::new();
        while let Some(id) = pending.pop() {
            let fact = &facts[id];
            if seen.insert(id) {
                excerpts.push((format!("{namespace}:{id}"), fact.clone()));
                pending.extend(fact["requires"].as_array().into_iter().flatten().rev().filter_map(Json::as_str));
            }
        }
        Ok(excerpts)
    }

    pub fn new(root: &Root, config: &'a toml::Table) -> Self {
        let workspace = local_workspace(root).to_path_buf();
        let legacy_workspace = root.path.ancestors().find(|path| {
            path.join(".agents").is_dir() || path.join(".git").exists() || path.join("fuzukue.toml").is_file()
        }).unwrap_or(&root.path).to_owned();
        Self { workspace, config: config.get("book_harnesses"), facts: HashMap::new(),
            routed: Default::default(), legacy_workspace }
    }

    fn route(&self, namespace: &str) -> Result<Option<(PathBuf, String)>> {
        let Some(config) = self.config.and_then(|entries| entries.get(namespace)) else { return Ok(None) };
        let Some(owner) = config.get("route") else { return Ok(None) };
        let owner = owner.as_str().filter(|s| ID.is_match(s))
            .with_context(|| message("book_root", &[namespace]))?;
        let path = config.get("root").and_then(toml::Value::as_str).map(Path::new)
            .filter(|p| p.is_relative() && p.starts_with("local"))
            .with_context(|| message("book_root", &[namespace]))?;
        let path = resolve(&self.legacy_workspace.join(path))?;
        ensure!(path.is_dir() && path.starts_with(self.legacy_workspace.join("local")),
            "{}", message("missing_book", &[namespace]));
        Ok(Some((path, owner.to_owned())))
    }

    pub fn version(&mut self, reference: &str) -> Result<String> {
        let (namespace, id) = reference.split_once(':').filter(|(_, id)| ID.is_match(id))
            .with_context(|| message("invalid_book_ref", &[reference]))?;
        if let Some((path, owner)) = self.route(namespace)? {
            return self.routed.version(&self.legacy_workspace, &path, &owner, id)
                .map_err(|error| anyhow::anyhow!("{reference} ({owner}): {error:#}"));
        }
        let config = self.config.and_then(|configs| configs.get(namespace))
            .with_context(|| message("invalid_book_ref", &[reference]))?;
        let path = config.get("root").and_then(toml::Value::as_str).map(Path::new)
            .filter(|path| !path.as_os_str().to_string_lossy().trim().is_empty() && !path.is_absolute())
            .with_context(|| message("book_root", &[namespace]))?;
        let path = resolve(&self.workspace.join(path))?;
        ensure!(path.starts_with(&self.workspace) && path.is_dir(), "{}", message("missing_book", &[namespace]));
        if !self.facts.contains_key(namespace) {
            let facts = crate::research_harness::load_book_facts(&self.workspace, &path)
                .map_err(|error| anyhow::anyhow!("{namespace}: {error:#}"))?;
            self.facts.insert(namespace.to_owned(), (path, facts));
        }
        let (path, facts) = &self.facts[namespace];
        ensure!(facts[id]["statement"].as_str().is_some_and(|text| !text.trim().is_empty()),
            "{}", message("missing_book_statement", &[reference]));
        let mut closure = serde_json::Map::new();
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            if closure.contains_key(id) || facts[id].is_null() {
                continue;
            }
            closure.insert(id.to_owned(), facts[id].clone());
            pending.extend(facts[id]["requires"].as_array().into_iter().flatten().filter_map(Json::as_str));
        }
        let location = super::super::super::portable_path(path.strip_prefix(&self.workspace)?);
        let payload = json!([location, id, closure]);
        Ok(format!("sha256:{}", hash(json_tokens(&payload, false))))
    }
}

pub(in crate::research_harness::native::method) fn local_workspace(root: &Root) -> &Path {
    root.path.ancestors().find(|path| path.join("fuzukue.toml").is_file())
        .or_else(|| root.path.ancestors().find(|path| path.join(".git").exists()))
        .unwrap_or(&root.path)
}

pub(in crate::research_harness::native::method) fn reader_option(config: &toml::Table, key: &str) -> bool {
    config.get("reader").and_then(|reader| reader.get(key)).and_then(toml::Value::as_bool).unwrap_or(false)
}

pub(in crate::research_harness::native::method) fn writing_fact(root: &Root, config: &toml::Table, reference: &str) -> Result<WritingCard> {
    let (namespace, id) = reference.split_once(':').filter(|(_, id)| ID.is_match(id))
        .with_context(|| message("invalid_writing_ref", &[reference]))?;
    let directory = config.get("writing_harnesses").and_then(|entries| entries.get(namespace))
        .and_then(toml::Value::as_str).with_context(|| message("invalid_writing_ref", &[reference]))?;
    let fact = writing::load_fact(&root.path.join(directory), id)?
        .with_context(|| message("missing_fact", &[reference]))?;
    ensure!(fact.id == id && fact.is_fact() && !fact.section("Statement").is_empty(),
        "{}", message("invalid_fact", &[reference]));
    Ok(fact)
}

fn check_reader_fact(root: &Root, fact: &WritingCard, require_goal: bool, require_code: bool) -> Result<()> {
    for section in ["Setup", "Goal", "Proof"] {
        if (section == "Goal" && !require_goal) || (section == "Proof" && fact.kind == "definition") {
            continue;
        }
        ensure!(!fact.section(section).is_empty(), "{}", message("fact_section", &[&fact.id, section]));
    }
    let bindings = fact.get("reader_code");
    if bindings.is_null() && fact.section("In code").is_empty() && !require_code {
        return Ok(());
    }
    let bindings = bindings.as_sequence().filter(|bindings| !bindings.is_empty())
        .with_context(|| message("need_reader_code", &[&fact.id]))?;
    ensure!(!fact.section("In code").is_empty(), "{}", message("fact_section", &[&fact.id, "In code"]));
    for binding in bindings {
        ensure!(binding["card"].is_string(), "{}", message("invalid_reader_code", &[&fact.id]));
        check_local_link(root, binding, "code", text(&binding["card"]).unwrap_or(""))?;
    }
    Ok(())
}

fn valid_location(location: &Yaml) -> bool {
    static SECTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d+(?:\.\d+)*$").unwrap());
    let Some(map) = location.as_mapping() else { return false };
    if !SECTION.is_match(&yaml_text(&location["section"])) {
        return false;
    }
    let fields = map.keys().filter_map(Yaml::as_str).filter(|key| *key != "section").collect::<BTreeSet<_>>();
    match fields.iter().copied().collect::<Vec<_>>().as_slice() {
        ["heading"] => location["heading"].as_bool() == Some(true),
        ["paragraph"] | ["equation"] | ["algorithm", "step"] => {
            fields.iter().all(|field| location[*field].as_u64().is_some_and(|value| value > 0))
        }
        _ => false,
    }
}

pub(in crate::research_harness::native::method) fn reading_code_parts<'a>(passage: &'a Yaml, links: &'a [Yaml]) -> Result<HashSet<&'a str>> {
    let mut keyed = HashMap::new();
    for link in links {
        let key = link["key"].as_str().filter(|key| ID.is_match(key))
            .with_context(|| message("reading_keys", &[]))?;
        ensure!(keyed.insert(key, link).is_none(), "{}", message("duplicate_reading_key", &[]));
    }
    let reading = passage["reading"].as_sequence().filter(|reading| !reading.is_empty())
        .with_context(|| message("reading_list", &[]))?;
    let mut seen = HashSet::new();
    let mut code_parts = HashSet::new();
    for item in reading {
        let mapping = item.as_mapping().with_context(|| message("reading_item", &[]))?;
        if mapping.len() == 1 && text(&item["text"]).is_some() {
            continue;
        }
        let key = item["ref"].as_str().filter(|key| keyed.contains_key(key)).filter(|_| {
            mapping.len() == 1 || mapping.len() == 2 && mapping.contains_key("part")
        }).with_context(|| message("unknown_reading_ref", &[&yaml_text(&item["ref"])]))?;
        if mapping.contains_key("part") {
            ensure!(item["part"].as_str() == Some("code") && keyed[key]["role"].as_str() == Some("math") && seen.contains(key),
                "{}", message("reading_code_order", &[key]));
            ensure!(code_parts.insert(key), "{}", message("duplicate_reading_code", &[key]));
        } else {
            ensure!(seen.insert(key), "{}", message("duplicate_reading_ref", &[key]));
        }
    }
    let missing = keyed.keys().copied().filter(|key| !seen.contains(key)).collect::<BTreeSet<_>>();
    ensure!(missing.is_empty(), "{}", message("missing_reading_refs", &[&missing.into_iter().collect::<Vec<_>>().join(", ")]));
    Ok(code_parts)
}

pub(in crate::research_harness::native::method) fn check(
    root: &Root, id: &str, card: &Card, config: &toml::Table, books: &mut Books<'_>, anchoring: bool,
) -> Result<Vec<Issue>> {
    let empty = Vec::new();
    let entries = if card.get("passages").is_null() { Some(&empty) } else { card.get("passages").as_sequence() };
    let Some(entries) = entries else {
        return Ok(vec![Issue::new(Level::Err, "PASSAGE", id, message("passages_list", &[]))]);
    };
    let mut issues = Vec::new();
    let mut seen = HashSet::new();
    for passage in entries {
        if !passage.is_mapping() {
            issues.push(Issue::new(Level::Err, "PASSAGE", id, message("passage_mapping", &[])));
            continue;
        }
        let identifier = passage["id"].as_str().unwrap_or_default();
        if !ID.is_match(identifier) || !seen.insert(identifier) {
            issues.push(Issue::new(Level::Err, "PASSAGE", id, message("passage_id", &[identifier])));
            continue;
        }
        if !valid_location(&passage["at"]) {
            issues.push(Issue::new(Level::Err, "PASSAGE", id, message("passage_location", &[identifier])));
        }
        if text(&passage["summary"]).is_none() {
            issues.push(Issue::new(Level::Err, "PASSAGE", id, message("passage_summary", &[identifier])));
        }
        let Some(links) = passage["links"].as_sequence().filter(|links| !links.is_empty()) else {
            issues.push(Issue::new(Level::Err, "PASSAGE", id, message("passage_links", &[identifier])));
            continue;
        };
        let ordered = reader_option(config, "ordered_reading");
        let mut code_parts = HashSet::new();
        if ordered || passage.get("reading").is_some() {
            match reading_code_parts(passage, links) {
                Ok(parts) => code_parts = parts,
                Err(error) => issues.push(Issue::new(Level::Err, "PASSAGE-ORDER", id, format!("{identifier}: {error}"))),
            }
            if passage.get("note").is_some() {
                issues.push(Issue::new(Level::Err, "PASSAGE-ORDER", id, message("reading_note", &[identifier])));
            }
        }
        for link in links {
            let mut checked = || -> Result<Option<String>> {
                let current = check_link(root, config, books, link, anchoring)?;
                let role = link["role"].as_str().unwrap();
                let target = link["card"].as_str().unwrap();
                let code_part = link["key"].as_str().is_some_and(|key| code_parts.contains(key));
                if role == "math" && (reader_option(config, "structured_facts") || code_part) {
                    check_reader_fact(root, &writing_fact(root, config, target)?, !ordered, code_part)?;
                }
                if role == "code" && reader_option(config, "code_proofs") && link.get("walkthrough").is_none() {
                    check_code_reason(target, root.card(target).unwrap(), &link["design"])?;
                }
                if !matches!(role, "math" | "book" | "source") {
                    ensure!(card.get("anchors").get(target).is_some(), "{}", message("missing_passage_anchor", &[target]));
                }
                Ok(current)
            };
            match checked() {
                Err(error) => issues.push(Issue::new(Level::Err, "PASSAGE-REF", id, format!("{identifier}: {error}"))),
                Ok(current) => {
                    let target = link["card"].as_str().unwrap();
                    let role = link["role"].as_str().unwrap();
                    let recorded = &link[if role == "book" { "version" } else { "fingerprint" }];
                    if current.as_deref().is_some_and(|current| Some(current) != recorded.as_str()) {
                        issues.push(Issue::new(Level::Warn, "STALE-PASSAGE", id, message("stale_passage", &[identifier, target])));
                    }
                    if role == "run" && record_state(root, target)? != Some("ok") {
                        issues.push(Issue::new(Level::Warn, "STALE-PASSAGE", id, message("stale_passage_run", &[identifier, target])));
                    }
                }
            }
        }
    }
    Ok(issues)
}

fn check_code_reason(id: &str, card: &Card, design: &Yaml) -> Result<()> {
    let variant = if design.is_null() {
        ""
    } else {
        design.as_str().filter(|variant| ID.is_match(variant)).with_context(|| message("need_design", &[id]))?
    };
    let missing = code_reason_headings(variant)
        .filter(|section| !card.sections.iter().any(|(heading, text)| heading == section && !text.trim().is_empty()))
        .collect::<Vec<_>>();
    ensure!(missing.is_empty(), "{}", message("need_design_sections", &[id, &missing.join(&MESSAGES.text["design_separator"])]));
    Ok(())
}

pub(in crate::research_harness::native::method) fn code_reason_headings(variant: &str) -> impl Iterator<Item = String> + '_ {
    MESSAGES.sections["design"].iter()
        .map(move |section| if variant.is_empty() { section.clone() } else { format!("{section}/{variant}") })
}

fn check_link(root: &Root, config: &toml::Table, books: &mut Books<'_>, link: &Yaml, anchoring: bool) -> Result<Option<String>> {
    ensure!(["role", "card", "text"].iter().all(|key| text(&link[*key]).is_some()), "{}", message("link_fields", &[]));
    let role = link["role"].as_str().unwrap();
    let reference = link["card"].as_str().unwrap();
    if role == "math" {
        ensure!(link["fingerprint"].as_str().is_some_and(|value| FINGERPRINT.is_match(value)),
            "{}", message("link_fingerprint", &[reference]));
        return Ok(Some(writing_fact(root, config, reference)?.fingerprint()));
    }
    if role == "book" {
        let version = &link["version"];
        ensure!((anchoring && version.is_null()) || version.as_str().is_some_and(|value| BOOK_VERSION.is_match(value)),
            "{}", message("link_book_version", &[reference]));
        return Ok(Some(books.version(reference)?));
    }
    check_local_link(root, link, role, reference)?;
    Ok(None)
}

fn check_local_link(root: &Root, link: &Yaml, role: &str, reference: &str) -> Result<()> {
    let kind = match role {
        "code" => "step",
        "source" | "claim" | "run" | "figure" => role,
        _ => "",
    };
    let target = root.card(reference).filter(|card| card.kind() == kind && !kind.is_empty())
        .with_context(|| message("link_target", &[role, reference]))?;
    match role {
        "source" => {
            ensure!(target.get("access").as_str() == Some("open") && ["edition", "license", "checked"].iter().all(|key| text(target.get(key)).is_some()),
                "{}", message("link_source_access", &[reference]));
            for key in ["url", "license_url"] {
                ensure!(target.get(key).as_str().and_then(|value| url::Url::parse(value).ok()).is_some_and(|url| {
                    url.scheme() == "https" && url.host_str().is_some() && url.username().is_empty() && url.password().is_none()
                }), "{}", message("link_source_url", &[reference, key]));
            }
            ensure!(text(&link["loc"]).is_some(), "{}", message("link_source_locator", &[reference]));
        }
        "figure" => {
            ensure!(text(&link["panel"]).is_some(), "{}", message("link_panel", &[reference]));
            ensure!(link.get("anchor").is_none_or(|anchor| anchor.as_str().is_some_and(|anchor| ID.is_match(anchor))),
                "{}", message("link_figure_anchor", &[reference]));
            ensure!(link.get("display").is_none_or(|display| matches!(display.as_str(), Some("inline" | "reading" | "link"))),
                "{}", message("link_figure_display", &[reference]));
            if let Some(crop) = link.get("crop") {
                ensure!(crop.as_sequence().is_some_and(|box_| box_.len() == 4 && box_.iter().all(|value| value.as_u64().is_some())
                    && box_[0].as_u64() < box_[2].as_u64() && box_[1].as_u64() < box_[3].as_u64()),
                    "{}", message("link_crop", &[reference]));
            }
        }
        "code" => {
            let line = &link["line"];
            let through = link.get("through").unwrap_or(line);
            let bounds = target.get("code")["lines"].as_sequence().filter(|lines| lines.len() == 2)
                .and_then(|lines| lines[0].as_i64().zip(lines[1].as_i64()));
            ensure!(bounds.zip(line.as_i64().zip(through.as_i64())).is_some_and(|((first, last), (line, through))| {
                first <= line && line <= through && through <= last
            }), "{}", message("link_line", &[reference, &yaml_text(line), &yaml_text(through)]));
        }
        _ => {}
    }
    Ok(())
}
