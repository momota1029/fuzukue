use super::{navigation::Document, *};
use std::collections::VecDeque;

const EDGE_LIMIT: usize = 100_000;
const IMPORT_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CorpusKind {
    Method,
    Writing,
}

impl CorpusKind {
    fn label(self) -> &'static str {
        match self {
            Self::Method => "method",
            Self::Writing => "writing",
        }
    }
}

pub(super) fn namespace(value: &str) -> bool {
    value.len() <= 48
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn token(value: &str) -> bool {
    super::super::valid_id(value).is_ok()
}

/// Parse a qualified evidence ID, using the same rules as index link resolution.
/// A valid namespace and ID do not by themselves establish that a card exists.
pub fn split_reference(value: &str) -> Option<(&str, &str)> {
    let (ns, id) = value.split_once(':')?;
    (namespace(ns) && token(id)).then_some((ns, id))
}

pub(super) fn native_hashes(
    base: &Path,
    root: &Path,
    options: &Options,
    inputs: NativeInputs<'_>,
) -> Result<BTreeMap<String, String>> {
    let mut names = BTreeSet::from([options.namespace.clone()]);
    validate_roots(base, root, options, &mut names)?;
    let mut hashes = BTreeMap::new();
    for (kind, ns, path) in &options.corpora {
        let roots = inputs.roots.get(ns).map(Vec::as_slice).unwrap_or_default();
        for (id, hash) in (inputs.resolve)(*kind, &base.join(path), roots)? {
            ensure!(
                token(&id) && token(&hash),
                "invalid native fingerprint in {ns}"
            );
            ensure!(hashes.len() < ENTRY_LIMIT, "too many native fingerprints");
            hashes.insert(format!("{ns}:{id}"), hash);
        }
    }
    Ok(hashes)
}

// Recheck the imported roots before resolving native fingerprints on a
// watch poll. A previously selected directory may have been moved or replaced.
fn validate_roots(
    base: &Path,
    root: &Path,
    options: &Options,
    names: &mut BTreeSet<String>,
) -> Result<Vec<(CorpusKind, PathBuf, Vec<Identity>)>> {
    ensure!(
        namespace(&options.namespace),
        "invalid literature namespace"
    );
    ensure!(
        options.corpora.len() + options.fingerprints.len() <= 128,
        "too many evidence bindings"
    );
    let mut roots: Vec<(CorpusKind, PathBuf, Vec<Identity>)> = Vec::new();
    let project = ancestors(base, root)?;
    for (kind, ns, path) in &options.corpora {
        ensure!(
            namespace(ns) && names.insert(ns.clone()),
            "choose distinct corpus namespaces"
        );
        ensure!(
            relative(path),
            "expected a scoped relative corpus directory"
        );
        let path = base.join(path);
        let identity = ancestors(base, &path)?;
        ensure!(
            !overlaps(&project, &identity),
            "literature and evidence roots overlap"
        );
        for (other_kind, other_path, other) in &roots {
            if !overlaps(&identity, other) {
                continue;
            }
            let (method, writing, writing_path) = if *kind == CorpusKind::Method {
                (&identity, other, other_path)
            } else {
                (other, &identity, &path)
            };
            let reserved = ["pool", "src", "route", "runs"];
            ensure!(
                kind != other_kind
                    && writing.get(1) == method.first()
                    && writing_path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| !reserved
                            .iter()
                            .any(|reserved| name.eq_ignore_ascii_case(reserved))),
                "evidence roots overlap"
            );
        }
        roots.push((*kind, path, identity));
    }
    Ok(roots)
}

pub(super) struct Imports {
    names: BTreeSet<String>,
    pub approved: BTreeMap<String, String>,
    cards: Vec<(String, CorpusKind, PathBuf, Mapping)>,
}

impl Imports {
    pub fn load(
        base: &Path,
        root: &Path,
        input: &mut Input<'_>,
        options: &Options,
    ) -> Result<Self> {
        let mut result = Self {
            names: BTreeSet::from([options.namespace.clone()]),
            approved: BTreeMap::new(),
            cards: Vec::new(),
        };
        let roots = validate_roots(base, root, options, &mut result.names)?;
        let mut seen_prints = BTreeSet::new();
        for (ns, path) in &options.fingerprints {
            ensure!(
                namespace(ns) && seen_prints.insert(ns),
                "choose one fingerprint file per namespace"
            );
            ensure!(
                relative(path) && Path::new(path).extension().is_some_and(|ext| ext == "json"),
                "expected a scoped fingerprint JSON file"
            );
            let text = input.read(Path::new(path))?;
            ensure!(
                text.len() <= DETAIL_LIMIT,
                "fingerprint file exceeds the size limit"
            );
            let _: serde_json::Map<String, Json> =
                serde_json::from_str(&text).context("invalid fingerprint JSON")?;
            // The Harness parser also rejects duplicate JSON object keys.
            let values = mapping(input.parse_yaml(&text)?.value)?;
            result.names.insert(ns.clone());
            for (id, value) in &values {
                let id = id
                    .as_str()
                    .filter(|id| token(id))
                    .context("invalid fingerprint ID")?;
                let hash = value
                    .as_str()
                    .filter(|hash| token(hash))
                    .context("invalid fingerprint")?;
                ensure!(
                    result.approved.len() < ENTRY_LIMIT,
                    "too many approved fingerprints"
                );
                result.approved.insert(format!("{ns}:{id}"), hash.into());
            }
        }

        let mut bytes = 0;
        for ((_, ns, _), (kind, path, _)) in options.corpora.iter().zip(roots) {
            let root = path.strip_prefix(base)?;
            let scopes: &[&str] = match kind {
                CorpusKind::Writing => &["cards"],
                CorpusKind::Method => &["pool", "src", "route"],
            };
            for scope in scopes {
                let mut pending = vec![(root.join(scope), 1)];
                while let Some((folder, depth)) = pending.pop() {
                    for (name, kind_at_path) in input.children(&folder)?.unwrap_or_default() {
                        let Some(name) = name.to_str().filter(|name| relative(name)) else {
                            continue;
                        };
                        let path = folder.join(name);
                        let at_limit = match *scope {
                            "cards" => depth >= 2,
                            "route" => depth >= 3,
                            "src" => true,
                            _ => false,
                        };
                        if kind_at_path == Kind::Directory && !at_limit {
                            if *scope != "route"
                                || depth != 2
                                || matches!(name, "card" | "map" | "finding")
                            {
                                pending.push((path, depth + 1));
                            }
                            continue;
                        }
                        if kind_at_path != Kind::File
                            || !name.ends_with(".md")
                            || (*scope == "cards" && depth != 2)
                            || (*scope == "route" && depth != 3)
                            || locator(&path).is_none()
                        {
                            continue;
                        }
                        let text = input
                            .read_header(&path)?
                            .context("evidence card disappeared")?;
                        if text.is_empty() {
                            continue;
                        }
                        bytes += text.len();
                        ensure!(
                            bytes <= IMPORT_LIMIT,
                            "evidence front matter exceeds the aggregate limit"
                        );
                        let fields = mapping(
                            input
                                .parse_yaml(&text)
                                .with_context(|| {
                                    format!("{}: invalid evidence front matter", path.display())
                                })?
                                .value,
                        )?;
                        if string(fields.get("id")).is_some_and(token) {
                            ensure!(
                                result.cards.len() < ENTRY_LIMIT,
                                "too many imported evidence cards"
                            );
                            result.cards.push((ns.clone(), kind, path, fields));
                        }
                    }
                }
            }
        }
        // The legacy graph visits Method corpora before Writing corpora. Sort
        // paths within each group so a nested Writing root cannot move ahead
        // of Method cards solely because its directory name sorts first.
        result.cards.sort_by(|a, b| {
            let rank = |kind: CorpusKind| match kind {
                CorpusKind::Method => 0,
                CorpusKind::Writing => 1,
            };
            rank(a.1).cmp(&rank(b.1)).then_with(|| a.2.cmp(&b.2))
        });
        Ok(result)
    }
}

#[cfg(unix)]
type Identity = (u64, u64);
#[cfg(not(unix))]
type Identity = PathBuf;

fn ancestors(base: &Path, root: &Path) -> Result<Vec<Identity>> {
    let mut result = Vec::new();
    for path in root.ancestors().take_while(|path| *path != base) {
        let handle = open_directory(path)
            .with_context(|| format!("{}: invalid corpus directory", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = handle.metadata()?;
            result.push((meta.dev(), meta.ino()));
        }
        #[cfg(not(unix))]
        {
            let _ = handle;
            result.push(path.canonicalize()?);
        }
    }
    Ok(result)
}

fn overlaps(a: &[Identity], b: &[Identity]) -> bool {
    a.first().is_some_and(|id| b.contains(id)) || b.first().is_some_and(|id| a.contains(id))
}

#[derive(Default)]
struct Node {
    summary: Json,
    targets: Vec<String>,
    expected: BTreeMap<String, String>,
    links: Vec<Json>,
    incoming: Vec<Json>,
}

struct Graph {
    nodes: BTreeMap<String, Node>,
    order: Vec<String>,
    edges: usize,
}

impl Graph {
    fn add(
        &mut self,
        ns: &str,
        id: &str,
        mut summary: Json,
        targets: Vec<String>,
        anchors: Option<&Value>,
    ) -> Result<()> {
        if !token(id) {
            return Ok(());
        }
        let key = format!("{ns}:{id}");
        if let Some(node) = self.nodes.get_mut(&key) {
            *node = Node {
                summary: json!({"id": key, "title": key, "kind": "ambiguous"}),
                ..Node::default()
            };
            return Ok(());
        }
        ensure!(self.nodes.len() < ENTRY_LIMIT, "too many evidence entries");
        self.edges += targets.len();
        ensure!(self.edges <= EDGE_LIMIT, "too many evidence references");
        summary["id"] = json!(key);
        let expected = anchors
            .and_then(Value::as_mapping)
            .into_iter()
            .flat_map(Mapping::iter)
            .filter_map(|(k, v)| {
                let hash = v
                    .as_str()
                    .or_else(|| v.as_mapping()?.get("fingerprint")?.as_str())?;
                token(hash).then_some((k.as_str()?.to_owned(), hash.to_owned()))
            })
            .collect();
        self.order.push(key.clone());
        self.nodes.insert(
            key,
            Node {
                summary,
                targets,
                expected,
                ..Node::default()
            },
        );
        Ok(())
    }

    fn connect(&mut self, namespace: &str, harness: &Harness, imports: &Imports) {
        let mut edges = Vec::new();
        let mut changed = BTreeSet::new();
        for id in &self.order {
            let node = &self.nodes[id];
            let owner = id.split_once(':').unwrap().0;
            let mut seen = BTreeSet::new();
            for target in node.targets.iter().filter(|id| seen.insert(*id)) {
                let status = match split_reference(target) {
                    Some((ns, _)) if imports.names.contains(ns) => {
                        self.status(namespace, harness, imports, node, owner, target)
                    }
                    _ => "unsupported",
                };
                if status == "changed" {
                    changed.insert(id.clone());
                }
                edges.push((id.clone(), target.clone(), status));
            }
        }
        for (id, target, status) in edges {
            self.nodes
                .get_mut(&id)
                .unwrap()
                .links
                .push(json!({"id": target, "status": status}));
            if let Some(node) = self.nodes.get_mut(&target) {
                node.incoming.push(json!({"id": id, "status": status}));
            }
        }

        let mut pending: VecDeque<_> = changed.iter().cloned().collect();
        while let Some(id) = pending.pop_front() {
            let node = self.nodes.get_mut(&id).unwrap();
            node.summary["impacted"] = json!(true);
            for incoming in &node.incoming {
                let parent = incoming["id"].as_str().unwrap();
                if changed.insert(parent.to_owned()) {
                    pending.push_back(parent.to_owned());
                }
            }
        }
    }

    fn status(
        &self,
        namespace: &str,
        harness: &Harness,
        imports: &Imports,
        consumer: &Node,
        owner: &str,
        target: &str,
    ) -> &'static str {
        let Some(node) = self.nodes.get(target) else {
            return "missing";
        };
        if node.summary["kind"] == "ambiguous" {
            return "ambiguous";
        }
        let (ns, id) = target.split_once(':').unwrap();
        let short = || {
            (owner == ns && consumer.summary["kind"] != "writing")
                .then(|| consumer.expected.get(id))
                .flatten()
        };
        let Some(expected) = consumer.expected.get(target).or_else(short) else {
            return "unanchored";
        };
        let actual = imports.approved.get(target).or_else(|| {
            (namespace == ns
                && node.summary["route"].is_null()
                && node.summary["kind"] != "fingerprint")
                .then(|| harness.fingerprints.get(id))
                .flatten()
        });
        match actual {
            None => "unknown",
            Some(actual) if actual == expected => "current",
            Some(_) => "changed",
        }
    }
}

fn targets<'a>(
    meta: &'a Mapping,
    keys: &'a [&str],
    local: Option<&'a str>,
) -> impl Iterator<Item = String> + 'a {
    keys.iter()
        .flat_map(move |key| {
            ids(
                meta.get(*key),
                &[
                    "card", "record", "source", "claim", "search", "point", "section", "id",
                ],
            )
        })
        .filter_map(move |id| {
            if split_reference(id).is_some() {
                return Some(id.to_owned());
            }
            match local {
                Some(ns) if token(id) => Some(format!("{ns}:{id}")),
                Some(_) => None,
                None if token(id) => Some(id.into()),
                None => Some("(invalid reference)".into()),
            }
        })
}

fn safe_title<'a>(title: Option<&'a str>, id: &'a str) -> &'a str {
    title
        .filter(|title| {
            !title.is_empty()
                && title.len() <= 512
                && !title.chars().any(char::is_control)
                && !title.split_whitespace().any(|word| {
                    word.starts_with(['/', '~', '\\'])
                        || word.contains(":\\")
                        || word.contains(":/")
                })
        })
        .unwrap_or(id)
}

pub(super) fn graph(
    harness: &Harness,
    input: &mut Input<'_>,
    ns: &str,
    imports: &Imports,
    entries: &[Json],
    routes: &[Document],
    edition: &mut Edition,
) -> Result<Vec<Json>> {
    let anchors = read_mapping(input, "pool/anchors.yaml")?;
    let mut graph = Graph {
        nodes: BTreeMap::new(),
        order: Vec::new(),
        edges: 0,
    };
    for (ordinal, entry) in entries.iter().enumerate() {
        let id = entry["id"].as_str().unwrap();
        let kind = entry["kind"].as_str().unwrap();
        let (meta, fields) = match kind {
            "claim" => (
                &harness.claims[id].metadata.fields,
                &["supports", "against", "null", "context", "searches"][..],
            ),
            "record" => (&harness.records[id].fields, &["src"][..]),
            _ => (&harness.sources[id].metadata.fields, &[][..]),
        };
        // Body references are a sorted set. An incidental mention must not
        // move a declared record ahead of its siblings or evidence group.
        // Keep external references first and append any body-only records.
        let refs = targets(meta, &["ext"], Some(ns))
            .chain(targets(meta, fields, Some(ns)))
            .chain(
                harness
                    .dependencies
                    .get(id)
                    .into_iter()
                    .flatten()
                    .map(|key| format!("{ns}:{key}")),
            )
            .collect();
        let title = safe_title(entry["title"].as_str(), id);
        let mut node = json!({"kind": kind, "entry": ordinal});
        if Some(title) != entry["title"].as_str() {
            node["title"] = json!(title);
        }
        if kind == "claim" {
            node["review"] = json!(entry["review"].as_str().unwrap_or("unread"));
        }
        graph.add(
            ns,
            id,
            node,
            refs,
            anchors.get(id).or_else(|| meta.get("anchors")),
        )?;
    }

    let mut sections = BTreeMap::<String, Option<Vec<String>>>::new();
    for (kind, path) in [
        ("section", "pool/sections.yaml"),
        ("point", "pool/points.yaml"),
    ] {
        let mut documents = keyed(read_value(input, path)?)?;
        let folder = if kind == "section" {
            "pool/sections"
        } else {
            "pool/points"
        };
        documents.extend(markdown_documents(input, folder)?);
        for (id, meta) in documents {
            if kind == "section" && token(&id) {
                let claims = targets(&meta, &["main", "also"], Some(ns)).collect();
                // A duplicate section has no single claim list to resolve.
                if sections.contains_key(&id) {
                    sections.insert(id.clone(), None);
                } else {
                    sections.insert(id.clone(), Some(claims));
                }
            }
            let mut derived = Vec::new();
            if kind == "point" {
                if let Some(claims) = meta.get("claims").and_then(Value::as_mapping) {
                    derived.extend(targets(claims, &["main", "also"], Some(ns)));
                }
                for section in one_or_many(meta.get("sections")) {
                    if let Some(fields) = section.as_mapping() {
                        derived.extend(targets(
                            fields,
                            &["main", "also", "says", "against"],
                            Some(ns),
                        ));
                    } else if let Some(id) = section.as_str() {
                        let local = split_reference(id)
                            .filter(|(owner, _)| *owner == ns)
                            .map(|(_, id)| id)
                            .or_else(|| token(id).then_some(id));
                        if let Some(Some(claims)) = local.and_then(|id| sections.get(id)) {
                            ensure!(
                                derived.len() + claims.len() <= EDGE_LIMIT,
                                "too many evidence references"
                            );
                            derived.extend(claims.iter().cloned());
                        }
                    }
                }
            }
            // Keep the order of local claim dependencies, including claims
            // reached through sections. Section IDs follow those claims.
            let mut seen = BTreeSet::new();
            derived.retain(|target| seen.insert(target.clone()));
            let refs: Vec<String> = targets(&meta, &["ext"], None)
                .chain(derived)
                .chain(targets(
                    &meta,
                    &[
                        "items", "claims", "evidence", "points", "sections", "records", "main",
                        "also", "says", "against",
                    ],
                    Some(ns),
                ))
                .collect();
            graph.add(ns, &id, json!({"kind": kind, "title": safe_title(string(meta.get("title").or_else(|| meta.get("label"))), &id)}),
                refs, anchors.get(&id).or_else(|| meta.get("anchors")))?;
        }
    }
    for route in routes {
        for section in route.data["sections"].as_array().unwrap() {
            let key = section["id"].as_str().unwrap();
            if !token(key) {
                continue;
            }
            let id = format!("{}.{key}", route.id);
            let refs = section["claims"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Json::as_str)
                .filter_map(|id| {
                    if split_reference(id).is_some() {
                        Some(id.into())
                    } else if token(id) {
                        Some(format!("{ns}:{id}"))
                    } else {
                        None
                    }
                })
                .collect();
            graph.add(ns, &id, json!({"kind": "section", "title": safe_title(section["title"].as_str(), key), "route": route.id}),
                refs, anchors.get(format!("{}/{key}", route.id)))?;
        }
    }
    for (namespace, kind, path, meta) in &imports.cards {
        let id = string(meta.get("id")).unwrap();
        let (fields, anchor_key, local) = match kind {
            CorpusKind::Writing => (&["evidence"][..], "evidence_anchors", None),
            CorpusKind::Method => (
                &[
                    "requires",
                    "evidence",
                    "realizes",
                    "shows",
                    "produced_by",
                    "references",
                ][..],
                "anchors",
                Some(namespace.as_str()),
            ),
        };
        let refs = targets(meta, fields, local).collect();
        graph.add(namespace, id, json!({
            "kind": kind.label(), "title": safe_title(string(meta.get("title").or_else(|| meta.get("label"))), id),
            "path": locator(path),
        }), refs, meta.get(anchor_key))?;
    }

    let searches: BTreeSet<_> = graph
        .nodes
        .values()
        .flat_map(|node| &node.targets)
        .filter_map(|target| split_reference(target))
        .filter_map(|(owner, id)| (owner == ns && harness.searches.contains_key(id)).then_some(id))
        .map(str::to_owned)
        .collect();
    for id in searches {
        graph.add(
            ns,
            &id,
            json!({"kind": "search", "title": id}),
            Vec::new(),
            None,
        )?;
    }
    for target in imports
        .approved
        .keys()
        .filter(|id| !graph.nodes.contains_key(*id))
        .cloned()
        .collect::<Vec<_>>()
    {
        let (owner, id) = target.split_once(':').unwrap();
        graph.add(
            owner,
            id,
            json!({"kind": "fingerprint", "title": id}),
            Vec::new(),
            None,
        )?;
    }
    graph.connect(ns, harness, imports);

    let mut summaries = Vec::new();
    for (ordinal, (id, node)) in graph.nodes.into_iter().enumerate() {
        edition.add(
            format!("evidence-{ordinal}.json"),
            &json!({
                "id": id, "generation": PLACEHOLDER, "links": node.links, "incoming": node.incoming,
            }),
            true,
        )?;
        summaries.push(node.summary);
    }
    Ok(summaries)
}
