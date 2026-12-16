//! Adapt an explicitly selected, saved metadata response to the local ledger.
//! No network access, credential handling, remote lookups or article downloads.
use super::*;

mod citations;
pub use citations::{parse_search_ids, project_summaries};

const BATCH_LIMIT: usize = 2_000;

fn optional_text(value: &Json) -> Result<Option<&str>> {
    if value.is_null() {
        return Ok(None);
    }
    let text = value.as_str().context("expected a text metadata field")?;
    ensure!(
        text.len() <= 8192 && !text.contains('\0'),
        "invalid metadata text"
    );
    Ok(Some(text))
}

fn doi(value: &Json) -> Result<Option<&str>> {
    let Some(id) = optional_text(value)? else {
        return Ok(None);
    };
    let id = id.strip_prefix("https://doi.org/").unwrap_or(id);
    ensure!(
        id.len() <= 512
            && id.starts_with("10.")
            && id
                .split_once('/')
                .is_some_and(|(owner, key)| owner.len() > 3 && !key.is_empty())
            && !id.chars().any(|c| c.is_control() || space(c)),
        "invalid DOI"
    );
    Ok(Some(id))
}

fn openalex(work: &Json) -> Result<(&str, Json)> {
    let raw = work["id"].as_str().context("missing OpenAlex work ID")?;
    let id = raw.strip_prefix("https://openalex.org/").unwrap_or(raw);
    ensure!(
        (2..=32).contains(&id.len())
            && id.starts_with('W')
            && id.as_bytes()[1..].iter().all(u8::is_ascii_digit),
        "invalid OpenAlex work ID"
    );
    let location = if work["best_oa_location"].is_object() {
        &work["best_oa_location"]
    } else {
        &work["primary_location"]
    };
    let title = optional_text(&work["display_name"])?.or(optional_text(&work["title"])?);
    let meta = json!({
        "title": title, "doi": doi(&work["doi"])?,
        "year": work["publication_year"].as_u64(),
        "oa": work["open_access"]["is_oa"].as_bool(),
        "oa_status": optional_text(&work["open_access"]["oa_status"])?,
        "license": optional_text(&location["license"])?,
    });
    Ok((id, meta))
}

fn crossref(work: &Json) -> Result<(&str, Json)> {
    let id = doi(&work["DOI"])?.context("missing Crossref DOI")?;
    let meta = json!({
        "title": optional_text(&work["title"][0])?, "doi": id,
        "year": work["issued"]["date-parts"][0][0].as_u64(),
        "license": optional_text(&work["license"][0]["URL"])?,
    });
    Ok((id, meta))
}

struct Hits<'a> {
    database: &'static str,
    ids: Vec<Cow<'a, str>>,
    metadata: Mapping,
    total: &'a Json,
}

fn hits<'a>(provider: &str, value: &'a Json) -> Result<Hits<'a>> {
    let (database, rows, total) = match provider {
        "--openalex" => ("OpenAlex", &value["results"], &value["meta"]["count"]),
        "--crossref" => (
            "Crossref",
            &value["message"]["items"],
            &value["message"]["total-results"],
        ),
        _ => bail!("expected --openalex or --crossref"),
    };
    let rows = rows.as_array().context("missing search results array")?;
    ensure!(
        (1..=BATCH_LIMIT).contains(&rows.len()),
        "expected 1 to {BATCH_LIMIT} results"
    );
    ensure!(
        total.is_null() || total.as_u64().is_some_and(|n| n >= rows.len() as u64),
        "invalid reported result count"
    );
    let mut ids = Vec::new();
    let mut metadata = Mapping::new();
    for row in rows {
        let (id, hit) = if provider == "--openalex" {
            openalex(row)?
        } else {
            crossref(row)?
        };
        ensure!(
            metadata
                .insert(id.into(), serde_yaml::to_value(&hit)?)
                .is_none(),
            "duplicate search hit"
        );
        ids.push(Cow::Borrowed(id));
    }
    Ok(Hits {
        database,
        ids,
        metadata,
        total,
    })
}

fn response(root: &Path, raw: &str) -> Result<Json> {
    ensure!(raw.len() <= input::FILE_LIMIT, "response too large");
    let value = serde_json::from_str(raw)?;
    // Reject duplicate keys before projecting any fields or publishing.
    Input::new(root)?.parse_yaml(raw)?;
    Ok(value)
}

/// Validate a newly fetched response against exactly the offline import rules.
pub fn validate_response(root: &Path, provider: &str, raw: &str) -> Result<usize> {
    Ok(hits(provider, &response(root, raw)?)?.ids.len())
}

pub(super) fn import(
    root: &Path,
    harness: &Harness,
    search: &str,
    descriptor: &str,
    provider: &str,
    response: &str,
) -> Result<Json> {
    new_id(harness, search)?;
    let mut fields = read_entry(root, descriptor, harness)?;
    if fields.contains_key("id") {
        ensure!(id_field(&fields, "id")? == search, "search ID mismatch");
    }
    for key in ["query", "date"] {
        ensure!(
            string(fields.get(key)).is_some_and(|s| !s.trim().is_empty()),
            "missing search {key}"
        );
    }
    ensure!(
        index::relative(response),
        "expected a corpus-relative response"
    );
    let mut input = Input::new(root)?;
    let raw = input.read(Path::new(response))?;
    let value: Json = serde_json::from_str(&raw).context("expected a saved JSON response")?;
    // The corpus parser rejects duplicate JSON object keys, including nested ones.
    input.parse_yaml(&raw)?;
    let Hits {
        database,
        ids,
        metadata,
        total,
    } = match provider {
        "--pubmed" | "--pmc" => citations::summaries(provider, &value)?,
        "--openalex" | "--crossref" => hits(provider, &value)?,
        _ => bail!("expected --openalex, --crossref, --pubmed or --pmc"),
    };
    let mut raw_ids = ids.join("\n");
    let mut id_hash = Fingerprint::default();
    id_hash.write_str(&raw_ids)?;
    raw_ids.push('\n');
    let path = format!("search/{search}-ids.txt");
    for (key, value) in [
        ("database", Value::from(database)),
        ("count", serde_yaml::to_value(ids.len())?),
        ("reported_total", serde_yaml::to_value(total)?),
        ("hits", Value::Mapping(metadata)),
        ("ids_file", Value::from(path.as_str())),
        ("ids_fp", Value::from(id_hash.finish())),
        ("decisions", Value::Mapping(Mapping::new())),
    ] {
        ensure!(
            fields.insert(key.into(), value).is_none(),
            "{key} is derived from the response"
        );
    }
    let ledger = PathBuf::from(format!("search/{search}.yaml"));
    let body = text_for_new_entry(root, &Value::Mapping(fields))?;
    ensure!(
        input::checked_metadata(root, &ledger)?.is_none(),
        "search already exists"
    );
    let folder = root.join("search");
    if let Err(e) = fs::create_dir(&folder) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e.into());
        }
    }
    input::open_directory(&folder)?;
    // Stage both files before publishing. The ledger is the commit point.
    // A crash between the two may leave an unreferenced ID list. A retry may
    // reuse it only when the bytes match exactly. Never overwrite either file.
    let ids_file = stage(root, &raw_ids)?;
    let metadata_file = stage(root, &body)?;
    if let Some(existing) = input.read_optional(Path::new(&path))? {
        ensure!(existing == raw_ids, "search ID file is occupied");
    } else {
        ensure!(
            !harness.search_id_files.contains_key(Path::new(&path)),
            "search ID file is in use"
        );
        ids_file.persist_noclobber(root.join(&path))?;
    }
    ensure!(
        input.read(Path::new(&path))? == raw_ids,
        "search IDs changed during import"
    );
    metadata_file.persist_noclobber(root.join(ledger))?;
    Ok(json!({"imported": true, "hits": ids.len(), "database": database}))
}
