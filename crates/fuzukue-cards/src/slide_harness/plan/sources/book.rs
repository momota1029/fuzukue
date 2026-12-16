//! Legacy BorrowSnapshots compatibility. Hash the chosen proof, not every proof
//! of the claim. A placed prerequisite can still be pinned to another route.
use super::*;

type Key = (String, String); // owning route, card
#[derive(Default)]
struct Route {
    positions: BTreeMap<String, usize>,
    proofs: BTreeMap<String, BTreeSet<String>>,
    linked: BTreeMap<String, BTreeSet<String>>,
    borrows: BTreeMap<String, (String, String)>,
}
#[derive(Default)]
pub(super) struct Book {
    cards: Cards,
    defaults: BTreeMap<String, String>,
    routes: BTreeMap<String, Route>,
    versions: BTreeMap<Key, (String, Vec<String>)>,
    fingerprints: BTreeMap<String, String>,
}

pub(super) fn version(
    workspace: &Path,
    root: &Path,
    owner: &str,
    id: &str,
    cache: &mut BTreeMap<PathBuf, Book>,
) -> Result<String> {
    let book = match cache.entry(root.to_owned()) {
        std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::btree_map::Entry::Vacant(e) => {
            let cards = load_cards(workspace, root, "book", &toml::Table::new())?;
            let mut sorted = cards.iter().collect::<Vec<_>>();
            sorted.sort_by_key(|(_, (p, _))| p);
            let mut defaults = BTreeMap::new();
            for (id, (_, meta)) in sorted {
                if meta["kind"] == "A3" {
                    let claim = meta["proves"]
                        .as_str()
                        .context("missing Book proof target")?;
                    let pid = defaults.entry(claim.to_owned()).or_insert(id.clone());
                    if owned(meta) && !owned(&cards[pid].1) {
                        *pid = id.clone();
                    }
                }
            }
            e.insert(Book {
                cards,
                defaults,
                ..Book::default()
            })
        }
    };
    book.resolve(workspace, root, (owner.to_owned(), id.to_owned()))
}

fn owned(meta: &Yaml) -> bool {
    meta["owner"].as_bool() == Some(true) || meta["owner"].as_str().is_some_and(|s| !s.is_empty())
}

fn list<'a>(meta: &'a Yaml, field: &str) -> Result<&'a [Yaml]> {
    if meta[field].is_null() {
        return Ok(&[]);
    }
    Ok(meta[field]
        .as_sequence()
        .with_context(|| format!("invalid Book {field}"))?)
}

fn valid_route(slug: &str) -> bool {
    !slug.is_empty()
        && !slug.starts_with('-')
        && slug
            .bytes()
            .all(|b| b == b'-' || b.is_ascii_lowercase() || b.is_ascii_digit())
}

impl Book {
    fn route(&self, workspace: &Path, root: &Path, owner: &str) -> Result<Route> {
        let mut items = vec![];
        let mut appendix = vec![];
        let mut seen = BTreeSet::new();
        let mut pending = vec![(owner.to_owned(), None::<Yaml>)];
        let mut strict = false;
        while let Some((slug, data)) = pending.pop() {
            if let Some(data) = data {
                for section in list(&data, "sections")? {
                    items.extend_from_slice(list(section, "items")?);
                }
                appendix.extend_from_slice(list(&data, "appendix")?);
                continue;
            }
            ensure!(
                valid_route(&slug) && seen.insert(slug.clone()),
                "invalid or repeated Book route {slug}"
            );
            let path = workspace_paths::resolve(
                workspace,
                root,
                &Path::new("route").join(&slug).join("route.yaml"),
            )?;
            ensure!(path.is_file(), "missing Book route {slug}");
            let data = legacy_harness_yaml(&fs::read_to_string(path)?)?;
            if slug == owner {
                strict = data
                    .get("strict_borrows")
                    .map(|v| v.as_bool().context("invalid strict_borrows"))
                    .transpose()?
                    .unwrap_or(false);
            }
            let includes = list(&data, "includes")?.to_vec();
            pending.push((slug, Some(data)));
            for inc in includes.iter().rev() {
                pending.push((
                    inc.as_str().context("invalid Book include")?.to_owned(),
                    None,
                ));
            }
        }
        let mut route = Route::default();
        let mut sequence = Vec::new();
        let mut tail = Vec::new();
        for (item, at_end) in items
            .iter()
            .map(|v| (v, false))
            .chain(appendix.iter().map(|v| (v, true)))
        {
            if let Some(id) = item["proof_of"].as_str() {
                sequence.push((
                    self.defaults
                        .get(id)
                        .context("missing deferred Book proof")?
                        .clone(),
                    true,
                ));
                continue;
            }
            let id = item
                .as_str()
                .or_else(|| item["card"].as_str())
                .context("missing Book route card")?;
            let meta = &self
                .cards
                .get(id)
                .with_context(|| format!("missing Book card {id}"))?
                .1;
            if at_end {
                tail.push((id.to_owned(), false));
            } else {
                sequence.push((id.to_owned(), false));
            }
            if !matches!(meta["kind"].as_str(), Some("A1" | "A2" | "A5")) {
                continue;
            }
            let mode = if at_end {
                "appendix"
            } else {
                item["proof"].as_str().unwrap_or("owner")
            };
            match mode {
                "omit" | "later" => {}
                "appendix" | "owner" => {
                    if let Some(pid) = self.defaults.get(id) {
                        if mode == "appendix" {
                            tail.push((pid.clone(), false));
                        } else {
                            sequence.push((pid.clone(), true));
                        }
                    }
                }
                pid => {
                    ensure!(
                        self.cards
                            .get(pid)
                            .is_some_and(|(_, m)| m["kind"] == "A3" && m["proves"] == id),
                        "invalid selected proof {pid}"
                    );
                    sequence.push((pid.to_owned(), true));
                }
            }
        }
        let mut hints_only = !strict;
        for (i, (id, linked)) in sequence.into_iter().chain(tail).enumerate() {
            let meta = &self.cards[&id].1;
            route.positions.entry(id.clone()).or_insert(i);
            if meta["kind"] == "A3" {
                let claim = meta["proves"]
                    .as_str()
                    .context("missing Book proof target")?;
                let proofs = if linked {
                    &mut route.linked
                } else {
                    &mut route.proofs
                };
                proofs.entry(claim.to_owned()).or_default().insert(id);
            } else if meta["kind"] == "B5" {
                for borrow in list(meta, "borrows")? {
                    let dep = borrow["card"].as_str().context("missing borrowed card")?;
                    let upstream = borrow["owner"]
                        .as_str()
                        .context("missing upstream Book route")?;
                    hints_only &= upstream == "pool" && borrow.get("version").is_none();
                    let pin = (
                        upstream.to_owned(),
                        borrow["version"].as_str().unwrap_or("").to_owned(),
                    );
                    ensure!(
                        route
                            .borrows
                            .insert(dep.to_owned(), pin.clone())
                            .is_none_or(|p| p == pin),
                        "conflicting Book pins for {dep}"
                    );
                }
            }
        }
        if hints_only {
            route
                .borrows
                .retain(|id, _| !route.positions.contains_key(id));
        }
        Ok(route)
    }

    fn parts(&self, key: &Key) -> Result<Vec<Part>> {
        let (owner, id) = key;
        let route = &self.routes[owner];
        ensure!(
            route.positions.contains_key(id),
            "{id} absent from Book route {owner}"
        );
        let kind = self.cards[id].1["kind"]
            .as_str()
            .context("missing Book kind")?;
        ensure!(
            matches!(kind, "A1" | "A2" | "A4" | "A5" | "A6"),
            "not a mathematical prerequisite {id}"
        );
        let mut proofs = route
            .linked
            .get(id)
            .or_else(|| route.proofs.get(id))
            .cloned()
            .unwrap_or_default();
        if proofs.len() > 1 && !route.linked.contains_key(id) {
            let owners = proofs
                .iter()
                .filter(|p| owned(&self.cards[*p].1))
                .cloned()
                .collect::<BTreeSet<_>>();
            if owners.len() == 1 {
                proofs = owners;
            }
        }
        ensure!(
            proofs.len() <= 1 && (kind != "A2" || !proofs.is_empty()),
            "{owner}/{id} needs a unique selected proof"
        );
        let mut parts = vec![];
        for part in std::iter::once(id.clone()).chain(proofs) {
            let meta = &self.cards[&part].1;
            let mut dependencies = BTreeMap::new();
            for field in ["well_defined", "conventions", "requires"] {
                for raw in list(meta, field)? {
                    dependencies.insert(
                        raw.as_str().context("invalid Book dependency")?,
                        field != "well_defined",
                    );
                }
            }
            let mut deps = vec![];
            for (dep, early) in dependencies {
                if let Some(pos) = route.positions.get(dep) {
                    ensure!(
                        !early || *pos < route.positions[&part],
                        "{owner}/{part} uses {dep} before it is established"
                    );
                    deps.push(((owner.clone(), dep.to_owned()), None));
                } else {
                    let (upstream, pin) = route
                        .borrows
                        .get(dep)
                        .with_context(|| format!("missing Book pin for {dep}"))?;
                    deps.push(((upstream.clone(), dep.to_owned()), Some(pin.clone())));
                }
            }
            parts.push(Part { id: part, deps });
        }
        Ok(parts)
    }

    fn resolve(&mut self, workspace: &Path, root: &Path, start: Key) -> Result<String> {
        // Iterative postorder also detects cycles that cross route boundaries.
        let mut stack = vec![(start.clone(), None::<Vec<Part>>)];
        let mut active = BTreeSet::new();
        while let Some((key, parts)) = stack.pop() {
            if self.versions.contains_key(&key) {
                continue;
            }
            let (owner, id) = &key;
            if !self.routes.contains_key(owner) {
                self.routes
                    .insert(owner.clone(), self.route(workspace, root, owner)?);
            }
            let entrance = self.routes[owner].borrows.get(id);
            let Some(parts) = parts else {
                ensure!(
                    active.insert(key.clone()),
                    "Book dependency cycle at {owner}/{id}"
                );
                let parts = self.parts(&key)?;
                let mut pending = parts
                    .iter()
                    .flat_map(|p| p.deps.iter().map(|(k, _)| k.clone()))
                    .collect::<Vec<_>>();
                if let Some((upstream, _)) = entrance {
                    pending.push((upstream.clone(), id.clone()));
                }
                stack.push((key, Some(parts)));
                stack.extend(pending.into_iter().map(|k| (k, None)));
                continue;
            };
            active.remove(&key);
            let chosen = parts.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
            if let Some((upstream, pin)) = entrance {
                let (version, original) = &self.versions[&(upstream.clone(), id.clone())];
                ensure!(
                    pin == version && original == &chosen,
                    "stale Book borrow or different proof at {owner}/{id}"
                );
            }
            let mut payload = vec![];
            for part in parts {
                let mut pins = vec![];
                for (child, recorded) in part.deps {
                    let version = &self.versions[&child].0;
                    ensure!(
                        recorded.as_ref().is_none_or(|p| p == version),
                        "stale Book borrow at {owner}/{id}: {}/{}",
                        child.0,
                        child.1
                    );
                    pins.push((child.1, version));
                }
                if !self.fingerprints.contains_key(&part.id) {
                    self.fingerprints
                        .insert(part.id.clone(), fingerprint(&self.cards[&part.id])?);
                }
                payload.push(json!([part.id, self.fingerprints[&part.id], pins]));
            }
            let data = serde_json::to_vec(&(owner, payload))?;
            self.versions
                .insert(key, (format!("sha256:{:x}", Sha256::digest(data)), chosen));
        }
        Ok(self.versions[&start].0.clone())
    }
}
struct Part {
    id: String,
    deps: Vec<(Key, Option<String>)>,
}

// Section names and volatile review sections follow the Book templates. Unknown
// headings are not hashed by the legacy format. Reject wholly unrecognized cards.
fn section_key(kind: &str, name: &str) -> Option<&'static str> {
    Some(match (kind, name.to_ascii_lowercase().as_str()) {
        (_, "本文" | "body (imported text)") => "body",
        ("A1", "定義" | "definition") => "definition",
        ("A1", "前提" | "premises") => "premise",
        ("A1", "記法" | "notation") => "notation",
        ("A2", "仮定" | "hypotheses") => "hypotheses",
        ("A2", "結論" | "conclusion") => "conclusion",
        ("A2", "量化子" | "quantifiers") => "quantifiers",
        ("A2", "境界の場合" | "boundary cases") => "boundary",
        ("A3", "方針" | "plan") => "plan",
        ("A3", "段階" | "steps") => "steps",
        ("A3", "境界の場合の確認" | "boundary check") => "boundary-check",
        ("A3", "使った仮定" | "hypotheses used") => "used-hyps",
        ("A4", "設定" | "setting") => "setting",
        ("A4", "確認" | "verification") => "verification",
        ("A4", "何が分かるか" | "what it shows") => "lesson",
        ("A5", "問" | "question") => "question",
        ("A5", "解答" | "solution") => "solution",
        ("A5", "使う主張" | "claims used") => "uses",
        ("A6", "規約" | "convention") => "convention",
        ("A6", "適用範囲" | "scope") => "scope",
        ("A6", "例外の宣言のしかた" | "declaring exceptions") => "exceptions",
        _ => return None,
    })
}

fn fingerprint((path, meta): &(PathBuf, Yaml)) -> Result<String> {
    let raw = fs::read_to_string(path)?;
    fingerprint_text(path, meta, &raw)
}

fn fingerprint_text(path: &Path, meta: &Yaml, raw: &str) -> Result<String> {
    let (_, body) = split_frontmatter(raw).context("missing Book front matter")?;
    let kind = meta["kind"].as_str().context("missing Book kind")?;
    let variant = meta["variant"].as_str().unwrap_or("");
    let mut sections = BTreeMap::new();
    for (name, text) in card_sections(body) {
        let Some(key) = section_key(kind, name.trim()) else {
            continue;
        };
        ensure!(
            sections
                .insert(key, text.split_whitespace().collect::<Vec<_>>().join(" "))
                .is_none(),
            "duplicate Book section {name}"
        );
    }
    ensure!(
        !sections.is_empty(),
        "no versioned Book sections in {}",
        path.display()
    );
    let mut data = format!("{kind}\n{variant}");
    for (key, text) in sections {
        data.push_str(&format!("\n{key}:{text}"));
    }
    Ok(format!("{:x}", Sha256::digest(data)))
}

/// One immutable read operation. Reuse a pool across its configured routes,
/// keeping the choice of proof and all dependency pins specific to each route.
#[derive(Default)]
pub struct RouteEvidence {
    pools: BTreeMap<PathBuf, Book>,
}

impl RouteEvidence {
    /// Resolve a legacy Method reference under workspace/local. Never refresh a pin.
    pub fn version(
        &mut self,
        workspace: &Path,
        root: &Path,
        owner: &str,
        id: &str,
    ) -> Result<String> {
        let root = workspace_paths::resolve(workspace, workspace, root)?;
        ensure!(
            root.starts_with(workspace.canonicalize()?.join("local")) && root.is_dir(),
            "expected Book in workspace/local"
        );
        version(workspace, &root, owner, id, &mut self.pools)
    }

    /// Read only the cited card and the proof selected by the validated route.
    /// Other proofs, notes and unrelated cards stay out of the reader.
    pub fn excerpt(&self, root: &Path, owner: &str, id: &str) -> Result<Value> {
        let book = self
            .pools
            .get(&root.canonicalize()?)
            .context("unresolved Book pool")?;
        let (_, parts) = book
            .versions
            .get(&(owner.to_owned(), id.to_owned()))
            .context("unresolved Book version")?;
        let content = |key: &str| -> Result<String> {
            let (path, meta) = &book.cards[key];
            ensure!(
                path.canonicalize()? == *path && path.is_file(),
                "changed Book source path"
            );
            let raw = fs::read_to_string(path)?;
            let (front, body) = split_frontmatter(&raw).context("missing Book metadata")?;
            ensure!(
                &legacy_harness_yaml(front)? == meta
                    && fingerprint_text(path, meta, &raw)? == book.fingerprints[key],
                "Book source changed during review: {key}"
            );
            let kind = meta["kind"].as_str().context("missing Book kind")?;
            let text = card_sections(body)
                .filter(|(name, _)| section_key(kind, name.trim()).is_some())
                .map(|(_, value)| value.trim())
                .collect::<Vec<_>>()
                .join("\n\n");
            ensure!(
                !text.trim().is_empty(),
                "empty Book statement or proof {key}"
            );
            Ok(text)
        };
        let proof_id = parts.get(1);
        let proof = proof_id.map(|pid| content(pid)).transpose()?;
        let meta = &book.cards[id].1;
        let title = meta["title"].as_str().unwrap_or(id);
        // The lesson needs only direct dependencies of this result and the
        // selected proof. Do not disclose the bodies of other Book cards.
        let mut requires = BTreeSet::new();
        for part in parts {
            for dep in list(&book.cards[part].1, "requires")? {
                let dep = dep.as_str().context("invalid Book requirement")?;
                if dep != id {
                    requires.insert(dep);
                }
            }
        }
        if meta["kind"] == "A4" {
            if let Some(example) = meta["illustrates"].as_str() {
                requires.insert(example);
            }
        }
        Ok(json!({"title":title,"statement":content(id)?,"proof_id":proof_id,"proof":proof,
            "kind":meta["kind"],"env":meta["env"],"requires":requires}))
    }
}
