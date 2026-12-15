//! Kyogo k1/k2/k3, logical schema 1. Read published heads only.
use super::{LiteratureIssue, LiteratureItem, Manuscript, Path, Projection, Rows};
use kyogo::{
    correspondence::{ArtifactKind, Correspondence, StatementSnapshot, UnitKey},
    ObjectId, Record, Store, StoreLimits,
};
use serde::{de::DeserializeOwned, Deserialize};
use std::collections::{BTreeMap, BTreeSet};

fn issue(error: kyogo::Error) -> LiteratureIssue {
    match error {
        kyogo::Error::Object { source, .. } => issue(*source),
        kyogo::Error::Unsupported { .. } | kyogo::Error::SchemaRequired(_) => {
            LiteratureIssue::UnsupportedStore
        }
        kyogo::Error::CapacityExceeded { .. } => LiteratureIssue::LimitExceeded,
        _ => LiteratureIssue::InvalidStore,
    }
}

// Replay validates typed bodies, including map/patch pairs and snapshots. Read the
// validated payloads by address, avoiding another full-store scan per artifact.
fn blob<T: DeserializeOwned>(store: &Store, id: ObjectId) -> Result<T, LiteratureIssue> {
    let Record::Blob(blob) = store.read(id).map_err(issue)? else {
        return Err(LiteratureIssue::InvalidStore);
    };
    serde_json::from_str(&blob.0).map_err(|_| LiteratureIssue::InvalidStore)
}

fn payload<T: DeserializeOwned>(store: &Store, id: ObjectId) -> Result<T, LiteratureIssue> {
    let Record::Body(body) = store.read(id).map_err(issue)? else {
        return Err(LiteratureIssue::InvalidStore);
    };
    if !body.fields.get("schema").is_some_and(|v| v == "1") {
        return Err(LiteratureIssue::UnsupportedStore);
    }
    let id = body
        .fields
        .get("payload")
        .ok_or(LiteratureIssue::InvalidStore)?;
    blob(store, id.parse().map_err(issue)?)
}

#[derive(Deserialize)]
struct Import {
    map: ObjectId,
}
#[derive(Deserialize)]
struct Map {
    units: Vec<Unit>,
}
#[derive(Deserialize)]
struct Unit {
    id: String,
    fragments: Vec<Fragment>,
}
#[derive(Deserialize)]
struct Fragment {
    source_path: String,
    text: String,
}

// Only match actual indexed in-text citations in the saved source. No file
// named by an import or a snapshot is opened.
struct CitedFile<'a> {
    text: &'a str,
    revision: &'a str,
    ranges: Vec<(usize, usize)>,
}

impl CitedFile<'_> {
    fn covers(&self, start: usize, end: usize) -> bool {
        self.ranges.iter().any(|&(a, b)| start <= a && b <= end)
    }

    fn matches(&self, fragment: &str) -> bool {
        if fragment.is_empty() {
            return false;
        }
        let mut occurrences = self.text.match_indices(fragment);
        occurrences.next().is_some_and(|(start, _)| {
            occurrences.next().is_none() && self.covers(start, start + fragment.len())
        })
    }
}

pub(super) fn read(project: &Path, manuscript: &Manuscript, key: &str) -> Rows {
    let store = Store::new(project);
    let inventory = store
        .verify_with_limits(StoreLimits::default())
        .map_err(issue)?;
    if inventory.events().is_empty() {
        return Ok(Vec::new());
    }
    let history = Correspondence::new(&store).replay().map_err(issue)?;
    let mut files = BTreeMap::new();
    for site in manuscript
        .sites
        .iter()
        .filter(|s| !s.listed && s.key == key)
    {
        let snapshot = &manuscript.sources[&site.file];
        let path = manuscript.root.join(&site.file);
        let relative = path
            .strip_prefix(project)
            .map_err(|_| LiteratureIssue::InvalidStore)?;
        let name = relative
            .to_str()
            .ok_or(LiteratureIssue::InvalidStore)?
            .replace('\\', "/");
        files
            .entry(name)
            .or_insert_with(|| CitedFile {
                text: &snapshot.text,
                revision: &snapshot.revision,
                ranges: vec![],
            })
            .ranges
            .push((site.range.start, site.range.end));
    }

    let mut cited = BTreeSet::new();
    let mut groups = BTreeMap::new();
    for (id, event) in inventory.events() {
        let target = &event.target;
        if !target.starts_with("group/") && !target.starts_with("migration/tojihimo/") {
            continue;
        }
        let heads = inventory.heads(target);
        if heads.len() > 1 {
            return Err(LiteratureIssue::ConcurrentHeads);
        }
        if !heads.contains(id) {
            continue;
        }
        if let Some(artifact) = target.strip_prefix("migration/tojihimo/") {
            let body = event.bodies.first().ok_or(LiteratureIssue::InvalidStore)?;
            let import: Import = payload(&store, *body)?;
            let map: Map = blob(&store, import.map)?;
            for unit in map.units {
                if unit.fragments.iter().any(|f| {
                    f.text.contains(key)
                        && files
                            .get(&f.source_path)
                            .is_some_and(|file| file.matches(&f.text))
                }) {
                    cited.insert(UnitKey {
                        artifact: artifact.to_owned(),
                        unit: unit.id,
                    });
                }
            }
        } else {
            let head = history.get(id).ok_or(LiteratureIssue::InvalidStore)?;
            if !head.revision.retired {
                groups.insert(&head.revision.group_id, head);
            }
        }
    }

    let mut output = Projection::default();
    for (group, head) in groups {
        let mut linked = false;
        let mut members = Vec::new();
        for side in head.revision.sides.values() {
            for (name, member) in &side.members {
                let unit = &member.unit;
                members.push(format!("{}/{}", unit.artifact, unit.unit));
                if side.kind != ArtifactKind::Tex {
                    continue;
                }
                if let Some(confirmation) = &head.confirmation {
                    let id = confirmation
                        .members
                        .get(name)
                        .ok_or(LiteratureIssue::InvalidStore)?;
                    let snapshot: StatementSnapshot = payload(&store, *id)?;
                    linked |= std::iter::once(&snapshot.span)
                        .chain(&snapshot.fragments)
                        .any(|span| {
                            files.get(&span.path).is_some_and(|file| {
                                file.revision == span.file_hash.to_string()
                                    && span.end <= file.text.len() as u64
                                    && file.covers(span.start as usize, span.end as usize)
                            })
                        });
                } else {
                    linked |= cited.contains(unit);
                }
            }
        }
        if linked {
            output.push(LiteratureItem::Correspondence {
                group: group.clone(),
                members,
            })?;
        }
    }
    Ok(output.items)
}
