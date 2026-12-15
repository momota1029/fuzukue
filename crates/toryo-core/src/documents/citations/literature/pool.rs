//! The original harness format in literature-design §1.1, without executing
//! harness.toml, following arbitrary paths or reading notes as statements.
use super::{document_path, Error, LiteratureIssue, LiteratureItem, Path, Projection, Rows};
use crate::bibtex;
use fuzukue_server_protocol::citations::{EvidenceRole, LiteratureMatch, ReviewProvenance};
use regex::Regex;
use serde_yaml::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    sync::LazyLock,
};

type Result<T> = std::result::Result<T, LiteratureIssue>;

fn invalid(path: &str) -> LiteratureIssue {
    LiteratureIssue::InvalidPool {
        path: path.chars().take(320).collect(),
    }
}

struct Input<'a> {
    root: &'a Path,
    remaining: usize,
    files: usize,
}

impl Input<'_> {
    fn list(&mut self, dir: &str, extension: &str) -> Result<Vec<String>> {
        let path = match document_path(self.root, dir) {
            Ok(path) => path,
            Err(Error::NotFound) => return Ok(vec![]),
            Err(_) => return Err(invalid(dir)),
        };
        let mut paths = Vec::new();
        for item in fs::read_dir(path).map_err(|_| invalid(dir))? {
            self.files = self
                .files
                .checked_sub(1)
                .ok_or(LiteratureIssue::LimitExceeded)?;
            let name = item.map_err(|_| invalid(dir))?.file_name();
            let name = name.to_str().ok_or_else(|| invalid(dir))?;
            if name.ends_with(extension) {
                paths.push(format!("{dir}/{name}"));
            }
        }
        paths.sort();
        Ok(paths)
    }

    fn read(&mut self, relative: &str) -> Result<String> {
        let path = document_path(self.root, relative).map_err(|_| invalid(relative))?;
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(invalid(relative));
        }
        let limit = self.remaining.min(2 * 1024 * 1024);
        let mut text = String::new();
        fs::File::open(path)
            .and_then(|f| f.take(limit as u64 + 1).read_to_string(&mut text))
            .map_err(|_| invalid(relative))?;
        if text.len() > limit {
            return Err(LiteratureIssue::LimitExceeded);
        }
        self.remaining -= text.len();
        Ok(text.replace("\r\n", "\n"))
    }
}

fn yaml(path: &str, text: &str) -> Result<Value> {
    // No alias expansion in this profile, including in ignored extension fields.
    static ALIAS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)(?:^|[\s,\[{:])\*[^\s,\]}]+").unwrap());
    if ALIAS.is_match(text) {
        return Err(invalid(path));
    }
    serde_yaml::from_str(text).map_err(|_| invalid(path))
}

fn card<'a>(path: &str, text: &'a str) -> Result<(Value, &'a str)> {
    let text = text
        .trim_start_matches('\u{feff}')
        .strip_prefix("---\n")
        .ok_or_else(|| invalid(path))?;
    let (front, body) = text
        .split_once("\n---\n")
        .or_else(|| text.strip_suffix("\n---").map(|front| (front, "")))
        .ok_or_else(|| invalid(path))?;
    let front = yaml(path, front)?;
    let id = required(&front, "id", path)?;
    if Path::new(path).file_stem().and_then(|s| s.to_str()) != Some(id) {
        return Err(invalid(path));
    }
    Ok((front, body))
}

fn required<'a>(value: &'a Value, key: &str, path: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains(['/', '\\', ':', '\0']))
        .ok_or_else(|| invalid(path))
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn statement(path: &str, body: &str) -> Result<String> {
    let mut lines = Vec::new();
    let mut found = false;
    let mut inside = false;
    for line in body.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            inside = matches!(title.trim(), "文" | "Statement");
            if inside && found {
                return Err(invalid(path));
            }
            found |= inside;
        } else if line.starts_with("# ") {
            inside = false;
        } else if inside {
            lines.push(line);
        }
    }
    let text = lines.join("\n");
    if text.trim().is_empty() {
        return Err(invalid(path));
    }
    Ok(text.trim().to_owned())
}

fn doi(value: &str) -> Option<String> {
    let value = value.trim().to_ascii_lowercase();
    let id = ["https://doi.org/", "http://doi.org/", "doi:"]
        .iter()
        .find_map(|prefix| value.strip_prefix(prefix))
        .unwrap_or(&value)
        .trim();
    (id.starts_with("10.") && id.contains('/')).then(|| id.to_owned())
}

fn arxiv(value: &str) -> Option<&str> {
    let value = value.trim();
    let id = value.strip_prefix("arXiv:").unwrap_or(value);
    let base = id
        .rsplit_once('v')
        .filter(|(_, v)| !v.is_empty() && v.bytes().all(|c| c.is_ascii_digit()))
        .map_or(id, |(base, _)| base);
    (!base.is_empty()).then_some(base)
}

fn arxiv_entry(entry: &bibtex::Entry) -> Option<&str> {
    if entry
        .fields
        .get("archiveprefix")?
        .eq_ignore_ascii_case("arxiv")
    {
        return entry.fields.get("eprint").map(String::as_str);
    }
    None
}

fn candidate(source: &Value, key: &str, entry: &bibtex::Entry) -> Option<LiteratureMatch> {
    if source["bibkey"].as_str() == Some(key) {
        return Some(LiteratureMatch::Bibkey);
    }
    if let Some(id) = entry.fields.get("doi").and_then(|s| doi(s)) {
        if source["doi"].as_str().and_then(doi).as_ref() == Some(&id) {
            return Some(LiteratureMatch::Doi);
        }
    }
    if let Some(id) = arxiv_entry(entry).and_then(arxiv) {
        if source["arxiv"].as_str().and_then(arxiv) == Some(id) {
            return Some(LiteratureMatch::Arxiv);
        }
    }
    None
}

struct Claim {
    id: String,
    statement: String,
    edges: Vec<(EvidenceRole, String)>,
}

fn claims(input: &mut Input) -> Result<Vec<Claim>> {
    let mut claims = Vec::new();
    for path in input.list("pool/claims", ".md")? {
        let text = input.read(&path)?;
        let (front, body) = card(&path, &text)?;
        match front["kind"].as_str() {
            Some("claim") => (),
            Some("gap") => continue,
            _ => return Err(invalid(&path)),
        }
        let mut edges = Vec::new();
        for (name, role) in [
            ("supports", EvidenceRole::Supports),
            ("against", EvidenceRole::Against),
            ("null", EvidenceRole::Null),
            ("context", EvidenceRole::Context),
        ] {
            let mut ids = front.get(name);
            if name == "null" {
                if let Some(bare) = front.get(Value::Null) {
                    if ids.is_some() {
                        return Err(invalid(&path));
                    }
                    ids = Some(bare);
                }
            }
            if let Some(ids) = ids {
                for id in ids.as_sequence().ok_or_else(|| invalid(&path))? {
                    let id = id
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| invalid(&path))?;
                    edges.push((role, id.to_owned()));
                }
            }
        }
        claims.push(Claim {
            id: required(&front, "id", &path)?.to_owned(),
            statement: statement(&path, body)?,
            edges,
        });
    }
    Ok(claims)
}

pub(super) fn read(root: &Path, key: &str, entry: &bibtex::Entry) -> Rows {
    let mut input = Input {
        root,
        remaining: 32 * 1024 * 1024,
        files: 10_000,
    };
    let claims = claims(&mut input)?;
    let needed: BTreeSet<_> = claims
        .iter()
        .flat_map(|c| c.edges.iter().map(|(_, id)| id.as_str()))
        .collect();
    if needed.is_empty() {
        return Ok(vec![]);
    }
    let mut records = BTreeMap::new();
    for path in input.list("pool/records", ".yaml")? {
        let Value::Sequence(rows) = yaml(&path, &input.read(&path)?)? else {
            return Err(invalid(&path));
        };
        for row in rows {
            let id = required(&row, "id", &path)?;
            if needed.contains(id) {
                let src = required(&row, "src", &path)?.to_owned();
                if records.insert(id.to_owned(), (src, row)).is_some() {
                    return Err(invalid(&path));
                }
            }
        }
    }

    let mut sources = BTreeMap::new();
    for (src, _) in records.values() {
        if sources.contains_key(src) {
            continue;
        }
        if sources.len() >= 10_000 {
            return Err(LiteratureIssue::LimitExceeded);
        }
        let path = format!("src/{src}.md");
        let (source, _) = card(&path, &input.read(&path)?)?;
        if source["kind"].as_str() != Some("source") {
            return Err(invalid(&path));
        }
        let release = scalar(&source["release"])
            .or_else(|| scalar(&source["edition"]))
            .or_else(|| scalar(&source["arxiv"]));
        sources.insert(src.clone(), (candidate(&source, key, entry), release));
    }

    let path = "pool/reviews.yaml";
    let reviews = match document_path(root, path) {
        Err(Error::NotFound) => Value::Null,
        Err(_) => return Err(invalid(path)),
        Ok(_) => yaml(path, &input.read(path)?)?,
    };
    if !reviews.is_null() && !reviews.is_mapping() {
        return Err(invalid(path));
    }
    let mut output = Projection::default();
    for claim in claims {
        let review = reviews
            .get(&claim.id)
            .filter(|r| !r.is_null())
            .map(|r| ReviewProvenance {
                reviewer: scalar(&r["reviewer"]),
                date: scalar(&r["date"]),
                result: scalar(&r["result"]),
                report: scalar(&r["report"]),
            });
        for (role, record) in claim.edges {
            let (source, evidence) = records
                .get(&record)
                .ok_or_else(|| invalid(&format!("pool/claims/{}.md", claim.id)))?;
            let (Some(matched_by), source_release) = &sources[source] else {
                continue;
            };
            output.push(LiteratureItem::Claim {
                id: claim.id.clone(),
                statement: claim.statement.clone(),
                role,
                record,
                source: source.clone(),
                matched_by: *matched_by,
                location: scalar(&evidence["loc"]),
                record_release: scalar(&evidence["src_release"]),
                source_release: source_release.clone(),
                cited_release: entry
                    .fields
                    .get("edition")
                    .or_else(|| entry.fields.get("version"))
                    .map(String::as_str)
                    .or_else(|| arxiv_entry(entry))
                    .map(str::to_owned),
                review: review.clone(),
            })?;
        }
    }
    Ok(output.items)
}
