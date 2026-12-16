use super::*;
use catalog::Catalog;
use recipe::{Recipe, Step};

// Keep one deterministic example path for each hit. Set operations retain
// the first matching path and never merge equal local IDs across corpora.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub(super) struct Item {
    pub key: String,
    title: String,
    kind: String,
    review: Option<String>,
    class: Option<String>,
    impacted: bool,
    via: String,
}
type Set = BTreeMap<String, String>;

fn items(catalog: &Catalog, hits: &Set, limit: usize) -> Vec<Item> {
    hits.iter()
        .take(limit)
        .map(|(key, via)| {
            let n = &catalog.nodes[key];
            Item {
                key: key.clone(),
                title: n.title.clone(),
                kind: n.kind.clone(),
                review: n.review.clone(),
                class: n.class.clone(),
                impacted: n.impacted,
                via: via.clone(),
            }
        })
        .collect()
}

#[derive(Serialize)]
pub(super) struct Pending {
    pub id: String,
    pub basis: String,
    task: String,
    model: String,
    pub candidates: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    basis: String,
    keep: BTreeSet<String>,
}

impl Pending {
    fn path(&self, name: &str) -> PathBuf {
        PathBuf::from("workflow-decisions")
            .join(name)
            .join(&self.id)
            .join(format!("{}.json", self.basis))
    }
    fn validate(&self, decision: &Decision) -> Result<()> {
        ensure!(
            decision.basis == self.basis
                && decision
                    .keep
                    .iter()
                    .all(|k| self.candidates.iter().any(|i| i.key == *k)),
            "selection or review basis changed"
        );
        Ok(())
    }
    pub fn decide(&self, root: &Path, name: &str, keep: BTreeSet<String>) -> Result<Json> {
        let decision = Decision {
            basis: self.basis.clone(),
            keep,
        };
        self.validate(&decision)?;
        let path = self.path(name);
        ledger::create_text(root, &path, &serde_json::to_string(&decision)?)?;
        Ok(json!({"step":self.id,"basis":self.basis,"kept":decision.keep.len(),"path":path}))
    }
}

#[derive(Serialize)]
pub(super) struct Plan {
    pub name: String,
    pub query: Option<String>,
    pub recipe_sha256: String,
    pub revisions: BTreeMap<String, String>,
    manifests: BTreeMap<String, String>,
    pub siblings: BTreeMap<String, String>,
    evidence_sha256: String,
    pub steps: Vec<Json>,
    pub pending: Vec<Pending>,
    pub items: Vec<Item>,
    pub count: usize,
    pub limit: usize,
    pub blocked: bool,
    pub over_limit: bool,
    pub diff: Option<Json>,
    pub since: Option<String>,
}

fn combine(step: &Step, results: &BTreeMap<String, Set>) -> Set {
    let inputs = step.inputs.as_ref().unwrap();
    let mut out = results[&inputs[0]].clone();
    for other in &inputs[1..] {
        let set = &results[other];
        match step.op.as_str() {
            "intersect" => out.retain(|k, _| set.contains_key(k)),
            "difference" => out.retain(|k, _| !set.contains_key(k)),
            _ => {
                for (key, path) in set {
                    out.entry(key.clone()).or_insert_with(|| path.clone());
                }
            }
        }
    }
    out
}

const FOLLOW_LIMIT: usize = 1024;
const MAX_HITS: usize = 100_000;
const MAX_PATH: usize = 4096;

pub(super) fn evaluate(
    name: &str,
    text: &str,
    input: &mut Input<'_>,
    catalog: &mut Catalog,
    siblings: &BTreeMap<String, String>,
    query: Option<&str>,
) -> Result<Plan> {
    let recipe = Recipe::parse(text, &catalog.revisions)?;
    let words: Vec<_> = query
        .into_iter()
        .flat_map(str::split_whitespace)
        .map(str::to_lowercase)
        .collect();
    let mut results = BTreeMap::<String, Set>::new();
    let mut steps = vec![];
    let mut pending = vec![];
    let mut total = 0;
    let mut bytes = 0;
    let mut blocked = false;
    let mut exceeded = false;
    for step in &recipe.steps {
        let id = &step.id;
        let mut state = "ready";
        let mut unresolved = 0;
        let mut receipt = None;
        let mut duplicates = 0;
        let skip = step
            .when
            .as_ref()
            .is_some_and(|d| results.get(d).is_some_and(Set::is_empty))
            || step
                .unless
                .as_ref()
                .is_some_and(|d| results.get(d).is_some_and(|s| !s.is_empty()));
        let hits = if skip {
            state = "skipped";
            Set::new()
        } else if step.deps().any(|d| !results.contains_key(d)) {
            state = "waiting";
            Set::new()
        } else {
            let source = step.from.as_ref().map(|s| &results[s]);
            match step.op.as_str() {
                "select" => catalog
                    .nodes
                    .iter()
                    .filter(|(k, n)| {
                        if !step.matches(k, n) {
                            return false;
                        }
                        if words.is_empty() {
                            return true;
                        }
                        let text = format!("{} {} {}", k, n.title, n.search).to_lowercase();
                        words.iter().all(|w| text.contains(w))
                    })
                    .map(|(key, _)| (key.clone(), id.clone()))
                    .collect(),
                "filter" => source
                    .unwrap()
                    .iter()
                    .filter(|(k, _)| step.matches(k, &catalog.nodes[*k]))
                    .map(|(k, p)| (k.clone(), p.clone()))
                    .collect(),
                "follow" => {
                    let source = source.unwrap();
                    let incoming = step.direction.as_deref() == Some("incoming");
                    ensure!(source.len()<=FOLLOW_LIMIT,"{id}: narrow the previous selection to {FOLLOW_LIMIT} before following links");
                    catalog.prefetch(&source.keys().cloned().collect::<Vec<_>>())?;
                    let mut out = Set::new();
                    for (key, path) in source {
                        for (other, status) in catalog.links(key, incoming)? {
                            if matches!(status.as_str(), "unsupported" | "missing" | "ambiguous")
                                || !catalog.nodes.contains_key(&other)
                            {
                                unresolved += 1;
                                continue;
                            }
                            if step.status.as_ref().is_some_and(|s| s != &status)
                                || !step.matches(&other, &catalog.nodes[&other])
                            {
                                continue;
                            }
                            let via = format!(
                                "{path} / {id} {} {key} ({status})",
                                if incoming { "←" } else { "→" }
                            );
                            ensure!(via.len() <= MAX_PATH, "{id}: traversal path too long");
                            if out.contains_key(&other) {
                                duplicates += 1;
                            } else {
                                out.insert(other, via);
                            }
                        }
                    }
                    out
                }
                "review" => {
                    let source = source.unwrap();
                    if source.is_empty() {
                        state = "skipped";
                        Set::new()
                    } else if source.len() > recipe.limit {
                        state = "over_limit";
                        exceeded = true;
                        Set::new()
                    } else {
                        let candidates = items(catalog, source, recipe.limit);
                        // Pin each review to the exact candidates and involved editions.
                        // Independent branches retain their decisions on resume.
                        let scopes: BTreeSet<_> = source
                            .keys()
                            .filter_map(|k| {
                                k.split_once('/')
                                    .map(|(a, _)| (a, &catalog.digests[a], siblings.get(a)))
                            })
                            .collect();
                        let basis = hash(&serde_json::to_vec(&(
                            "selection-v1",
                            query,
                            name,
                            step,
                            &candidates,
                            scopes,
                        ))?);
                        let gate = Pending {
                            id: id.clone(),
                            basis,
                            task: step.task.clone().unwrap(),
                            model: step.model.clone().unwrap_or_else(|| "auto".into()),
                            candidates,
                        };
                        if let Some(raw) = input.read_optional(&gate.path(name))? {
                            let d: Decision = serde_json::from_str(&raw)?;
                            gate.validate(&d)?;
                            receipt = Some(hash(raw.as_bytes()));
                            state = "resumed";
                            source
                                .iter()
                                .filter(|(k, _)| d.keep.contains(*k))
                                .map(|(k, p)| (k.clone(), p.clone()))
                                .collect()
                        } else {
                            state = "pending";
                            pending.push(gate);
                            Set::new()
                        }
                    }
                }
                _ => {
                    let out = combine(step, &results);
                    if step.op == "union" {
                        duplicates = step
                            .inputs
                            .iter()
                            .flatten()
                            .map(|i| results[i].len())
                            .sum::<usize>()
                            - out.len();
                    }
                    out
                }
            }
        };
        total += hits.len();
        bytes += hits.iter().map(|(k, p)| k.len() + p.len()).sum::<usize>();
        ensure!(
            total <= MAX_HITS && bytes <= 16 * 1024 * 1024,
            "workflow exceeds local selection budget; add a filter"
        );
        steps.push(json!({"id":id,"op":step.op,"state":state,"count":hits.len(),"unresolved":unresolved,
            "duplicates":duplicates,"receipt":receipt,"depends_on":step.deps().collect::<Vec<_>>()}));
        if matches!(state, "pending" | "waiting" | "over_limit") {
            blocked = true;
        } else {
            results.insert(id.clone(), hits);
        }
    }
    let empty = Set::new();
    let output = results
        .get(&recipe.steps.last().unwrap().id)
        .unwrap_or(&empty);
    let over_limit = exceeded || output.len() > recipe.limit;
    Ok(Plan {
        name: name.into(),
        query: query.map(str::to_string),
        recipe_sha256: hash(text.as_bytes()),
        steps,
        items: items(catalog, output, recipe.limit),
        count: output.len(),
        pending,
        limit: recipe.limit,
        over_limit,
        blocked: blocked || over_limit,
        manifests: catalog.digests.clone(),
        revisions: catalog.revisions.clone(),
        siblings: siblings.clone(),
        evidence_sha256: catalog.evidence_digest(),
        diff: None,
        since: None,
    })
}
