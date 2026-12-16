use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use anyhow::{ensure, Context, Result};
use fuzukue_cards::{legacy_harness_yaml, legacy_yaml_repr};
use regex::Regex;

use super::super::{hash, json_tokens, read, resolve, sequence, yaml_text, Card, Root, Yaml, ID};
use super::{is_present, message, only_fields, passages::reader_option, text, Issue, Level};
use super::closed_formula::closed_tex;

static NOTATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\\(?:all|some|one|setof|sumover|limto|fn|op|pred)\{").unwrap()
});
static FINGERPRINT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-f0-9]{8}$").unwrap());

fn formula_prose(value: &Yaml) -> bool {
    text(value).is_some_and(|text| !NOTATION.is_match(text))
}

// A structured bridge follows the explanation's order, which can differ from
// source order. It may skip lines, but never describe a line twice.
fn structured_bridge(passage: &Yaml, link: &Yaml) -> Result<()> {
    let walk = &link["walkthrough"];
    ensure!(formula_prose(&walk["purpose"]), "walkthrough.purpose に目的の本文が必要");
    let math = walk["math"].as_sequence().context("walkthrough.math に言明の配列が必要")?;
    let reading = walk["reading"].as_mapping().context("walkthrough.reading に言明ごとの説明が必要")?;
    ensure!(reading.len() == math.len() && math.iter().all(|id| {
        id.is_string() && reading.get(id).is_some_and(formula_prose)
    }), "walkthrough.reading に math の各言明の説明を過不足なく指定する");
    let span = |item: &Yaml| -> Result<(i64, i64)> {
        let start = item["line"].as_i64().context("line に開始行が必要")?;
        let end = item.get("through").unwrap_or(&item["line"]).as_i64().context("through に終了行が必要")?;
        ensure!(0 < start && start <= end, "行範囲が不正");
        Ok((start, end))
    };
    let (first, last) = span(link)?;
    let rows = walk["bridge"].as_sequence().filter(|rows| !rows.is_empty())
        .context("walkthrough.bridge に行ごとの証明が必要")?;
    let mut ids = HashSet::new();
    let mut ranges = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let n = index + 1;
        ensure!(only_fields(row, &["id", "line", "through", "text", "math", "book"])
            && row["id"].as_str().is_some_and(|id| ID.is_match(id) && ids.insert(id))
            && formula_prose(&row["text"]), "bridge の{n}件目の欄・ID・本文が不正");
        let (start, end) = span(row)?;
        ensure!(first <= start && end <= last, "bridge の{n}件目が参照行の範囲外");
        ranges.push((start, end));
        if let Some(target) = row.get("math") {
            ensure!(math.contains(target), "bridge の{n}件目の math が未登録");
        }
        if let Some(key) = row.get("book") {
            ensure!(key.as_str().is_some_and(|s| ID.is_match(s)) && sequence(&passage["links"])
                .filter(|l| l["key"] == *key && l["role"] == "book").count() == 1,
                "bridge の{n}件目に同じ詳読の書籍参照が必要");
        }
    }
    ranges.sort_unstable();
    ensure!(ranges.windows(2).all(|w| w[0].1 < w[1].0), "bridge の行範囲が重複");
    Ok(())
}

pub(in crate::research_harness::native::method) struct ClaimReadings {
    entries: Yaml,
    enabled: bool,
    require_code_walkthroughs: bool,
    require_points: bool,
    require_realizations: bool,
    max_main: i64,
}

impl ClaimReadings {
    pub fn entries(&self, passage: &str) -> impl Iterator<Item = &Yaml> {
        sequence(&self.entries[passage])
    }

    pub fn load(root: &Root, config: &toml::Table) -> Result<Self> {
        let reader = config.get("reader");
        let manifest = reader.and_then(|reader| reader.get("claim_readings"));
        let entries = if let Some(manifest) = manifest {
            let path = manifest.as_str().filter(|file| !file.trim().is_empty())
                .with_context(|| message("claim_path", &[]))?;
            let path = resolve(&root.path.join(path))?;
            ensure!(path.starts_with(&root.path), "{}", message("claim_path_local", &[]));
            let data = legacy_harness_yaml(&read(&path)?)?;
            ensure!(data.is_mapping(), "{}", message("claim_map", &[]));
            check_keys(&data)?;
            data
        } else {
            Yaml::Mapping(serde_yaml::Mapping::new())
        };
        Ok(Self {
            entries,
            enabled: manifest.is_some(),
            require_code_walkthroughs: reader_option(config, "require_code_walkthroughs"),
            require_points: reader_option(config, "require_points"),
            require_realizations: reader_option(config, "require_realizations"),
            max_main: reader.and_then(|reader| reader.get("max_main_per_section"))
                .and_then(toml::Value::as_integer).unwrap_or(2),
        })
    }

    fn check(&self, passages: &[(&str, &Yaml)]) -> Vec<Issue> {
        let mut issues = Vec::new();
        let mut add = |id, reason| issues.push(Issue::new(Level::Err, "CLAIM-READING", id, reason));
        if self.enabled {
            let by_id = passages.iter().map(|(_, passage)| (passage["id"].as_str().unwrap(), *passage))
                .collect::<BTreeMap<_, _>>();
            let known = self.entries.as_mapping().unwrap().keys().filter_map(Yaml::as_str).collect::<BTreeSet<_>>();
            for &id in by_id.keys().filter(|id| !known.contains(*id)) {
                add(id, message("claim_missing", &[]));
            }
            for id in known.iter().copied().filter(|id| !by_id.contains_key(id)) {
                add(id, message("claim_surplus", &[]));
            }
            for (&id, &passage) in by_id.iter().filter(|(id, _)| known.contains(*id)) {
                for reason in self.check_passage(id, passage) {
                    add(id, reason);
                }
            }
        }
        for (_, passage) in passages {
            let id = passage["id"].as_str().unwrap();
            for reason in self.check_walkthroughs(passage) {
                add(id, reason);
            }
        }
        if self.enabled {
            let by_id = passages.iter().map(|(_, passage)| (passage["id"].as_str().unwrap(), *passage))
                .collect::<BTreeMap<_, _>>();
            let mut per_section = BTreeMap::<String, Vec<&str>>::new();
            for (id, passage) in by_id {
                let owners = sequence(&self.entries[id]).filter(|entry| is_present(&entry["main"]));
                let section = yaml_text(&passage["at"]["section"]);
                per_section.entry(section).or_default().extend(owners.map(|_| id));
            }
            for (section, ids) in per_section {
                if !ids.is_empty() && ids.len() as i64 > self.max_main {
                    add(ids[0], message("claim_too_many_main", &[&section, &self.max_main.to_string()]));
                }
            }
        }
        issues
    }

    pub fn check_walkthroughs(&self, passage: &Yaml) -> Vec<String> {
        let mut errors = Vec::new();
        let links = sequence(&passage["links"]).collect::<Vec<_>>();
        let walks = links.iter().copied().filter(|link| link.get("walkthrough").is_some()).collect::<Vec<_>>();
        if self.require_code_walkthroughs {
            errors.extend(links.iter().filter(|link| link["role"].as_str() == Some("code") && link.get("walkthrough").is_none())
                .map(|link| message("walk_required", &[&yaml_text(&link["key"])])));
        }
        if walks.is_empty() {
            return errors;
        }
        if !self.enabled || !is_present(&passage["reading"]) {
            errors.push(message("walk_config", &[]));
            return errors;
        }
        let Some(id) = passage["id"].as_str() else { return errors };
        let entries = match self.entries.get(id) {
            None => &[][..],
            Some(entries) => match entries.as_sequence() {
                Some(entries) => entries.as_slice(),
                None => return vec![message("walk_claim_list", &[])],
            },
        };
        let claims = entries.iter().enumerate().filter_map(|(index, entry)| {
            Some((entry["id"].as_str()?, (index, entry)))
        }).collect::<HashMap<_, _>>();
        let mut seen = HashSet::new();
        for link in walks {
            let key = yaml_text(&link["key"]);
            let walk = &link["walkthrough"];
            if link["role"].as_str() != Some("code") || !walk.is_mapping() {
                errors.push(message("walk_type", &[&key]));
                continue;
            }
            if !link["design"].is_null() && !link["design"].as_str().is_some_and(|design| ID.is_match(design)) {
                errors.push(message("walk_variant", &[&key]));
            }
            let structured = walk["bridge"].is_sequence();
            let fields: &[&str] = if structured {
                &["claim", "bridge", "math", "realization", "fingerprint", "purpose", "reading"]
            } else {
                &["claim", "bridge", "math", "realization", "fingerprint"]
            };
            if !only_fields(walk, fields) {
                errors.push(message("walk_fields", &[&key]));
            }
            let code = walk["claim"].as_str().and_then(|id| claims.get(id).map(|(_, entry)| (id, *entry)));
            if let Some((id, code)) = code.filter(|(_, code)| code["kind"].as_str() == Some("code")) {
                if !sequence(&code["basis"]).any(|reference| reference == &link["key"]) {
                    errors.push(message("walk_code_basis", &[&key, id]));
                }
                if !seen.insert(id) {
                    errors.push(message("walk_dup_code", &[&key, id]));
                }
            } else {
                errors.push(message("walk_code", &[&key]));
            }
            if structured {
                if let Err(error) = structured_bridge(passage, link) {
                    errors.push(format!("{key}: {error}"));
                }
            } else if !formula_prose(&walk["bridge"]) {
                errors.push(message("walk_bridge", &[&key]));
            }
            let math = walk["math"].as_sequence().filter(|terms| !terms.is_empty()).and_then(|terms| {
                terms.iter().map(|term| {
                    let (index, target) = claims.get(term.as_str()?)?;
                    (target["kind"].as_str() == Some("math")).then_some(*index)
                }).collect::<Option<Vec<_>>>()
            });
            match math {
                None => errors.push(message("walk_math", &[&key])),
                Some(indices) if !indices.windows(2).all(|pair| pair[0] < pair[1]) => {
                    errors.push(message("walk_math_order", &[&key]));
                }
                _ => {}
            }
            errors.extend(self.check_realization(&walk["realization"]).into_iter().map(|error| format!("{key}: {error}")));
            if walk.get("fingerprint").is_some() && !walk["fingerprint"].as_str().is_some_and(|value| FINGERPRINT.is_match(value)) {
                errors.push(message("walk_bad_fingerprint", &[&key]));
            }
        }
        errors
    }

    fn check_realization(&self, rows: &Yaml) -> Vec<String> {
        if rows.is_null() {
            return if self.require_realizations { vec![message("realization_required", &[])] } else { Vec::new() };
        }
        let Some(rows) = rows.as_sequence().filter(|rows| !rows.is_empty()) else {
            return vec![message("realization_list", &[])];
        };
        let mut errors = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            let number = (index + 1).to_string();
            if !only_fields(row, &["math", "code", "kind", "holds", "outside", "error"]) {
                errors.push(message("realization_fields", &[&number]));
                continue;
            }
            for field in ["math", "code", "holds"] {
                if !formula_prose(&row[field]) {
                    errors.push(message("realization_body", &[&number, field]));
                }
            }
            let kind = row["kind"].as_str();
            if !matches!(kind, Some("equality" | "approximation" | "numerical" | "choice")) {
                errors.push(message("realization_kind", &[&number]));
            }
            if kind == Some("approximation") && !is_present(&row["error"]) {
                errors.push(message("realization_error", &[&number]));
            }
            for field in ["outside", "error"] {
                if row.get(field).is_some() && text(&row[field]).is_none() {
                    errors.push(message("realization_empty", &[&number, field]));
                }
            }
        }
        errors
    }

    pub fn walkthrough_fingerprint(&self, id: &str, link: &Yaml) -> Result<String> {
        let walk = &link["walkthrough"];
        let references = std::iter::once(&walk["claim"]).chain(sequence(&walk["math"]))
            .filter_map(Yaml::as_str).collect::<HashSet<_>>();
        let fields = ["id", "kind", "statement", "reason", "formula", "status"];
        let claims = sequence(&self.entries[id]).filter(|entry| entry["id"].as_str().is_some_and(|id| references.contains(id)))
            .map(|entry| fields.map(|field| (field, &entry[field])).into_iter().collect::<BTreeMap<_, _>>())
            .collect::<Vec<_>>();
        let mut data = serde_json::to_value(BTreeMap::from([
            ("line", &link["line"]), ("through", &link["through"]), ("card", &link["card"]), ("bridge", &walk["bridge"]),
        ]))?;
        data["claims"] = serde_json::to_value(claims)?;
        for key in ["realization", "purpose", "reading"] {
            if let Some(field) = walk.get(key) {
                data[key] = serde_json::to_value(field)?;
            }
        }
        Ok(hash(json_tokens(&data, false))[..8].to_owned())
    }

    fn check_passage(&self, passage_id: &str, passage: &Yaml) -> Vec<String> {
        let Some(entries) = self.entries[passage_id].as_sequence().filter(|entries| !entries.is_empty()) else {
            return vec![message("claim_list", &[])];
        };
        if !is_present(&passage["reading"]) {
            return vec![message("claim_no_reading", &[])];
        }
        let evidence = sequence(&passage["links"]).filter_map(|link| Some((link["key"].as_str()?, link)))
            .collect::<HashMap<_, _>>();
        let mut seen = HashSet::new();
        let mut errors = Vec::new();
        for entry in entries {
            let Some(id) = entry["id"].as_str().filter(|id| ID.is_match(id) && !seen.contains(id)) else {
                errors.push(message("claim_id", &[&yaml_text(&entry["id"])]));
                continue;
            };
            let kind = entry["kind"].as_str().unwrap_or_default();
            if !matches!(kind, "definition" | "math" | "cost" | "observation" | "cited" | "code") {
                errors.push(message("claim_kind", &[id]));
            }
            if !["title", "statement", "reason"].iter().all(|key| text(&entry[*key]).is_some()) {
                errors.push(message("claim_fields", &[id]));
            } else if NOTATION.is_match(entry["statement"].as_str().unwrap()) {
                errors.push(message("claim_notation", &[id]));
            }
            if (entry.get("point").is_some() || (self.require_points && matches!(kind, "definition" | "math" | "cost")))
                && !formula_prose(&entry["point"]) {
                errors.push(message("claim_point", &[id]));
            }
            if kind == "cost" && text(&entry["model"]).is_none() {
                errors.push(message("claim_model", &[id]));
            }
            if let Some(origin) = entry.get("origin") {
                errors.extend(check_origin(origin).into_iter().map(|error| format!("{id}: {error}")));
            } else if kind == "cited" {
                errors.push(message("claim_no_origin", &[id]));
            }
            let status = entry.get("status").map_or(Some("explained"), Yaml::as_str);
            if let Some(main) = entry.get("main") {
                if main.as_bool() != Some(true) || !matches!(kind, "definition" | "math") || status == Some("open") {
                    errors.push(message("claim_main", &[id]));
                }
            }
            if entry.get("setup").is_some() {
                errors.push(message("claim_setup", &[id]));
            }
            if !matches!(status, Some("explained" | "open")) {
                errors.push(message("claim_status", &[id]));
            }
            if entry.get("formula").is_some() || matches!(kind, "definition" | "math" | "code") {
                if let Err(error) = closed_tex(entry["formula"].as_str()) {
                    errors.push(format!("{id}: {error}"));
                }
            }
            for field in ["requires", "basis"] {
                let valid = entry.get(field).is_none_or(|values| values.as_sequence().is_some_and(|refs| {
                    refs.iter().all(|reference| reference.as_str().is_some_and(|reference| {
                        if field == "requires" { seen.contains(reference) } else { evidence.contains_key(reference) }
                    }))
                }));
                if !valid {
                    errors.push(message("claim_ref", &[id, field]));
                }
            }
            if matches!(kind, "observation" | "code") && entry.get("basis").is_none_or(Yaml::is_sequence) {
                let evidenced = sequence(&entry["basis"]).filter_map(|reference| evidence.get(reference.as_str()?))
                    .any(|link| match link["role"].as_str() {
                        Some("figure" | "run") => kind == "observation",
                        Some("code") => kind == "code",
                        _ => false,
                    });
                if !evidenced {
                    errors.push(message("claim_role", &[id]));
                }
            }
            seen.insert(id);
        }
        errors
    }
}

fn check_keys(value: &Yaml) -> Result<()> {
    for (key, child) in value.as_mapping().into_iter().flatten() {
        ensure!(key.is_string(), "{}", message("claim_duplicate", &[&legacy_yaml_repr(key)]));
        check_keys(child)?;
    }
    for child in sequence(value) {
        check_keys(child)?;
    }
    Ok(())
}

fn check_origin(origin: &Yaml) -> Vec<String> {
    if !only_fields(origin, &["src", "cite", "loc", "pdf_page", "relation", "note", "substitute"]) {
        return vec![message("origin_fields", &[])];
    }
    let mut issues = Vec::new();
    if let Some(substitute) = origin.get("substitute") {
        if text(substitute).is_none() || !is_present(&origin["src"]) {
            issues.push(message("origin_substitute", &[]));
        }
    }
    if text(&origin["src"]).is_none() && text(&origin["cite"]).is_none() {
        issues.push(message("origin_reference", &[]));
    }
    let relation = origin["relation"].as_str();
    if !matches!(relation, Some("agrees" | "hypotheses" | "stronger" | "weaker" | "differs" | "unchecked")) {
        issues.push(message("origin_relation", &[]));
    }
    if !origin["relation"].is_null() && !matches!(relation, Some("agrees" | "unchecked")) && !is_present(&origin["note"]) {
        issues.push(message("origin_note", &[]));
    }
    issues
}

pub(super) fn diagnostics(root: &Root, config: &toml::Table) -> Result<Vec<Issue>> {
    let readings = match ClaimReadings::load(root, config) {
        Ok(readings) => readings,
        Err(error) => return Ok(vec![Issue::new(Level::Err, "CLAIM-READING", "harness", error.to_string())]),
    };
    let passages = root.cards.iter().filter(|(_, card)| card.kind() == "map")
        .flat_map(|(id, card)| sequence(card.get("passages")).map(move |passage| (id.as_str(), passage)))
        .filter(|(_, passage)| passage["id"].is_string()
            && passage["links"].as_sequence().is_some_and(|links| links.iter().all(Yaml::is_mapping)))
        .collect::<Vec<_>>();
    let mut issues = readings.check(&passages);
    let invalid = issues.iter().map(|issue| issue.id.clone()).collect::<HashSet<_>>();
    let walked = passages.iter().flat_map(|(_, passage)| sequence(&passage["links"]))
        .filter(|link| link.get("walkthrough").is_some()).filter_map(|link| link["card"].as_str()).collect::<HashSet<_>>();
    let require_lineage = reader_option(config, "require_lineage");
    for (id, card) in root.cards.iter().filter(|(_, card)| card.kind() == "step") {
        let errors = check_lineage(root, card).unwrap_or_else(|| {
            if require_lineage && walked.contains(id.as_str()) { vec![message("claimed_lineage", &[])] } else { Vec::new() }
        });
        issues.extend(errors.into_iter().map(|error| Issue::new(Level::Err, "LINEAGE", id, error)));
    }
    for (id, entries) in readings.entries.as_mapping().into_iter().flatten() {
        for entry in sequence(entries) {
            let source = &entry["origin"]["src"];
            if is_present(source) && source.as_str().and_then(|src| root.card(src)).is_none_or(|card| card.kind() != "source") {
                let error = message("origin_source", &[&yaml_text(&entry["id"]), &yaml_text(source)]);
                issues.push(Issue::new(Level::Err, "CLAIM-READING", id.as_str().unwrap(), error));
            }
        }
    }
    for (map, passage) in passages {
        let id = passage["id"].as_str().unwrap();
        if invalid.contains(id) {
            continue;
        }
        for link in sequence(&passage["links"]).filter(|link| link.get("walkthrough").is_some()) {
            let fingerprint = readings.walkthrough_fingerprint(id, link)?;
            if link["walkthrough"]["fingerprint"].as_str() != Some(&fingerprint) {
                let error = message("stale_walkthrough", &[id, &yaml_text(&link["key"])]);
                issues.push(Issue::new(Level::Warn, "STALE-PASSAGE", map, error));
            }
        }
    }
    Ok(issues)
}

fn check_lineage(root: &Root, card: &Card) -> Option<Vec<String>> {
    let lineage = card.get("lineage");
    if lineage.is_null() {
        return None;
    }
    if !only_fields(lineage, &["proposal", "intent", "code", "follows", "differences", "status", "substitute"]) {
        return Some(vec![message("lineage_fields", &[])]);
    }
    let mut errors = Vec::new();
    let proposal = &lineage["proposal"];
    if !only_fields(proposal, &["src", "loc", "pdf_page"]) || text(&proposal["loc"]).is_none() {
        errors.push(message("lineage_proposal", &[]));
    } else if proposal["src"].as_str().and_then(|id| root.card(id))
        .is_none_or(|target| !matches!(target.kind(), "source" | "src")) {
        errors.push(message("lineage_source", &[&yaml_text(&proposal["src"])]));
    }
    for field in ["intent", "differences"] {
        if text(&lineage[field]).is_none() {
            errors.push(message("lineage_body", &[field]));
        }
    }
    if !matches!(lineage["code"].as_str(), Some("author" | "library" | "reader" | "ai")) {
        errors.push(message("lineage_kind", &[]));
    }
    if !matches!(lineage["status"].as_str(), Some("checked" | "open")) {
        errors.push(message("lineage_status", &[]));
    }
    for (field, key) in [("substitute", "lineage_substitute"), ("follows", "lineage_follows")] {
        if lineage.get(field).is_some() && text(&lineage[field]).is_none() {
            errors.push(message(key, &[]));
        }
    }
    Some(errors)
}
