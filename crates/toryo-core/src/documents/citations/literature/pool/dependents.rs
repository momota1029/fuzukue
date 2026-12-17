//! Reverse only explicit harness links. This temporary graph is scoped to one
//! authorized query. Never follow harness commands, source roots or excerpt paths.
use super::*;
use fuzukue_server_protocol::citations::{Excerpt, SavedRun};
use std::collections::VecDeque;

struct Card {
    target: CitationLocation,
    links: BTreeMap<String, Option<String>>,
    run: Option<SavedRun>,
    excerpt: Option<Excerpt>,
}

#[derive(Default)]
pub(super) struct Graph {
    cards: BTreeMap<String, Card>,
    incoming: BTreeMap<String, Vec<String>>,
    errors: BTreeSet<String>,
}

impl Graph {
    pub(super) fn read(
        input: &mut Input,
        manuscript: &Manuscript,
        claims: &[Claim],
        ambiguous: &BTreeSet<String>,
    ) -> Result<Self> {
        let mut graph = Self::default();
        for claim in claims {
            if !claim.links.is_empty() {
                graph.cards.insert(
                    format!("lit:{}", claim.id),
                    Card {
                        target: claim.target.clone(),
                        links: claim.links.clone(),
                        run: None,
                        excerpt: None,
                    },
                );
            }
        }
        let mut duplicates = BTreeSet::new();
        for (namespace, dir) in [
            ("method", "method/pool"),
            ("writing", "writing/cards"),
            ("writing", "cards"),
            ("book", "book/pool"),
            ("book", "book/cards"),
            ("slide", "slides/cards"),
            ("teaching", "teaching/cards"),
        ] {
            let mut files = Vec::new();
            for entry in input.list(dir, "")? {
                if entry.ends_with(".md") {
                    files.push(entry);
                } else if !entry.rsplit('/').next().unwrap().contains('.') {
                    files.extend(input.list(&entry, ".md")?);
                }
            }
            for path in files {
                let (id, item) = match read_card(input, manuscript, namespace, &path) {
                    Ok(pair) => pair,
                    Err(LiteratureIssue::InvalidPool { path }) => {
                        graph.errors.insert(path);
                        continue;
                    }
                    Err(issue) => return Err(issue),
                };
                if duplicates.contains(&id) || graph.cards.contains_key(&id) {
                    if let Some(other) = graph.cards.remove(&id) {
                        graph.errors.insert(other.target.file);
                    }
                    duplicates.insert(id);
                    graph.errors.insert(path);
                    continue;
                }
                graph.cards.insert(id, item);
            }
        }
        for (id, card) in &graph.cards {
            for link in card.links.keys() {
                // The legacy lit: prefix is shared by claims, records,
                // sources and searches. Never choose between homonyms.
                if link
                    .strip_prefix("lit:")
                    .is_some_and(|name| ambiguous.contains(name))
                {
                    graph.errors.insert(card.target.file.clone());
                    continue;
                }
                graph
                    .incoming
                    .entry(link.clone())
                    .or_default()
                    .push(id.clone());
            }
        }
        Ok(graph)
    }

    pub(super) fn append(
        &self,
        roots: BTreeSet<String>,
        rows: &mut Projection<ReviewRow>,
        mut on_claim: impl FnMut(&str, &mut Projection<ReviewRow>) -> Result<()>,
    ) -> Result<()> {
        let mut queue = roots.iter().cloned().collect::<VecDeque<_>>();
        let mut seen = roots;
        let mut runs = BTreeMap::new();
        while let Some(via) = queue.pop_front() {
            for id in self.incoming.get(&via).into_iter().flatten() {
                if !seen.insert(id.clone()) {
                    continue;
                }
                let card = &self.cards[id];
                rows.push(card.row(id, &via, card.links[&via].clone()))?;
                if let Some(claim) = id.strip_prefix("lit:") {
                    on_claim(claim, rows)?;
                }
                queue.push_back(id.clone());
                // A run used as evidence is a prerequisite. Preview it without
                // marking unrelated users of the run as downstream dependents.
                for link in card.links.keys() {
                    if self.cards.get(link).is_some_and(|c| c.run.is_some()) {
                        runs.entry(link).or_insert(id);
                    }
                }
            }
        }
        for (run, via) in runs {
            if !seen.contains(run) {
                rows.push(self.cards[run].row(run, via, None))?;
            }
        }
        Ok(())
    }

    pub(super) fn diagnostics(&self, rows: &mut Projection<ReviewRow>) -> Result<()> {
        for path in &self.errors {
            rows.push(ReviewRow::Unavailable { path: path.clone() })?;
        }
        Ok(())
    }
}

impl Card {
    fn row(&self, id: &str, via: &str, anchor: Option<String>) -> ReviewRow {
        ReviewRow::Dependent {
            id: id.to_owned(),
            via: via.to_owned(),
            target: self.target.clone(),
            anchor,
            run: self.run.clone(),
            excerpt: self.excerpt.clone(),
        }
    }
}

fn references<'a>(path: &str, value: &'a Value) -> Result<Vec<&'a str>> {
    let values = match value {
        Value::Sequence(seq) => seq.iter().collect(),
        Value::Mapping(map) => map.keys().collect(),
        Value::String(_) => vec![value],
        _ => return Err(invalid(path)),
    };
    values
        .into_iter()
        .map(|v| {
            v.as_str()
                .or_else(|| v["card"].as_str())
                .filter(|s| !s.is_empty() && s.len() <= 512 && !s.contains(['/', '\\', '\0']))
                .ok_or_else(|| invalid(path))
        })
        .collect()
}

pub(super) fn links(
    ns: &str,
    path: &str,
    front: &Value,
) -> Result<BTreeMap<String, Option<String>>> {
    let mut links = BTreeMap::new();
    for field in [
        "requires",
        "evidence",
        "realizes",
        "shows",
        "produced_by",
        "references",
        "explains",
    ] {
        let Some(values) = front.get(field) else {
            continue;
        };
        for link in references(path, values)? {
            let name = if link.contains(':') {
                link.to_owned()
            } else {
                format!("{ns}:{link}")
            };
            let anchor = front["evidence_anchors"]
                .get(link)
                .or_else(|| front["anchors"].get(link));
            links.insert(
                name,
                anchor
                    .map(|a| scalar(a).ok_or_else(|| invalid(path)))
                    .transpose()?,
            );
        }
    }
    Ok(links)
}

fn read_card(
    input: &mut Input,
    manuscript: &Manuscript,
    ns: &str,
    path: &str,
) -> Result<(String, Card)> {
    let original = input.raw(path)?;
    let normalized = original.replace("\r\n", "\n");
    let (front, body) = card(path, &normalized)?;
    let id = required(&front, "id", path)?;
    let kind = required(&front, "kind", path)?;
    let links = links(ns, path, &front)?;
    // Locate the first saved body line. Skip notes and never project a command.
    let header = normalized[..normalized.len() - body.len()].lines().count();
    let index = body
        .lines()
        .take_while(|l| !l.starts_with("## Notes") && !l.starts_with("## 注"))
        .position(|l| !l.trim().is_empty() && !l.starts_with('#'));
    let line = index
        .map(|n| header + n)
        .or_else(|| normalized.lines().position(|l| l.starts_with("id:")))
        .ok_or_else(|| invalid(path))?;
    let run = (ns == "method" && kind == "run").then(|| read_run(input, id, &front));
    let excerpt = front
        .get("excerpt")
        .map(|e| read_excerpt(e, manuscript, input.root, path))
        .transpose()?;
    Ok((
        format!("{ns}:{id}"),
        Card {
            target: line_target(path, &original, line)?,
            links,
            run,
            excerpt,
        },
    ))
}

fn read_excerpt(
    e: &Value,
    manuscript: &Manuscript,
    root: &Path,
    card_path: &str,
) -> Result<Excerpt> {
    let invalid = || invalid(card_path);
    let path = e["path"]
        .as_str()
        .filter(|p| {
            !p.contains(['\\', ':', '\0']) && p.split('/').all(|s| !matches!(s, "" | "." | ".."))
        })
        .ok_or_else(invalid)?;
    let line = |key: &str| {
        e[key]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&n| n > 0)
            .ok_or_else(invalid)
    };
    let first_line = line("first_line")?;
    let last_line = line("last_line")?;
    if last_line < first_line {
        return Err(invalid());
    }
    let sha256 = e["sha256"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or_else(invalid)?
        .to_ascii_lowercase();
    let citation = scalar(&e["citation"]).ok_or_else(invalid)?;
    // Only the selected manuscript and its existing literal inputs can supply text.
    let saved = root.join(path);
    let source = saved
        .strip_prefix(&manuscript.root)
        .ok()
        .and_then(Path::to_str)
        .and_then(|file| manuscript.sources.get(&file.replace('\\', "/")));
    let mut changed = false;
    let target = source.and_then(|file| {
        let text = &file.text;
        let start: usize = text
            .split_inclusive('\n')
            .take(first_line - 1)
            .map(str::len)
            .sum();
        let mut lines = text.get(start..)?.split_inclusive('\n');
        let mut end = start;
        for _ in first_line..=last_line {
            end += lines.next()?.len();
        }
        let span = text[start..end].trim_end_matches(['\r', '\n']);
        changed = revision(span) != sha256;
        (!changed && !span.is_empty()).then(|| target(path, text, start, start + span.len()))
    });
    Ok(Excerpt {
        path: path.to_owned(),
        first_line,
        last_line,
        sha256,
        citation,
        target,
        changed,
    })
}

#[derive(serde::Deserialize)]
struct Record {
    id: String,
    command: serde_json::Value,
    cwd: String,
    date: String,
    exit: i32,
    stdout_fp: String,
    files: BTreeMap<String, Option<String>>,
}

fn read_run(input: &mut Input, id: &str, front: &Value) -> SavedRun {
    let path = format!("method/runs/{id}.json");
    if matches!(document_path(input.root, &path), Err(Error::NotFound)) {
        return SavedRun::Missing;
    }
    let Ok(text) = input.raw(&path) else {
        return SavedRun::Invalid;
    };
    let Ok(record) = serde_json::from_str::<Record>(&text) else {
        return SavedRun::Invalid;
    };
    let fingerprint = |s: &str| s.len() == 8 && s.bytes().all(|c| c.is_ascii_hexdigit());
    let valid_command = record.command.as_str().is_some_and(|s| !s.is_empty())
        || record
            .command
            .as_array()
            .is_some_and(|a| !a.is_empty() && a.iter().all(|v| v.is_string()));
    if record.id != id
        || !valid_command
        || record.date.is_empty()
        || record.date.len() > 80
        || !fingerprint(&record.stdout_fp)
        || record.files.len() > 64
        || record
            .files
            .iter()
            .any(|(name, fp)| name.len() > 160 || fp.as_ref().is_some_and(|s| !fingerprint(s)))
    {
        return SavedRun::Invalid;
    }
    let mut files = BTreeSet::new();
    if let Some(values) = front.get("files") {
        let Some(names) = values.as_sequence() else {
            return SavedRun::Invalid;
        };
        for name in names {
            let Some(name) = name.as_str() else {
                return SavedRun::Invalid;
            };
            files.insert(name);
        }
    }
    let definition_changed = serde_json::to_value(&front["command"]).ok().as_ref()
        != Some(&record.command)
        || front["cwd"].as_str().unwrap_or(".") != record.cwd
        || files
            .into_iter()
            .ne(record.files.keys().map(String::as_str));
    SavedRun::Recorded {
        date: record.date,
        exit: record.exit,
        stdout_fp: record.stdout_fp,
        files: record.files.into_iter().collect(),
        definition_changed,
        revision: revision(&text),
    }
}
