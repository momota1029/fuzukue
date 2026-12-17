//! The original harness format in literature-design §1.1, without executing
//! harness.toml, following arbitrary paths or reading notes as statements.
use super::{
    document_path, Error, LiteratureIssue, LiteratureItem, Manuscript, Path, Projection, Rows,
};
use crate::bibtex;
use fuzukue_server_protocol::citations::{
    CitationLocation, EvidenceClass, EvidenceRole, LiteratureMatch, ReviewProvenance, ReviewRow,
};
use fuzukue_server_protocol::DocumentRange;
use regex::Regex;
use serde_yaml::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    sync::LazyLock,
};

type Result<T> = std::result::Result<T, LiteratureIssue>;

mod dependents;
mod screening;

fn revision(text: &str) -> String {
    format!("{:x}", Sha256::digest(text))
}

fn target(path: &str, text: &str, start: usize, end: usize) -> CitationLocation {
    let before = &text[..start];
    CitationLocation {
        file: path.to_owned(),
        revision: revision(text),
        line: before.bytes().filter(|&b| b == b'\n').count() + 1,
        column: before.rsplit('\n').next().unwrap().chars().count() + 1,
        range: DocumentRange { start, end },
        preview: text[start..end].chars().take(160).collect(),
        listed: false,
    }
}

// Parse normalized Markdown, then return offsets in the original CRLF/LF file.
fn line_target(path: &str, original: &str, line: usize) -> Result<CitationLocation> {
    let start: usize = original
        .split_inclusive('\n')
        .take(line)
        .map(str::len)
        .sum();
    let selected = original[start..]
        .lines()
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(path))?;
    Ok(target(path, original, start, start + selected.len()))
}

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

    fn raw(&mut self, relative: &str) -> Result<String> {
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
        if text.contains('\0') {
            return Err(invalid(relative));
        }
        Ok(text)
    }

    fn read(&mut self, relative: &str) -> Result<String> {
        self.raw(relative).map(|text| text.replace("\r\n", "\n"))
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

fn statement(path: &str, body: &str) -> Result<(String, usize)> {
    let mut lines = Vec::new();
    let mut first = None;
    let mut found = false;
    let mut inside = false;
    for (number, line) in body.lines().enumerate() {
        if let Some(title) = line.strip_prefix("## ") {
            inside = matches!(title.trim(), "文" | "Statement");
            if inside && found {
                return Err(invalid(path));
            }
            found |= inside;
        } else if line.starts_with("# ") {
            inside = false;
        } else if inside {
            if !line.trim().is_empty() {
                first.get_or_insert(number);
            }
            lines.push(line);
        }
    }
    let text = lines.join("\n");
    if text.trim().is_empty() {
        return Err(invalid(path));
    }
    Ok((text.trim().to_owned(), first.ok_or_else(|| invalid(path))?))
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

// A bare arXiv ID can locate a work, but does not identify an edition.
fn arxiv_release(value: &str) -> Option<&str> {
    let id = value.trim();
    (arxiv(id)? != id.strip_prefix("arXiv:").unwrap_or(id)).then_some(id)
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
    links: BTreeMap<String, Option<String>>,
    searches: Vec<String>,
    target: CitationLocation,
}

struct Record {
    source: String,
    location: Option<String>,
    release: Option<String>,
    independent: bool,
    revision: String,
}

struct Source {
    bibkey: Option<String>,
    matched_by: Option<LiteratureMatch>,
    release: Option<String>,
    cited_release: Option<String>,
    state: Option<String>,
    edition_revision: String,
    target: CitationLocation,
}

impl Claim {
    fn append_evidence<'a>(
        &self,
        records: &'a BTreeMap<String, Record>,
        sources: &BTreeMap<String, Source>,
        related: &mut BTreeSet<&'a str>,
        rows: &mut Projection<ReviewRow>,
    ) -> Result<()> {
        for (role, id) in &self.edges {
            let Some(record) = records.get(id) else {
                rows.push(ReviewRow::Unavailable {
                    path: self.target.file.clone(),
                })?;
                continue;
            };
            related.insert(&record.source);
            let src = &sources[&record.source];
            rows.push(ReviewRow::Evidence {
                role: *role,
                record: id.clone(),
                source: record.source.clone(),
                target: src.target.clone(),
                location: record.location.clone(),
                record_release: record.release.clone(),
                source_release: src.release.clone(),
                state: src.state.clone(),
                matched_by: src.matched_by,
                cited_release: src.cited_release.clone(),
                // Both inputs are fixed-width SHA-256 digests.
                revision: revision(&format!("{}{}", record.revision, src.edition_revision)),
            })?;
        }
        Ok(())
    }
}

fn claims(input: &mut Input) -> Result<Vec<Claim>> {
    let mut claims = Vec::new();
    for path in input.list("pool/claims", ".md")? {
        let original = input.raw(&path)?;
        let text = original.replace("\r\n", "\n");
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
        let mut searches = Vec::new();
        if let Some(ids) = front.get("searches") {
            for id in ids.as_sequence().ok_or_else(|| invalid(&path))? {
                let id = id
                    .as_str()
                    .filter(|s| {
                        !s.is_empty() && s.len() <= 256 && !s.contains(['/', '\\', ':', '\0'])
                    })
                    .ok_or_else(|| invalid(&path))?;
                searches.push(id.to_owned());
            }
        }
        let (statement, offset) = statement(&path, body)?;
        let line = text[..text.len() - body.len()].lines().count() + offset;
        claims.push(Claim {
            id: required(&front, "id", &path)?.to_owned(),
            statement,
            target: line_target(&path, &original, line)?,
            edges,
            links: dependents::links("lit", &path, &front)?,
            searches,
        });
    }
    Ok(claims)
}

fn read_records(
    input: &mut Input,
    needed: &BTreeSet<&str>,
    duplicates: &mut BTreeSet<String>,
) -> Result<BTreeMap<String, Record>> {
    let mut records = BTreeMap::new();
    for path in input.list("pool/records", ".yaml")? {
        let Value::Sequence(rows) = yaml(&path, &input.read(&path)?)? else {
            return Err(invalid(&path));
        };
        for row in rows {
            let id = required(&row, "id", &path)?;
            if needed.contains(id) && !duplicates.contains(id) {
                let src = required(&row, "src", &path)?.to_owned();
                let basis = serde_yaml::to_string(&row).map_err(|_| invalid(&path))?;
                let record = Record {
                    source: src,
                    location: scalar(&row["loc"]),
                    release: scalar(&row["src_release"]),
                    independent: row["same_data_as"].is_null(),
                    revision: revision(&basis),
                };
                if records.insert(id.to_owned(), record).is_some() {
                    // A bare pool reference cannot select a library.
                    records.remove(id);
                    duplicates.insert(id.to_owned());
                }
            }
        }
    }
    Ok(records)
}

fn read_sources(
    input: &mut Input,
    records: &BTreeMap<String, Record>,
    key: &str,
    entry: &bibtex::Entry,
) -> Result<BTreeMap<String, Source>> {
    let cited = ["edition", "version"]
        .into_iter()
        .filter_map(|field| entry.fields.get(field))
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .or_else(|| arxiv_entry(entry).and_then(arxiv_release));
    let mut sources = BTreeMap::new();
    for record in records.values() {
        let src = &record.source;
        if sources.contains_key(src) {
            continue;
        }
        if sources.len() >= 10_000 {
            return Err(LiteratureIssue::LimitExceeded);
        }
        let path = format!("src/{src}.md");
        let original = input.raw(&path)?;
        let text = original.replace("\r\n", "\n");
        let (source, body) = card(&path, &text)?;
        if source["kind"].as_str() != Some("source") {
            return Err(invalid(&path));
        }
        let matched_by = candidate(&source, key, entry);
        let cited_release = matched_by.and(cited).map(str::to_owned);
        let edition = scalar(&source["edition"]);
        let release = scalar(&source["release"]);
        let preprint = source["arxiv"].as_str().and_then(arxiv_release);
        let state = scalar(&source["state"]);
        // Pin even secondary edition fields when a display label takes
        // precedence. Exclude private source notes and historical reviews.
        let basis = serde_json::to_string(&(
            &release,
            &edition,
            preprint,
            &state,
            matched_by,
            &cited_release,
        ))
        .map_err(|_| invalid(&path))?;
        // Select a field in the source card without copying other front
        // matter or any source notes into the preview.
        let header = &text[..text.len() - body.len()];
        let line = ["release:", "edition:", "arxiv:", "id:"]
            .iter()
            .find_map(|field| header.lines().position(|l| l.starts_with(field)))
            .unwrap_or(1);
        let mut target = line_target(&path, &original, line)?;
        target.preview = src.clone();
        sources.insert(
            src.clone(),
            Source {
                bibkey: source["bibkey"].as_str().map(str::to_owned),
                matched_by,
                release: release.or(edition).or_else(|| preprint.map(str::to_owned)),
                cited_release,
                state,
                edition_revision: revision(&basis),
                target,
            },
        );
    }
    Ok(sources)
}

pub(super) fn read(
    root: &Path,
    manuscript: &Manuscript,
    key: &str,
    entry: &bibtex::Entry,
    checks: &mut Projection<ReviewRow>,
) -> Rows {
    let mut input = Input {
        root,
        remaining: 32 * 1024 * 1024,
        files: 10_000,
    };
    let mut claims = claims(&mut input)?;
    let needed: BTreeSet<_> = claims
        .iter()
        .flat_map(|c| c.edges.iter().map(|(_, id)| id.as_str()))
        .collect();
    if needed.is_empty() {
        return Ok(vec![]);
    }
    let mut duplicates = BTreeSet::new();
    let records = read_records(&mut input, &needed, &mut duplicates)?;
    let sources = read_sources(&mut input, &records, key, entry)?;

    // A source can also be counterevidence or context for the selected
    // claim. Trace its other users without repeating direct matches.
    let mut direct = Vec::new();
    let mut review_rows = Projection::default();
    for (index, claim) in claims.iter_mut().enumerate() {
        let mut matched = false;
        let mut incomplete = false;
        for (_, id) in &claim.edges {
            if duplicates.contains(id) {
                incomplete = true;
                continue;
            }
            let record = records.get(id).ok_or_else(|| invalid(&claim.target.file))?;
            matched |= sources[&record.source].matched_by.is_some();
        }
        if matched {
            direct.push(index);
            continue;
        }
        if incomplete {
            review_rows.push(ReviewRow::Unavailable {
                path: claim.target.file.clone(),
            })?;
        }
        for (_, id) in &claim.edges {
            if let Some(record) = records.get(id) {
                claim.links.entry(format!("lit:{id}")).or_default();
                claim
                    .links
                    .entry(format!("lit:{}", record.source))
                    .or_default();
            }
        }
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
    let mut searches = BTreeMap::new();
    let by_id: BTreeMap<_, _> = claims.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut names = BTreeSet::new();
    let mut ambiguous = duplicates;
    let search_ids: BTreeSet<_> = claims.iter().flat_map(|c| &c.searches).collect();
    for name in claims
        .iter()
        .map(|c| &c.id)
        .chain(records.keys())
        .chain(sources.keys())
        .chain(search_ids)
    {
        if !names.insert(name) {
            ambiguous.insert(name.clone());
        }
    }
    if direct.is_empty() {
        *checks = review_rows;
        return Ok(vec![]);
    }
    let graph = dependents::Graph::read(&mut input, manuscript, &claims, &ambiguous);
    for index in direct {
        let claim = &claims[index];
        let mut supporting = BTreeSet::new();
        let mut conflict = false;
        let mut roots = BTreeSet::from([format!("lit:{}", claim.id)]);
        for (role, record) in &claim.edges {
            conflict |= *role == EvidenceRole::Against;
            let Some(evidence) = records.get(record) else {
                continue;
            };
            let source = &evidence.source;
            if *role == EvidenceRole::Supports && evidence.independent {
                supporting.insert(source);
            }
            roots.insert(format!("lit:{record}"));
            roots.insert(format!("lit:{source}"));
        }
        let classification = match (conflict, supporting.len()) {
            (true, _) => EvidenceClass::Conflict,
            (_, 0) => EvidenceClass::Unsupported,
            (_, 1) => EvidenceClass::Single,
            _ => EvidenceClass::Multiple,
        };
        review_rows.push(ReviewRow::Claim {
            id: claim.id.clone(),
            classification,
            target: claim.target.clone(),
        })?;
        if reviews
            .get(&claim.id)
            .is_some_and(|r| !r.is_null() && !r.is_mapping())
        {
            return Err(invalid(path));
        }
        let review = reviews
            .get(&claim.id)
            .filter(|r| !r.is_null())
            .map(|r| ReviewProvenance {
                reviewer: scalar(&r["reviewer"]),
                date: scalar(&r["date"]),
                result: scalar(&r["result"]),
                report: scalar(&r["report"]),
            });
        let mut related = BTreeSet::new();
        claim.append_evidence(&records, &sources, &mut related, &mut review_rows)?;
        for (role, record) in &claim.edges {
            let Some(evidence) = records.get(record) else {
                continue;
            };
            let src = &sources[&evidence.source];
            let Some(matched_by) = src.matched_by else {
                continue;
            };
            output.push(LiteratureItem::Claim {
                id: claim.id.clone(),
                statement: claim.statement.clone(),
                role: *role,
                record: record.clone(),
                source: evidence.source.clone(),
                matched_by,
                location: evidence.location.clone(),
                record_release: evidence.release.clone(),
                source_release: src.release.clone(),
                cited_release: src.cited_release.clone(),
                review: review.clone(),
            })?;
        }
        for id in claim.searches.iter().cloned().collect::<BTreeSet<_>>() {
            roots.insert(format!("lit:{id}"));
            let row = searches
                .entry(id.clone())
                .or_insert_with(|| screening::read(&mut input, &id).unwrap_or_else(unavailable));
            review_rows.push(row.clone())?;
        }
        if let Ok(graph) = &graph {
            graph.append(roots, &mut review_rows, |id, rows| {
                by_id[id].append_evidence(&records, &sources, &mut related, rows)
            })?;
        }
        append_citations(root, manuscript, key, related, &sources, &mut review_rows)?;
    }
    match graph {
        Ok(graph) => graph.diagnostics(&mut review_rows)?,
        Err(issue) => review_rows.push(unavailable(issue))?,
    }
    *checks = review_rows;
    Ok(output.items)
}

// The selected key already has its own paged locations list. For other
// evidence use only explicit bibkeys and the loaded manuscript's references.
fn append_citations(
    root: &Path,
    manuscript: &Manuscript,
    selected: &str,
    related: BTreeSet<&str>,
    sources: &BTreeMap<String, Source>,
    rows: &mut Projection<ReviewRow>,
) -> Result<()> {
    let mut seen = BTreeSet::from([selected]);
    for source in related {
        let Some(key) = sources[source].bibkey.as_deref() else {
            continue;
        };
        if !seen.insert(key) {
            continue;
        }
        let Some(refs) = manuscript
            .index
            .get(key)
            .filter(|r| r.definitions.len() == 1)
        else {
            continue;
        };
        for &index in &refs.sites {
            let site = &manuscript.sites[index];
            if site.listed {
                continue;
            }
            let mut target = manuscript.location(site);
            target.file = manuscript
                .root
                .join(&site.file)
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .ok_or_else(|| invalid(&site.file))?
                .replace('\\', "/");
            rows.push(ReviewRow::Dependent {
                id: format!("cite:{key}"),
                via: format!("lit:{source}"),
                target,
                anchor: None,
                excerpt: None,
                run: None,
            })?;
        }
    }
    Ok(())
}

fn unavailable(issue: LiteratureIssue) -> ReviewRow {
    match issue {
        LiteratureIssue::InvalidPool { path } => ReviewRow::Unavailable { path },
        _ => ReviewRow::Unavailable {
            path: String::new(),
        },
    }
}
