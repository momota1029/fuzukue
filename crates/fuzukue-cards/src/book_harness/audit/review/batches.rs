//! Split a fixed, ordered selection by the cost of its complete evidence.
//! The plan is read-only unless a new packet directory is requested.
use super::*;
const SEP: &str = "\n\n---\n\n";

struct Row {
    id: String,
    text: String,
    chars: usize,
    deps: BTreeSet<String>,
    entry: Json,
}
struct ReviewContext {
    text: String,
    chars: usize,
    full: bool,
}
struct Group {
    cards: String,
    manifest: Json,
    anchors: Option<String>,
    readme: String,
}
struct Input<'a> {
    role: &'a str,
    route: &'a str,
    rows: Vec<Row>,
    context: BTreeMap<String, ReviewContext>,
    shared: String,
}

fn context(card: &Item, id: &str, full: bool, solution: bool) -> String {
    let kind = card.kind();
    if full {
        return format!("<!-- CONTEXT {id} [{kind}] frozen body -->\n{}", card.body);
    }
    let keys: &[&str] = match kind {
        "A4" => &["setting", "verification", "lesson", "body"],
        "A5" if solution => &["question", "solution"],
        "A5" => &["question", "body"],
        "A6" => &["convention", "scope", "body"],
        _ => &[
            "definition",
            "hypotheses",
            "conclusion",
            "quantifiers",
            "convention",
            "body",
        ],
    };
    let mut text = keys
        .iter()
        .filter_map(|key| {
            let value = card.field(key);
            (!value.is_empty()).then(|| format!("## {key}\n{value}"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(claim) = card.meta["proves"].as_str() {
        text =
            format!("Proof of [[{claim}]]. Inspect the frozen proof before relying on this step.");
    }
    if text.is_empty() {
        text = "Consult the frozen material for this premise.".to_owned();
    }
    let scope = if solution {
        "statement and solution"
    } else {
        "statement only"
    };
    format!("<!-- CONTEXT {id} [{kind}] {scope} -->\n{text}")
}

impl<'a> Input<'a> {
    fn build(book: &'a Book, role: &'a str, targets: &[String]) -> Result<Self> {
        let math = role == "math";
        let role = if math { "math" } else { "output" };
        let mut pending = targets.iter().map(String::as_str).collect::<BTreeSet<_>>();
        let mut ordered = Vec::new();
        for id in book.route.sections.iter().flat_map(|s| &s.cards) {
            for key in std::iter::once(id).chain(book.proof.get(id)) {
                if pending.remove(key.as_str()) {
                    ordered.push(key.as_str());
                }
            }
        }
        ordered.extend(
            targets
                .iter()
                .map(String::as_str)
                .filter(|id| pending.contains(id)),
        );
        let selected = ordered
            .into_iter()
            .map(|id| {
                let card = book
                    .items
                    .get(id)
                    .with_context(|| format!("unknown target {id}"))?;
                Ok((id, card))
            })
            .collect::<Result<Vec<_>>>()?;
        // Legacy lean-source packets move fields shared by the entire selection
        // to the pinned anchors file. Keep that choice stable across all cuts.
        let mut common = BTreeMap::new();
        if !math {
            let (_, first) = selected.first().context("empty selection")?;
            for key in ["job_scope", "edition", "source_sha256"] {
                let value = &first.meta[key];
                if value.as_str().is_some_and(|s| !s.is_empty())
                    && selected.iter().all(|(_, c)| &c.meta[key] == value)
                {
                    common.insert(key, value);
                }
            }
        }
        let mut rows = Vec::new();
        let mut full = BTreeSet::new();
        let mut solutions = BTreeSet::new();
        for (id, card) in selected {
            if !math {
                ensure!(card.kind() == "C2", "source packets require C2 targets");
            } else {
                ensure!(
                    card.kind().starts_with('A'),
                    "math packets require A-series targets"
                );
            }
            let mut metadata = card.meta.clone();
            metadata.as_object_mut().unwrap().retain(|key, _| {
                !matches!(key.as_str(), "status" | "reviews" | "anchors")
                    && !common.contains_key(key.as_str())
                    && (!math
                        || !matches!(
                            key.as_str(),
                            "searched" | "area" | "formula_index" | "index"
                        ))
            });
            let front = serde_yaml::to_string(&metadata)?;
            let text = format!(
                "<!-- REVIEW {id} fingerprint {} -->\n---\n{front}---\n{}",
                &card.fp[..8],
                card.body
            );
            let mut deps = card.refs("requires")?.into_iter().collect::<BTreeSet<_>>();
            if let Some(owner) = book.proof.get(id) {
                deps.extend(book.items[owner].refs("requires")?);
            }
            if let Some(claim) = card.meta["proves"].as_str() {
                for dep in &deps {
                    if *dep != claim
                        && book
                            .items
                            .get(*dep)
                            .is_some_and(|c| c.kind() == "A5" && !c.field("solution").is_empty())
                    {
                        solutions.insert(*dep);
                    }
                }
                deps.insert(claim);
            }
            for key in deps.clone() {
                if let Some(claim) = book.items.get(key).and_then(|v| v.meta["proves"].as_str()) {
                    deps.insert(claim);
                }
            }
            if math {
                for key in ["conventions", "well_defined"] {
                    deps.extend(card.refs(key)?);
                }
            } else {
                let mapped = book.mapping(card)?;
                deps.extend(mapped.iter().copied());
                full.extend(mapped);
            }
            deps.remove(id);
            let entry = book.entry(id, role, &deps)?;
            rows.push(Row {
                id: id.to_owned(),
                chars: text.chars().count(),
                text,
                entry,
                deps: deps.into_iter().map(str::to_owned).collect(),
            });
        }
        let mut context_map = BTreeMap::new();
        for id in rows.iter().flat_map(|r| &r.deps) {
            context_map.entry(id.clone()).or_insert_with(|| {
                let full = full.contains(id.as_str());
                let text = context(&book.items[id], id, full, solutions.contains(id.as_str()));
                ReviewContext {
                    chars: text.chars().count(),
                    text,
                    full,
                }
            });
        }
        Ok(Self {
            role,
            route: &book.route.slug,
            rows,
            context: context_map,
            shared: if common.is_empty() {
                String::new()
            } else {
                format!(
                    "# Shared by every REVIEW row in this packet\n\n{}\n",
                    serde_yaml::to_string(&common)?
                )
            },
        })
    }

    // Minimize oversized singletons, then packet count, then duplicated text.
    // A later REVIEW can replace a longer CONTEXT, so only the review size
    // gives a monotone bound for ending the inner loop.
    fn cuts(&self, limit: usize) -> Vec<(usize, usize)> {
        let n = self.rows.len();
        let mut best = vec![(usize::MAX, usize::MAX, usize::MAX); n + 1];
        let mut prev = vec![0; n + 1];
        best[0] = (0, 0, 0);
        for i in 0..n {
            let mut reviewed = BTreeSet::new();
            let mut context = BTreeSet::new();
            let (mut body, mut extra) = (0usize, 0usize);
            for (j, row) in self.rows.iter().enumerate().skip(i) {
                body += row.chars + if j == i { 0 } else { SEP.len() };
                if j > i && body > limit {
                    break;
                }
                reviewed.insert(&row.id);
                if context.remove(&row.id) {
                    extra -= self.context[&row.id].chars + SEP.len();
                }
                for key in &row.deps {
                    if !reviewed.contains(key) && context.insert(key) {
                        extra += self.context[key].chars + SEP.len();
                    }
                }
                let size = body + extra;
                if j != i && size > limit {
                    continue;
                }
                let cost = (
                    best[i].0 + usize::from(size > limit),
                    best[i].1 + 1,
                    best[i].2 + size,
                );
                if cost < best[j + 1] {
                    best[j + 1] = cost;
                    prev[j + 1] = i;
                }
            }
        }
        let mut result = Vec::new();
        let mut stop = n;
        while stop > 0 {
            result.push((prev[stop], stop));
            stop = prev[stop];
        }
        result.reverse();
        result
    }

    fn build_groups(&self, limit: usize) -> Result<Vec<Group>> {
        let cuts = self.cuts(limit);
        let mut result = Vec::new();
        for (number, (a, b)) in cuts.iter().enumerate() {
            let group = &self.rows[*a..*b];
            let reviewed = group.iter().map(|r| &r.id).collect::<BTreeSet<_>>();
            let keys = group
                .iter()
                .flat_map(|r| &r.deps)
                .filter(|k| !reviewed.contains(*k))
                .collect::<BTreeSet<_>>();
            let cards = group
                .iter()
                .map(|r| r.text.as_str())
                .chain(keys.iter().map(|key| self.context[*key].text.as_str()))
                .collect::<Vec<_>>()
                .join(SEP);
            let mut manifest = json!({"route":self.route,"kind":self.role,"packet":number+1,"of":cuts.len(),"cards_sha256":digest(cards.as_bytes()),
                "cards":group.iter().map(|r|&r.entry).collect::<Vec<_>>(),"context":keys});
            let mut anchors = None;
            if self.role == "math" {
                manifest["lean_math"] = json!(true);
            } else {
                manifest["lean_source"] = json!(true);
                let mut text = self.shared.clone();
                for row in group {
                    let anchors = row.entry["anchor_versions"]
                        .as_object()
                        .context("missing anchors")?;
                    if anchors.is_empty() {
                        continue;
                    }
                    text.push_str(&format!("## {}\n\n", row.id));
                    for (key, value) in anchors {
                        text.push_str(&format!(
                            "- {key}: {} → {}\n",
                            value["stored"], value["current"]
                        ));
                    }
                }
                if !text.is_empty() {
                    manifest["anchors_sha256"] = json!(digest(text.as_bytes()));
                    anchors = Some(text);
                }
            }
            let mut readme = format!(
                "# {} review {}/{}\n\nReview only the {} REVIEW rows in cards.md. CONTEXT rows supply evidence. Keep these files immutable. Record findings separately, including any missing evidence. This packet carries no approval.\n",
                self.role, number + 1, cuts.len(), group.len()
            );
            if !self.shared.is_empty() {
                readme.push_str(
                    "\nRead the shared fields in anchors.md as part of every REVIEW row.\n",
                );
            }
            result.push(Group {
                cards,
                manifest,
                anchors,
                readme,
            });
        }
        Ok(result)
    }

    fn measure(&self, groups: &[Group], limit: usize, dispatch: usize) -> Result<Json> {
        let mut sizes = Vec::new();
        let mut counts = Vec::new();
        let mut total = 0;
        let mut keys = BTreeSet::new();
        let mut repeats = 0;
        let mut owners = BTreeMap::new();
        let mut links = BTreeMap::<(usize, &str), BTreeSet<&str>>::new();
        let pattern = Regex::new(r"\[\[([a-z0-9-]+)\]\]")?;
        for (n, group) in groups.iter().enumerate() {
            let size = group.cards.chars().count();
            total += size
                + group.readme.chars().count()
                + group.anchors.as_deref().map_or(0, |s| s.chars().count());
            sizes.push(size);
            counts.push(array(&group.manifest, "cards")?.len());
            let context = strings(array(&group.manifest, "context")?)?;
            for key in &context {
                if !keys.insert(*key) {
                    repeats += 1;
                }
                if self.context[*key].full {
                    owners.entry(*key).or_insert(n);
                    for hit in pattern.captures_iter(&self.context[*key].text) {
                        let id = hit.get(1).unwrap().as_str();
                        if !context.contains(&id) {
                            links.entry((n, id)).or_default().insert(*key);
                        }
                    }
                }
            }
        }
        let peers = links
            .into_iter()
            .filter_map(|((n, target), users)| {
                owners.get(target).map(|k| {
                    json!({"packet":n+1,"target":target,
            "other_packet":k+1,"cards_sha256":groups[*k].manifest["cards_sha256"],"used_by":users})
                })
            })
            .collect::<Vec<_>>();
        let largest = *sizes.iter().max().context("empty packet plan")?;
        Ok(
            json!({"limit":limit,"packets":groups.len(),"sizes":sizes,"counts":counts,"context_repeats":repeats,"markdown_chars":total,
            "fits":largest<=limit,"within_dispatch_limit":largest<=dispatch,"linked_contexts":peers}),
        )
    }
}

pub(in super::super) fn batches(root: &Path, book: &Book, args: &[String]) -> Result<bool> {
    let [cards, file, mode, role, flag, rest @ ..] = args else {
        bail!("{USAGE}")
    };
    ensure!(
        cards == "--cards-file"
            && mode == "--role"
            && matches!(role.as_str(), "math" | "source")
            && flag == "--limits",
        "{USAGE}"
    );
    let ids = targets(root, file)?;
    let input = Input::build(book, role, &ids)?;
    let n = rest.iter().take_while(|s| !s.starts_with("--")).count();
    let limits = rest[..n]
        .iter()
        .map(|s| s.parse::<usize>())
        .collect::<std::result::Result<BTreeSet<_>, _>>()?;
    let mut dispatch = 30000usize;
    let mut out = None;
    for pair in rest[n..].chunks(2) {
        let [key, value] = pair else { bail!("{USAGE}") };
        match key.as_str() {
            "--dispatch-limit" => dispatch = value.parse()?,
            "--out" => out = Some(new_dir(root, value, &[book.deck])?),
            _ => bail!("{USAGE}"),
        }
    }
    ensure!(
        !limits.is_empty() && !limits.contains(&0) && dispatch > 0,
        "expected positive limits"
    );
    let mut best = None;
    let mut trials = Vec::new();
    for limit in limits {
        let groups = input.build_groups(limit)?;
        let row = input.measure(&groups, limit, dispatch)?;
        let cost = (groups.len(), row["markdown_chars"].as_u64().unwrap(), limit);
        if row["fits"] == true
            && row["within_dispatch_limit"] == true
            && best.is_none_or(|old| cost < old)
        {
            best = Some(cost);
        }
        trials.push(row);
    }
    if let (Some(dir), Some((_, _, limit))) = (out, best) {
        let groups = input.build_groups(limit)?;
        fs::create_dir(&dir)?;
        for (i, group) in groups.iter().enumerate() {
            let part = dir.join(format!("packet-{:02}", i + 1));
            fs::create_dir(&part)?;
            for (name, body) in [("cards.md", &group.cards), ("README.md", &group.readme)] {
                emit(Some(&part.join(name)), body.as_bytes())?;
            }
            if let Some(body) = &group.anchors {
                emit(Some(&part.join("anchors.md")), body.as_bytes())?;
            }
            emit_json(Some(&part.join("manifest.json")), &group.manifest)?;
        }
    }
    write_json(
        &json!({"route":book.route.slug,"role":role,"cards":ids.len(),"trials":trials,"dispatch_limit":dispatch,"suggested_limit":best.map(|cost|cost.2)}),
    )?;
    Ok(best.is_some())
}
