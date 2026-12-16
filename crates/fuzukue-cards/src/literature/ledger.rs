//! Local search ledgers use the same YAML, IDs and review fingerprints as export.
//! Only an explicitly selected hit is screened or turned into an evidence record.
use std::{borrow::Cow, fs, io::Write as _};

use serde_json::{json, Value as Json};

use super::*;
use crate::translation::yaml::{self, Event};

mod adapters;
pub use adapters::{parse_search_ids, project_summaries, validate_response};

const HIT_LIMIT: usize = 40_000;

pub(super) fn hits(raw: &str) -> impl Iterator<Item = (Cow<'_, str>, Option<Json>)> {
    raw.split([
        '\r', '\n', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}',
    ])
    .map(|line| line.trim_matches(space))
    .filter(|line| !line.is_empty())
    .map(|line| {
        let mut row = serde_json::from_str::<Json>(line).ok();
        let inline = row
            .as_mut()
            .and_then(Json::as_object_mut)
            .and_then(|row| row.remove("decisions"));
        let id = match row.as_ref().and_then(|row| row.get("id")) {
            Some(Json::String(id)) => Cow::Owned(id.clone()),
            Some(Json::Number(id)) => Cow::Owned(id.to_string()),
            _ => Cow::Borrowed(line),
        };
        (id, inline)
    })
}

pub(super) fn count_search_ids(raw: &str, meta: &Mapping) -> (usize, usize) {
    let decisions = meta.get("decisions").and_then(Value::as_mapping);
    let mut total = 0;
    let mut screened = 0;
    for (id, inline) in hits(raw) {
        total += 1;
        if inline.is_some() || decisions.is_some_and(|d| d.contains_key(id.as_ref())) {
            screened += 1;
        }
    }
    (total, screened)
}

pub(super) fn ids<'a>(harness: &'a Harness, search: &Metadata) -> Option<&'a str> {
    let path = Path::new(string(search.fields.get("ids_file"))?);
    harness.search_id_files.get(path).map(String::as_str)
}

fn ledger(harness: &Harness, selected: Option<&str>) -> Result<Json> {
    let mut rows = Vec::new();
    for (id, search) in &harness.searches {
        if selected.is_some_and(|name| name != id) {
            continue;
        }
        let fields = &search.fields;
        let raw = ids(harness, search);
        let mut row = json!({
            "id": id, "date": fields.get("date").or_else(|| fields.get("searched_at")),
            "src": fields.get("src"), "hits": fields.get("hits"), "screened": fields.get("screened")
        });
        if let Some(raw) = raw {
            let (total, screened) = count_search_ids(raw, fields);
            row["hits"] = json!(total);
            row["screened"] = json!(screened);
            row["remaining"] = json!(total - screened);
        }
        // Only an explicit lookup returns search terms and individual decisions.
        if selected.is_some() {
            row["query"] = json!(fields.get("query"));
            row["source_snapshot"] = json!(fields.get("source_snapshot"));
            row["ids_file"] = json!(fields.get("ids_file"));
            row["decisions"] = json!(fields.get("decisions"));
            if let Some(raw) = raw {
                let mut results = Vec::new();
                for (id, inline) in hits(raw) {
                    ensure!(results.len() < HIT_LIMIT, "too many search hits for detail");
                    let mut hit = json!({"id":id});
                    if let Some(decision) = inline {
                        hit["decisions"] = decision;
                    }
                    results.push(hit);
                }
                row["results"] = Json::Array(results);
            }
            row["records"] = Json::Array(harness.records.iter()
                .filter(|(_, record)| string(record.fields.get("search")) == Some(id))
                .map(|(record_id, record)| json!({
                    "id":record_id, "hit":record.fields.get("hit"), "src":record.fields.get("src"),
                    "loc":record.fields.get("loc"), "source_snapshot":record.fields.get("source_snapshot")
                })).collect());
        }
        rows.push(row);
    }
    ensure!(selected.is_none() || !rows.is_empty(), "unknown search");
    Ok(json!({"version":1, "searches":rows, "reviews":harness.summary().reviews}))
}

fn new_id(harness: &Harness, id: &str) -> Result<()> {
    valid_id(id)?;
    ensure!(index::relative(id), "expected a single filename-safe ID");
    ensure!(
        !harness.sources.contains_key(id) && !harness.fingerprints.contains_key(id),
        "ID already exists"
    );
    Ok(())
}

fn read_entry(root: &Path, file: &str, harness: &Harness) -> Result<Mapping> {
    ensure!(
        index::relative(file),
        "expected a corpus-relative input file"
    );
    let mut input = Input::new(root)?;
    let raw = input.read(Path::new(file))?;
    let mut fields = mapping(input.parse_yaml(&raw)?.value)?;
    let src = id_field(&fields, "src")?;
    let source = &harness
        .sources
        .get(&src)
        .context("unknown source card")?
        .metadata
        .fields;
    let mut snapshot = Mapping::new();
    for name in ["id", "title", "license", "terms_url"] {
        if let Some(field) = source.get(name) {
            snapshot.insert(name.into(), field.clone());
        }
    }
    ensure!(
        fields
            .insert("source_snapshot".into(), Value::Mapping(snapshot))
            .is_none(),
        "source_snapshot is supplied by the source card"
    );
    Ok(fields)
}

fn import(root: &Path, harness: &Harness, search: &str, file: &str) -> Result<()> {
    new_id(harness, search)?;
    let fields = read_entry(root, file, harness)?;
    if fields.contains_key("id") {
        ensure!(id_field(&fields, "id")? == search, "search ID mismatch");
    }
    for field in ["query", "date", "ids_file"] {
        ensure!(
            string(fields.get(field)).is_some_and(|s| !s.trim().is_empty()),
            "missing search {field}"
        );
    }
    let path = string(fields.get("ids_file")).unwrap();
    ensure!(index::relative(path), "expected corpus-relative search IDs");
    let raw = Input::new(root)?.read(Path::new(path))?;
    let decisions = fields
        .get("decisions")
        .map(|value| value.as_mapping().context("expected a decisions mapping"))
        .transpose()?;
    let mut unique = BTreeSet::new();
    for (id, inline) in hits(&raw) {
        ensure!(
            id.len() <= 1024
                && !id.trim().is_empty()
                && !id.chars().any(char::is_control)
                && !id.starts_with(['{', '[']),
            "expected a plain ID or a JSON row with an id"
        );
        ensure!(
            inline.is_none() || !decisions.is_some_and(|d| d.contains_key(id.as_ref())),
            "conflicting screening decisions"
        );
        ensure!(unique.insert(id), "duplicate search hit");
        ensure!(unique.len() <= HIT_LIMIT, "too many search hits");
    }
    ensure!(!unique.is_empty(), "empty search");
    if let Some(decisions) = decisions {
        ensure!(
            decisions
                .keys()
                .all(|id| id.as_str().is_some_and(|id| unique.contains(id))),
            "decision for unknown search hit"
        );
    }
    let path = PathBuf::from(format!("search/{search}.yaml"));
    publish(root, &path, None, Value::Mapping(fields))
}

fn selected<'a>(
    harness: &'a Harness,
    name: &str,
    hit: &str,
) -> Result<(&'a Metadata, Option<Json>)> {
    let search = harness.searches.get(name).context("unknown search")?;
    let raw = ids(harness, search).context("search has no local IDs")?;
    let mut matches = hits(raw).filter(|(id, _)| id == hit);
    let (_, inline) = matches.next().context("unknown search hit")?;
    ensure!(matches.next().is_none(), "ambiguous search hit");
    let decision = search
        .fields
        .get("decisions")
        .and_then(Value::as_mapping)
        .and_then(|map| map.get(hit))
        .map(serde_json::to_value)
        .transpose()?;
    ensure!(
        inline.is_none() || decision.is_none(),
        "conflicting screening decisions"
    );
    Ok((search, inline.or(decision)))
}

fn record(root: &Path, harness: &Harness, search: &str, hit: &str, file: &str) -> Result<()> {
    let (_, decision) = selected(harness, search, hit)?;
    let decision = decision.context("screen the hit before recording evidence")?;
    ensure!(
        decision == "include" || decision["decision"] == "include",
        "hit was not included"
    );
    let mut fields = read_entry(root, file, harness)?;
    let id = id_field(&fields, "id")?;
    new_id(harness, &id)?;
    ensure!(
        string(fields.get("loc")).is_some_and(|loc| !loc.trim().is_empty())
            && fields.get("about").is_some_and(truthy),
        "record requires loc and about"
    );
    for (key, value) in [("search", search), ("hit", hit)] {
        ensure!(
            fields.insert(key.into(), value.into()).is_none(),
            "{key} is supplied by the search"
        );
    }
    let ext = references(&fields, "ext", "card")?;
    if !ext.iter().any(|target| target == search) {
        // A reference can be a mapping containing its own provenance or conditions.
        let mut links = match fields.remove("ext") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Sequence(values)) => values,
            Some(value) => vec![value],
        };
        links.push(search.into());
        fields.insert("ext".into(), Value::Sequence(links));
    }
    let path = PathBuf::from(format!("pool/records/{id}.yaml"));
    publish(
        root,
        &path,
        None,
        Value::Sequence(vec![Value::Mapping(fields)]),
    )
}

fn read_choices(root: &Path, file: &str) -> Result<BTreeMap<String, Json>> {
    ensure!(
        index::relative(file),
        "expected a corpus-relative decisions file"
    );
    let mut input = Input::new(root)?;
    let raw = input.read(Path::new(file))?;
    let values = mapping(input.parse_yaml(&raw)?.value)?;
    ensure!(
        (1..=HIT_LIMIT).contains(&values.len()),
        "empty or oversized selection"
    );
    let mut choices = BTreeMap::new();
    for (hit, value) in values {
        let hit = hit.as_str().context("expected a search hit ID")?;
        let choice = serde_json::to_value(value)?;
        let decision = if let Some(object) = choice.as_object() {
            ensure!(
                object
                    .keys()
                    .all(|k| matches!(k.as_str(), "decision" | "reason"))
                    && object.get("reason").is_none_or(Json::is_string),
                "expected decision and optional reason"
            );
            choice["decision"].as_str()
        } else {
            choice.as_str()
        };
        ensure!(
            matches!(decision, Some("include" | "exclude")),
            "expected include or exclude"
        );
        choices.insert(hit.to_owned(), choice);
    }
    Ok(choices)
}

// Validate all requested outcomes before changing the ledger. One pass over
// the hit list and one YAML insertion, even for a large screening round.
fn screen(
    root: &Path,
    harness: &Harness,
    name: &str,
    choices: BTreeMap<String, Json>,
) -> Result<()> {
    let search = harness.searches.get(name).context("unknown search")?;
    let raw = ids(harness, search).context("search has no local IDs")?;
    let mut matched = BTreeSet::new();
    for (hit, inline) in hits(raw) {
        if choices.contains_key(hit.as_ref()) {
            ensure!(inline.is_none(), "hit already screened");
            ensure!(matched.insert(hit), "ambiguous search hit");
        }
    }
    ensure!(matched.len() == choices.len(), "unknown search hit");
    let mut fields = search.fields.clone();
    let existing = fields.contains_key("decisions");
    if !existing {
        fields.insert("decisions".into(), Value::Mapping(Mapping::new()));
    }
    let decisions = fields
        .get_mut("decisions")
        .unwrap()
        .as_mapping_mut()
        .context("expected a decisions mapping")?;
    let nonempty = !existing || !decisions.is_empty();
    let mut entries = Vec::with_capacity(choices.len());
    for (hit, choice) in choices {
        entries.push(format!("{}: {choice}", serde_json::to_string(&hit)?));
        ensure!(
            decisions
                .insert(hit.into(), serde_yaml::to_value(&choice)?)
                .is_none(),
            "hit already screened"
        );
    }
    let mut input = Input::new(root)?;
    let original = input.read(&search.path)?;
    let mut depth = 0;
    let mut key = true;
    let mut at_decisions = false;
    let mut position = None;
    yaml::visit(&original, |event, span| {
        if let Event::Mapping {
            flow, anchor: None, ..
        } = event
        {
            if (!existing && depth == 0) || (depth == 1 && at_decisions && !key) {
                position = Some((span.end, flow));
            }
        }
        if depth == 1 && !matches!(event, Event::End) {
            if key {
                at_decisions = matches!(&event, Event::Scalar(s) if s.value == "decisions");
            }
            key = !key;
        }
        match event {
            Event::Mapping { .. } | Event::Sequence { .. } => depth += 1,
            Event::End => depth -= 1,
            _ => {}
        }
        Ok(())
    })?;
    let (offset, flow) = position.context("expected a direct search decisions mapping")?;
    let prefix = original.get(..offset).context("invalid YAML offset")?;
    let mut entry = if existing {
        entries.join(", ")
    } else {
        format!("decisions: {{{}}}", entries.join(", "))
    };
    if flow {
        if nonempty {
            entry.push_str(", ");
        }
    } else {
        let indent = prefix.rsplit('\n').next().unwrap_or_default();
        let line = if original.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let separator = format!("{line}{indent}");
        if existing {
            entry = entries.join(&separator);
        }
        entry.push_str(&separator);
    }
    let source = string(search.fields.get("ids_file")).context("missing IDs file")?;
    ensure!(
        input.read(Path::new(source))? == raw,
        "search hit list changed, retry"
    );
    let mut edited = original.clone();
    edited.insert_str(offset, &entry);
    publish(
        root,
        &search.path,
        Some((original, edited)),
        Value::Mapping(fields),
    )
}

fn text_for_new_entry(root: &Path, expected: &Value) -> Result<String> {
    let text = serde_json::to_string_pretty(expected)? + "\n";
    validate_entry(root, &text, expected)?;
    Ok(text)
}

fn validate_entry(root: &Path, text: &str, expected: &Value) -> Result<()> {
    ensure!(
        text.len() <= input::FILE_LIMIT,
        "entry exceeds the file limit"
    );
    ensure!(
        &Input::new(root)?.parse_yaml(text)?.value == expected,
        "cannot save entry without changing metadata"
    );
    Ok(())
}

fn stage(root: &Path, text: &str) -> Result<tempfile::NamedTempFile> {
    let mut staged = tempfile::NamedTempFile::new_in(root)?;
    staged.write_all(text.as_bytes())?;
    staged.as_file().sync_all()?;
    Ok(staged)
}

fn prepare_directory(root: &Path, path: &Path) -> Result<()> {
    ensure!(
        path.components()
            .all(|c| matches!(c, std::path::Component::Normal(_))),
        "invalid output path"
    );
    let mut directory = root.to_owned();
    for name in path.parent().unwrap().iter() {
        directory.push(name);
        match fs::create_dir(&directory) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        input::open_directory(&directory)?;
    }
    Ok(())
}

pub(super) fn create_text(root: &Path, path: &Path, text: &str) -> Result<()> {
    prepare_directory(root, path)?;
    stage(root, text)?.persist_noclobber(root.join(path))?;
    Ok(())
}

pub(super) fn publish(
    root: &Path,
    path: &Path,
    edit: Option<(String, String)>,
    expected: Value,
) -> Result<()> {
    let (old, text) = match edit {
        Some((old, text)) => {
            validate_entry(root, &text, &expected)?;
            (Some(old), text)
        }
        None => (None, text_for_new_entry(root, &expected)?),
    };
    prepare_directory(root, path)?;
    let staged = stage(root, &text)?;
    let dest = root.join(path);
    if let Some(old) = old {
        ensure!(
            Input::new(root)?.read(path)? == old,
            "entry changed, retry the edit"
        );
        ensure!(
            !fs::metadata(&dest)?.permissions().readonly(),
            "read-only entry"
        );
        staged.persist(&dest)?;
    } else {
        staged.persist_noclobber(&dest)?;
    }
    Ok(())
}

pub(super) fn run(root: &Path, explicit: bool, args: &[String]) -> Result<bool> {
    let command = args[0].as_str();
    let writing = command != "ledger";
    ensure!(
        !writing || explicit,
        "literature {command} requires an explicit --root"
    );
    #[cfg(unix)]
    let _lock = if writing {
        let dir = input::open_directory(root)?;
        rustix::fs::flock(&dir, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .context("another literature edit is active")?;
        Some(dir)
    } else {
        None
    };
    let harness = Harness::load(root)?;
    let result = match (command, &args[1..]) {
        ("ledger", [rest @ .., flag]) if flag == "--json" && rest.len() <= 1 => {
            ledger(&harness, rest.first().map(String::as_str))?
        }
        ("import", [search, file, provider, response]) => {
            adapters::import(root, &harness, search, file, provider, response)?
        }
        ("import", [search, file]) => {
            import(root, &harness, search, file)?;
            json!({"imported":true})
        }
        ("screen", [search, flag, file]) if flag == "--batch" && !matches!(file.as_str(), "include" | "exclude") => {
            let choices = read_choices(root, file)?;
            let count = choices.len();
            screen(root, &harness, search, choices)?;
            json!({"screened":true,"count": count})
        }
        ("screen", [search, hit, choice, reason @ ..]) => {
            ensure!(matches!(choice.as_str(), "include" | "exclude") && reason.len() <= 1,
                "expected include|exclude [REASON]");
            let choice = match reason.first() {
                Some(reason) => json!({"decision":choice,"reason":reason}),
                None => json!(choice),
            };
            screen(root, &harness, search, BTreeMap::from([(hit.to_owned(), choice)]))?;
            json!({"screened":true})
        }
        ("record", [search, hit, file]) => {
            record(root, &harness, search, hit, file)?;
            json!({"recorded":true})
        }
        _ => bail!("expected ledger [SEARCH] --json | import SEARCH FILE [--openalex FILE | --crossref FILE | --pubmed FILE | --pmc FILE] | screen SEARCH --batch FILE | screen SEARCH HIT include|exclude [REASON] | record SEARCH HIT FILE"),
    };
    println!("{result}");
    Ok(true)
}
