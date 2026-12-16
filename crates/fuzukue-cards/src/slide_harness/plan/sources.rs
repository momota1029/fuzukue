pub(crate) mod book;
mod method;
mod reading;
use super::*;
use crate::{card_sections, legacy_harness_yaml, literature::Harness, split_frontmatter};
use serde_yaml::Value as Yaml;
use std::path::PathBuf;

pub(super) fn digest(path: &Path) -> Result<String> {
    ensure!(path.is_file(), "expected a regular file");
    let mut sha = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

type Cards = BTreeMap<String, (PathBuf, Yaml)>;
#[derive(Default)]
pub(super) struct Cache {
    indexes: BTreeMap<(String, PathBuf), Index>,
    books: BTreeMap<PathBuf, book::Book>,
}
enum Index {
    Cards(Cards),
    Literature(Box<Harness>, Yaml),
}

fn load(workspace: &Path, root: &Path, kind: &str) -> Result<Index> {
    let manifest = workspace_paths::resolve(workspace, root, Path::new("harness.toml"))?;
    ensure!(manifest.is_file(), "missing harness.toml");
    if kind == "literature" {
        let harness = Harness::load(root)?;
        let path = workspace_paths::resolve(workspace, root, Path::new("pool/anchors.yaml"))?;
        let anchors = if path.try_exists()? {
            ensure!(path.is_file(), "invalid literature anchors");
            legacy_harness_yaml(&fs::read_to_string(path)?)?
        } else {
            Yaml::Null
        };
        return Ok(Index::Literature(Box::new(harness), anchors));
    }

    let config: toml::Table = toml::from_str(&fs::read_to_string(manifest)?)?;
    Ok(Index::Cards(load_cards(workspace, root, kind, &config)?))
}

fn load_cards(workspace: &Path, root: &Path, kind: &str, config: &toml::Table) -> Result<Cards> {
    let mut cards = Cards::new();
    let folders = match kind {
        "writing" => vec![(
            config
                .get("cards_dir")
                .and_then(toml::Value::as_str)
                .unwrap_or("cards"),
            2,
            2,
        )],
        "method" => vec![("src", 1, 1), ("pool", 1, usize::MAX), ("route", 3, 3)],
        "book" => vec![("src", 1, 1), ("pool", 2, usize::MAX), ("route", 3, 3)],
        _ => bail!("unsupported {kind} source; leaving anchors unchanged"),
    };
    for (name, min, max) in folders {
        let base = workspace_paths::resolve(workspace, root, Path::new(name))?;
        if !base.try_exists()? {
            continue;
        }
        for entry in walkdir::WalkDir::new(base).max_depth(max) {
            let entry = entry?;
            let path = entry.path();
            ensure!(!entry.file_type().is_symlink(), "linked card input");
            if entry.depth() < min || path.extension().is_none_or(|ext| ext != "md") {
                continue;
            }
            if kind == "book" && name != "route" && entry.file_name() == "README.md" {
                continue;
            }
            if matches!(kind, "method" | "book")
                && name == "route"
                && !matches!(
                    path.parent()
                        .and_then(Path::file_name)
                        .and_then(|s| s.to_str()),
                    Some("card" | "map" | "finding")
                )
            {
                continue;
            }
            ensure!(entry.file_type().is_file(), "expected a card file");
            let text = fs::read_to_string(path)?;
            let (front, _) = split_frontmatter(&text).context("missing card metadata")?;
            let data = legacy_harness_yaml(front)?;
            let id = data["id"].as_str().context("missing card id")?.to_owned();
            ensure!(
                kind != "writing" || path.file_stem().is_some_and(|file| file == id.as_str()),
                "Writing filename differs from ID"
            );
            ensure!(
                cards.insert(id, (path.to_owned(), data)).is_none(),
                "ambiguous evidence ID"
            );
        }
    }
    Ok(cards)
}

pub(super) fn version(
    workspace: &Path,
    dir: &Path,
    cfg: &Config,
    source: &Source,
    id: &str,
    cache: &mut Cache,
) -> Result<Value> {
    let root = workspace_paths::resolve(workspace, dir, Path::new(&source.path))?;
    if source.kind == "file" {
        return Ok(json!(["file", source.path, digest(&root)?]));
    }
    if source.kind == "book" {
        let route = source
            .route
            .as_deref()
            .context("Book source needs a route")?;
        let version = book::version(workspace, &root, route, id, &mut cache.books)?;
        return Ok(json!(["book", source.path, route, version]));
    }
    let index = index(workspace, &root, &source.kind, &mut cache.indexes)?;
    match index {
        Index::Literature(h, anchors) => {
            let mut versions = BTreeMap::new();
            let mut external = BTreeSet::new();
            let mut pins = vec![];
            let mut queue = vec![id];
            if id.contains(':') {
                external.insert(id.to_owned());
                queue.clear();
            }
            while let Some(name) = queue.pop() {
                if versions.contains_key(name) {
                    continue;
                }
                let fp = h
                    .fingerprints
                    .get(name)
                    .with_context(|| format!("unknown literature dependency {name}"))?;
                versions.insert(name.to_owned(), fp.clone());
                let fields = if let Some(claim) = h.claims.get(name) {
                    &claim.metadata.fields
                } else if let Some(record) = h.records.get(name) {
                    &record.fields
                } else {
                    continue;
                };
                for key in ["supports", "against", "null", "context", "searches", "ext"] {
                    if let Some(values) = fields.get(key) {
                        for dep in values
                            .as_sequence()
                            .context("invalid literature dependencies")?
                        {
                            let dep = dep.as_str().context("invalid literature reference")?;
                            if key == "ext" {
                                ensure!(
                                    dep.contains(':'),
                                    "expected external Literature namespace:id"
                                );
                                external.insert(dep.to_owned());
                                if let Some(saved) = anchors[name].get(dep) {
                                    pins.push((
                                        name.to_owned(),
                                        dep.to_owned(),
                                        saved
                                            .as_str()
                                            .context("invalid external Literature pin")?
                                            .to_owned(),
                                    ));
                                } else {
                                    eprintln!("SOURCE-NO-ANCHOR {name}/{dep}");
                                }
                                continue;
                            }
                            if let Some(saved) = anchors[name].get(dep) {
                                ensure!(
                                    saved.as_str().is_some()
                                        && saved.as_str()
                                            == h.fingerprints.get(dep).map(String::as_str),
                                    "stale literature source {name}/{dep}"
                                );
                            } else {
                                eprintln!("SOURCE-NO-ANCHOR {name}/{dep}");
                            }
                            queue.push(dep);
                        }
                    }
                }
            }
            // Resolve only explicitly bound local decks, never a command from
            // an imported corpus. No Literature-to-Literature recursion.
            for dep in external {
                let (ns, target) = dep.split_once(':').context("expected namespace:id")?;
                let other = source
                    .evidence
                    .get(ns)
                    .and_then(|alias| cfg.sources.get(alias))
                    .filter(|s| matches!(s.kind.as_str(), "writing" | "method"))
                    .with_context(|| {
                        format!("bind Literature namespace {ns} to a Writing or Method source")
                    })?;
                let hash = if other.kind == "writing" {
                    writing_fact(workspace, dir, other, target, cache)?
                } else {
                    let record = version(workspace, dir, cfg, other, target, cache)?;
                    ensure!(
                        record[2] != "reading-claim",
                        "external Literature references require card IDs"
                    );
                    record[3]
                        .as_str()
                        .context("missing Method fingerprint")?
                        .to_owned()
                };
                versions.insert(dep, hash);
            }
            for (name, dep, pin) in pins {
                ensure!(
                    versions.get(&dep) == Some(&pin),
                    "stale literature source {name}/{dep}"
                );
            }
            Ok(json!(["literature", source.path, versions]))
        }
        Index::Cards(cards) => {
            if source.kind == "method" && !cards.contains_key(id) && id.contains("--claim--") {
                let version = reading::version(workspace, &root, id, cards)?;
                return Ok(json!(["method", source.path, "reading-claim", version]));
            }
            let (path, meta) = cards
                .get(id)
                .with_context(|| format!("missing card {id}"))?;
            let sha = digest(path)?;
            if source.kind == "writing" {
                return Ok(json!(["writing", source.path, sha]));
            }
            let kind = meta["kind"].as_str().context("missing Method kind")?;

            let raw = fs::read_to_string(path)?;
            let (_, body) = split_frontmatter(&raw).context("missing card metadata")?;
            let body = card_sections(body)
                .filter(|(k, _)| *k != "注意")
                .map(|(k, v)| {
                    format!(
                        "{k}\0{}",
                        v.split_whitespace().collect::<Vec<_>>().join(" ")
                    )
                })
                .collect::<Vec<_>>()
                .join("\0");
            let mut extra = match kind {
                "run" => method::run(workspace, &root, id, cards)?,
                "claim" if !meta["book_basis"].is_null() => {
                    method::basis(workspace, &root, &meta["book_basis"], &mut cache.books)?
                }
                _ => String::new(),
            };
            if kind == "step" {
                let code = &meta["code"];
                let src = cards
                    .get(code["src"].as_str().context("missing code source")?)
                    .context("unknown code source")?;
                let base = workspace_paths::resolve(
                    workspace,
                    &root,
                    Path::new(src.1["code_root"].as_str().context("missing code root")?),
                )?;
                let file = workspace_paths::resolve(
                    workspace,
                    &base,
                    Path::new(code["file"].as_str().context("missing code file")?),
                )?;
                ensure!(file.is_file(), "missing implementation");
                let lines = fs::read_to_string(file)?
                    .replace("\r\n", "\n")
                    .replace('\r', "\n");
                let range = code["lines"]
                    .as_sequence()
                    .filter(|l| l.len() == 2)
                    .context("missing code range")?;
                let first = range[0]
                    .as_u64()
                    .filter(|a| *a > 0)
                    .context("bad code range")? as usize;
                let last = range[1].as_u64().context("bad code range")? as usize;
                let rows = lines.split('\n').collect::<Vec<_>>();
                ensure!(first <= last && last <= rows.len(), "invalid code lines");
                let text = rows[first - 1..last]
                    .iter()
                    .map(|s| s.trim_end())
                    .collect::<Vec<_>>()
                    .join("\n");
                extra = format!("{:x}", Sha256::digest(text))[..8].to_string();
            }
            let variant = meta["variant"].as_str().unwrap_or("");
            let fp = format!(
                "{:x}",
                Sha256::digest(format!("{kind}\0{variant}\0{body}\0{extra}"))
            );
            Ok(json!(["method", source.path, sha, &fp[..8]]))
        }
    }
}

fn index<'a>(
    workspace: &Path,
    root: &Path,
    kind: &str,
    indexes: &'a mut BTreeMap<(String, PathBuf), Index>,
) -> Result<&'a Index> {
    Ok(match indexes.entry((kind.to_owned(), root.to_owned())) {
        std::collections::btree_map::Entry::Vacant(e) => e.insert(load(workspace, root, kind)?),
        std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
    })
}

// The Writing cross-harness wire format uses the normalized Statement and
// Proof. A direct slide reference instead tracks the complete file.
fn writing_fact(
    workspace: &Path,
    dir: &Path,
    source: &Source,
    id: &str,
    cache: &mut Cache,
) -> Result<String> {
    let root = workspace_paths::resolve(workspace, dir, Path::new(&source.path))?;
    let Index::Cards(cards) = index(workspace, &root, "writing", &mut cache.indexes)? else {
        bail!("missing Writing deck")
    };
    let (path, meta) = cards
        .get(id)
        .with_context(|| format!("missing Writing fact {id}"))?;
    ensure!(
        matches!(
            meta["kind"].as_str(),
            Some("definition" | "theorem" | "proposition" | "lemma" | "corollary" | "remark")
        ),
        "expected a Writing fact"
    );
    let raw = fs::read_to_string(path)?;
    let (_, body) = split_frontmatter(&raw).context("missing Writing metadata")?;
    let sections = card_sections(body).collect::<BTreeMap<_, _>>();
    let text = ["Statement", "Proof"]
        .iter()
        .filter_map(|key| sections.get(key))
        .flat_map(|s| s.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ");
    ensure!(!text.is_empty(), "empty Writing fact {id}");
    Ok(format!("{:x}", Sha256::digest(text))[..8].to_owned())
}
