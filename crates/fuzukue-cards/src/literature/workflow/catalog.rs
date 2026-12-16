//! A workflow only sees published v1 summaries and the links it traverses.
//! Names and ordinals from an index never become user-selectable file paths.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::super::{index, input};

const MAX_ENTRIES: usize = 20_000;
const LINK_BUDGET: usize = 32 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Node {
    pub(super) title: String,
    pub(super) kind: String,
    pub(super) search: String,
    pub(super) class: Option<String>,
    pub(super) review: Option<String>,
    pub(super) impacted: bool,
    ordinal: usize,
}

#[derive(Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    generation: String,
    entries: Vec<Entry>,
    evidence: Vec<Summary>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    kind: String,
    title: String,
    #[serde(default)]
    search: String,
    class: Option<String>,
    review: Option<String>,
}

#[derive(Deserialize)]
struct Summary {
    id: String,
    kind: String,
    title: Option<String>,
    entry: Option<usize>,
    review: Option<String>,
    #[serde(default)]
    impacted: bool,
}

#[derive(Deserialize)]
struct Detail {
    id: String,
    generation: String,
    links: Vec<Link>,
    incoming: Vec<Link>,
}

#[derive(Deserialize)]
struct Link {
    id: String,
    status: String,
}

#[cfg(unix)]
type Identity = (u64, u64);
#[cfg(not(unix))]
type Identity = PathBuf;

fn directory_id(path: &Path) -> Result<Identity> {
    let handle = input::open_directory(path).context("invalid workflow corpus directory")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let info = handle.metadata()?;
        Ok((info.dev(), info.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = handle;
        Ok(path.canonicalize()?)
    }
}

struct Edition {
    corpus: PathBuf,
    identity: Identity,
    manifest: PathBuf,
    folder: PathBuf,
}

pub(super) struct Catalog {
    pub(super) nodes: BTreeMap<String, Node>,
    pub(super) revisions: BTreeMap<String, String>,
    pub(super) digests: BTreeMap<String, String>,
    editions: BTreeMap<String, Edition>,
    visited: BTreeMap<String, ([u8; 32], Detail)>,
    remaining: usize,
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = input::open_file(path).context("cannot open published literature index file")?;
    ensure!(
        file.metadata()?.len() <= limit as u64,
        "workflow index input exceeds limit"
    );
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "workflow index input exceeds limit");
    Ok(bytes)
}

impl Catalog {
    pub(super) fn load(root: &Path, others: &BTreeMap<String, String>) -> Result<Self> {
        ensure!(
            others.len() <= 3 && !others.contains_key("main"),
            "expected at most three additional workflow corpora"
        );
        let root = std::path::absolute(root)?;
        let main = root
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid corpus name")?;
        let base = root.parent().context("expected a corpus directory")?;
        let mut catalog = Self {
            nodes: BTreeMap::new(),
            revisions: BTreeMap::new(),
            digests: BTreeMap::new(),
            editions: BTreeMap::new(),
            visited: BTreeMap::new(),
            remaining: LINK_BUDGET,
        };
        let siblings = others
            .iter()
            .map(|(alias, name)| (alias.as_str(), name.as_str()));
        for (alias, name) in std::iter::once(("main", main)).chain(siblings) {
            ensure!(
                index::split_reference(&format!("{alias}:x")).is_some(),
                "invalid workflow alias"
            );
            ensure!(
                index::relative(name) && !name.contains('/'),
                "expected a sibling directory name"
            );
            let corpus = base.join(name);
            let identity = directory_id(&corpus)?;
            ensure!(
                catalog.editions.values().all(|e| e.identity != identity),
                "duplicate workflow corpus"
            );
            let manifest = base.join(format!("{name}.fuzukue-literature.json"));
            let bytes = read(&manifest, input::FILE_LIMIT)
                .with_context(|| format!("export the {alias} literature index first"))?;
            let parsed: Manifest = serde_json::from_slice(&bytes)
                .context("expected a v1 literature index with an evidence catalogue")?;
            let generation = &parsed.generation;
            ensure!(
                parsed.format == "fuzukue-literature"
                    && parsed.version == 1
                    && generation.len() == 32
                    && generation.bytes().all(|b| b.is_ascii_hexdigit()),
                "invalid literature index version or generation"
            );
            let folder = base.join(format!("{name}.literature-{generation}"));
            catalog.editions.insert(
                alias.into(),
                Edition {
                    corpus,
                    identity,
                    manifest,
                    folder,
                },
            );
            catalog
                .digests
                .insert(alias.into(), format!("{:x}", Sha256::digest(bytes)));
            catalog.revisions.insert(alias.into(), generation.clone());
            catalog.add_nodes(alias, parsed)?;
        }
        Ok(catalog)
    }

    fn add_nodes(&mut self, alias: &str, manifest: Manifest) -> Result<()> {
        ensure!(
            manifest.entries.len() <= MAX_ENTRIES && manifest.evidence.len() <= MAX_ENTRIES,
            "too many workflow entries"
        );
        let mut used = BTreeSet::new();
        for (ordinal, row) in manifest.evidence.into_iter().enumerate() {
            let (_, id) = index::split_reference(&row.id).context("invalid evidence ID")?;
            let local = matches!(row.kind.as_str(), "claim" | "record" | "source");
            ensure!(
                local
                    || matches!(
                        row.kind.as_str(),
                        "writing"
                            | "method"
                            | "section"
                            | "point"
                            | "search"
                            | "ambiguous"
                            | "fingerprint"
                    ),
                "invalid evidence kind"
            );
            let mut review = row.review;
            let mut title = row.title;
            let mut search = String::new();
            let mut class = None;
            if let Some(index) = row.entry {
                let entry = manifest
                    .entries
                    .get(index)
                    .filter(|e| local && e.id == id && e.kind == row.kind && used.insert(index))
                    .context("mismatched or duplicate evidence ordinal")?;
                ensure!(
                    entry.search.len() <= 3072 && entry.title.len() <= 2048,
                    "invalid entry text"
                );
                search.clone_from(&entry.search);
                class.clone_from(&entry.class);
                ensure!(
                    (entry.kind == "claim") == class.is_some()
                        && (entry.kind == "claim" || entry.review.is_none()),
                    "invalid entry classification or review"
                );
                if row.kind == "claim" {
                    let status = entry.review.as_deref().unwrap_or("unread");
                    ensure!(
                        review.as_deref().is_none_or(|r| r == status),
                        "conflicting review states"
                    );
                    review = Some(status.into());
                }
                if title.is_none() {
                    ensure!(
                        entry.title == id
                            || !entry.title.split_whitespace().any(|word| {
                                word.starts_with(['/', '~', '\\'])
                                    || word.contains(":\\")
                                    || word.contains(":/")
                            }),
                        "invalid compact evidence title"
                    );
                    title = Some(entry.title.clone());
                }
            }
            let title = title
                .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
                .context("invalid evidence title")?;
            ensure!(
                (row.kind == "claim" || review.is_none())
                    && matches!(
                        review.as_deref(),
                        None | Some("unread" | "stale" | "pass" | "findings")
                    )
                    && matches!(
                        class.as_deref(),
                        None | Some("single" | "conflict" | "gap" | "common" | "conditional")
                    ),
                "invalid evidence review or classification"
            );
            let node = Node {
                title,
                kind: row.kind,
                search,
                class,
                review,
                impacted: row.impacted,
                ordinal,
            };
            ensure!(
                self.nodes
                    .insert(format!("{alias}/{}", row.id), node)
                    .is_none(),
                "duplicate evidence ID"
            );
        }
        Ok(())
    }

    fn path(&self, key: &str) -> Result<PathBuf> {
        let node = self.nodes.get(key).context("unknown evidence node")?;
        let (alias, _) = key.split_once('/').context("unscoped evidence node")?;
        Ok(self.editions[alias]
            .folder
            .join(format!("evidence-{}.json", node.ordinal)))
    }

    /// Read a bounded window concurrently, then validate and cache in key order.
    pub(super) fn prefetch(&mut self, keys: &[String]) -> Result<()> {
        let mut pending = keys
            .iter()
            .filter(|k| !self.visited.contains_key(*k))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .peekable();
        while pending.peek().is_some() {
            let count = (self.remaining / index::DETAIL_LIMIT).clamp(1, 32);
            let files = pending
                .by_ref()
                .take(count)
                .map(|key| Ok((key, self.path(key)?)))
                .collect::<Result<Vec<_>>>()?;
            let limit = self.remaining.min(index::DETAIL_LIMIT);
            let read_slice = |slice: &[(&String, PathBuf)]| {
                slice
                    .iter()
                    .map(|(_, path)| read(path, limit))
                    .collect::<Result<Vec<_>>>()
            };
            let data = if files.len() < 4 {
                read_slice(&files)?
            } else {
                std::thread::scope(|scope| -> Result<_> {
                    let readers = files
                        .chunks(files.len().div_ceil(4))
                        .map(|part| {
                            std::thread::Builder::new()
                                .spawn_scoped(scope, move || read_slice(part))
                        })
                        .collect::<std::io::Result<Vec<_>>>()?;
                    let mut data = Vec::with_capacity(files.len());
                    for reader in readers {
                        data.extend(
                            reader
                                .join()
                                .map_err(|_| anyhow::anyhow!("literature index read failed"))??,
                        );
                    }
                    Ok(data)
                })?
            };
            for ((key, _), bytes) in files.into_iter().zip(data) {
                self.remaining -= bytes.len();
                let (alias, id) = key.split_once('/').context("unscoped evidence node")?;
                let detail: Detail = serde_json::from_slice(&bytes)?;
                ensure!(
                    detail.id == id && detail.generation == self.revisions[alias],
                    "mismatched evidence ID or generation"
                );
                for link in detail.links.iter().chain(&detail.incoming) {
                    ensure!(
                        matches!(
                            link.status.as_str(),
                            "current"
                                | "changed"
                                | "unanchored"
                                | "unknown"
                                | "unsupported"
                                | "missing"
                                | "ambiguous"
                        ) && (index::split_reference(&link.id).is_some()
                            || (link.status == "unsupported"
                                && (link.id == "(invalid reference)"
                                    || super::super::valid_id(&link.id).is_ok()))),
                        "invalid evidence link"
                    );
                }
                self.visited
                    .insert(key.clone(), (Sha256::digest(bytes).into(), detail));
            }
        }
        Ok(())
    }

    pub(super) fn links(&mut self, key: &str, incoming: bool) -> Result<Vec<(String, String)>> {
        if !self.visited.contains_key(key) {
            self.prefetch(&[key.to_owned()])?;
        }
        let (alias, _) = key.split_once('/').context("unscoped evidence node")?;
        let detail = &self.visited[key].1;
        let links = if incoming {
            &detail.incoming
        } else {
            &detail.links
        };
        Ok(links
            .iter()
            .map(|l| (format!("{alias}/{}", l.id), l.status.clone()))
            .collect())
    }

    pub(super) fn evidence_digest(&self) -> String {
        let mut hash = Sha256::new();
        for (key, (digest, _)) in &self.visited {
            hash.update(key.as_bytes());
            hash.update([0]);
            hash.update(digest);
        }
        format!("{:x}", hash.finalize())
    }

    pub(super) fn verify(&self) -> Result<()> {
        for (key, (digest, _)) in &self.visited {
            let bytes = read(&self.path(key)?, index::DETAIL_LIMIT)?;
            let current: [u8; 32] = Sha256::digest(bytes).into();
            ensure!(&current == digest, "workflow evidence changed");
        }
        for (alias, edition) in &self.editions {
            let bytes = read(&edition.manifest, input::FILE_LIMIT)?;
            ensure!(
                directory_id(&edition.corpus)? == edition.identity
                    && format!("{:x}", Sha256::digest(bytes)) == self.digests[alias],
                "workflow index changed"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn lazy_batches_pin_each_traversed_sidecar_once() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("Library");
        let generation = "a".repeat(32);
        let folder = base.join(format!("Library.literature-{generation}"));
        fs::create_dir(&root).unwrap();
        fs::create_dir(&folder).unwrap();
        let mut entries = Vec::new();
        let mut evidence = Vec::new();
        for i in 0..5 {
            let id = format!("lit:c{i}");
            entries
                .push(json!({"id":format!("c{i}"), "kind":"claim", "title":"Arc", "class":"gap"}));
            evidence.push(json!({"id":id, "kind":"claim", "entry":i, "review":"unread"}));
            // The last summary has no file. Selecting it is cheap, following it fails.
            if i < 4 {
                let detail = json!({
                    "id":id, "generation":generation, "incoming":[],
                    "links":[{"id":"lit:none","status":"missing"}]
                });
                fs::write(
                    folder.join(format!("evidence-{i}.json")),
                    detail.to_string(),
                )
                .unwrap();
            }
        }
        let manifest = json!({
            "format":"fuzukue-literature", "version":1, "generation":generation,
            "entries":entries, "evidence":evidence,
        });
        fs::write(
            base.join("Library.fuzukue-literature.json"),
            manifest.to_string(),
        )
        .unwrap();
        let mut catalog = Catalog::load(&root, &BTreeMap::new()).unwrap();
        let mut keys: Vec<_> = catalog.nodes.keys().take(4).cloned().collect();
        keys.push(keys[0].clone());
        catalog.prefetch(&keys).unwrap();
        let bound = catalog.evidence_digest();
        catalog.verify().unwrap();
        assert_eq!(catalog.visited.len(), 4);
        assert_eq!(
            catalog.links(&keys[0], false).unwrap(),
            [("main/lit:none".to_owned(), "missing".to_owned())]
        );

        let file = folder.join("evidence-0.json");
        fs::copy(folder.join("evidence-1.json"), &file).unwrap();
        assert!(catalog.verify().is_err());
        keys.reverse();
        catalog.prefetch(&keys).unwrap();
        assert_eq!(catalog.evidence_digest(), bound);
        let mut next = Catalog::load(&root, &BTreeMap::new()).unwrap();
        assert!(next.links("main/lit:c0", false).is_err());
        assert!(next.links("main/lit:c4", false).is_err());
    }
}
