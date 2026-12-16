//! Local reader checks. A proposed lesson or a browsing copy carries no review credit.
use super::*;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value as Json;
use std::sync::LazyLock;

type Edges = BTreeMap<String, BTreeSet<String>>;
type Links = BTreeMap<String, Edges>;

#[derive(Serialize, Deserialize)]
struct Manifest {
    schema: u32,
    deck: PathBuf,
    route: Option<String>,
    sections: Vec<Placement>,
    cards: BTreeMap<String, String>,
}

#[derive(Serialize, Deserialize)]
struct Placement {
    key: String,
    title: String,
    cards: Vec<String>,
}

impl Manifest {
    fn digest(&self) -> Result<String> {
        Ok(pool::digest(&serde_json::to_vec(self)?))
    }

    fn positions(&self) -> BTreeMap<&str, Vec<(&str, usize)>> {
        let mut result: BTreeMap<&str, Vec<_>> = BTreeMap::new();
        for section in &self.sections {
            for (index, id) in section.cards.iter().enumerate() {
                result
                    .entry(id)
                    .or_default()
                    .push((section.key.as_str(), index));
            }
        }
        result
    }
}

fn read_json(workspace: &Path, name: &str) -> Result<Json> {
    let path = workspace_paths::resolve(workspace, workspace, Path::new(name))?;
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn compare(prior: Json, current: &Manifest) -> Result<Json> {
    let previous: Manifest = serde_json::from_value(prior["manifest"].clone())?;
    ensure!(
        previous.schema == 1 && prior["sha256"] == previous.digest()? && prior["ok"] == true,
        "invalid or incomplete prior preflight"
    );
    let old = previous.positions();
    let new = current.positions();
    let (mut added, mut changed, mut moved) = (vec![], vec![], vec![]);
    for (id, hash) in &current.cards {
        if let Some(prior_hash) = previous.cards.get(id) {
            if hash != prior_hash {
                changed.push(id);
            }
            if old.get(id.as_str()) != new.get(id.as_str()) {
                moved.push(id);
            }
        } else {
            added.push(id);
        }
    }
    let removed: Vec<_> = previous
        .cards
        .keys()
        .filter(|id| !current.cards.contains_key(*id))
        .collect();
    Ok(
        json!({"prior": prior["sha256"], "sha256": current.digest()?,
        "added": added, "removed": removed, "changed": changed, "moved": moved,
        "sections_changed": serde_json::to_value(&previous.sections)? != serde_json::to_value(&current.sections)?}),
    )
}

fn canonical(route: Option<&legacy::Route>, id: &str) -> String {
    route.map_or(id, |r| r.canonical(id)).to_owned()
}

static REFERENCES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[\[([^\]|\n]+)(?:\|[^\]\n]+)?\]\]|\[by:\s*([^\]\n]+)\]|\\(?:Cref|cref|ref|eqref)\*?\s*\{(card:[^}]+)\}").unwrap()
});

fn neighbours(card: &Card, route: Option<&legacy::Route>, parts: &[ExcerptPart]) -> Result<Edges> {
    let mut edges = Edges::new();
    let mut add = |id: &str, rel: &str| {
        edges
            .entry(canonical(route, id.trim()))
            .or_default()
            .insert(rel.to_owned());
    };
    for link in &card.links {
        if crate::FOLLOW_RELS.contains(&link.rel.as_str()) {
            add(&link.to, &link.rel);
        }
    }
    // Scan just the displayed parts, never [[references]] in private notes.
    for part in parts {
        for cap in REFERENCES.captures_iter(&crate::strip_code(&part.text)) {
            if let Some(id) = cap.get(1) {
                if !id.as_str().starts_with("file:") {
                    add(id.as_str(), "mention");
                }
            } else if let Some(by) = cap.get(2) {
                for id in by.as_str().split(',') {
                    add(id, "by");
                }
            } else {
                for id in cap[3]
                    .split(',')
                    .filter_map(|s| s.trim().strip_prefix("card:"))
                {
                    add(id, "ref");
                }
            }
        }
    }
    if let Some(meta) = route.and_then(|r| r.metadata.get(&card.id)) {
        for field in [
            "references",
            "forward",
            "between",
            "answered_by",
            "conventions",
            "well_defined",
            "anchors",
            "relations",
        ] {
            if meta[field].is_null() {
                continue;
            }
            for item in meta[field]
                .as_sequence()
                .with_context(|| format!("{}: invalid {field}", card.id))?
            {
                if field == "relations" {
                    if item["type"] == "variant" && !item["diff"].is_null() {
                        continue;
                    }
                    add(
                        item["to"].as_str().context("missing relation target")?,
                        "relation",
                    );
                } else {
                    add(item.as_str().context("invalid book reference")?, field);
                }
            }
        }
        for field in ["proves", "illustrates", "target"] {
            if !meta[field].is_null() {
                add(meta[field].as_str().context("invalid book target")?, field);
            }
        }
    }
    Ok(edges)
}

// Only prerequisites constrain the schedule. A claim selects its proofs, but
// a proof goes after the claim. Citations and previews may point both ways.
fn ordered(
    ids: &BTreeSet<String>,
    rank: &BTreeMap<String, usize>,
    links: &Links,
) -> Result<Vec<String>> {
    let mut waiting = BTreeMap::new();
    let mut dependents: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
    let mut ready = BTreeSet::new();
    for id in ids {
        let mut count = 0usize;
        for (dep, kinds) in &links[id] {
            if ids.contains(dep)
                && kinds
                    .iter()
                    .any(|k| k == "proves" || crate::FOLLOW_RELS.contains(&k.as_str()))
            {
                count += 1;
                dependents.entry(dep).or_default().push(id);
            }
        }
        if count == 0 {
            ready.insert((rank[id], id));
        }
        waiting.insert(id, count);
    }
    let mut result = Vec::new();
    while let Some((_, id)) = ready.pop_first() {
        result.push(id.clone());
        for other in dependents.remove(id.as_str()).unwrap_or_default() {
            let pending = waiting.get_mut(other).unwrap();
            *pending -= 1;
            if *pending == 0 {
                ready.insert((rank[other], other));
            }
        }
    }
    if result.len() != ids.len() {
        let blocked: Vec<_> = waiting
            .into_iter()
            .filter(|(_, n)| *n > 0)
            .map(|(id, _)| id)
            .collect();
        bail!("cyclic prerequisites block {blocked:?}");
    }
    Ok(result)
}

struct Reader<'a> {
    graph: &'a Graph,
    route: Option<&'a legacy::Route>,
    rank: BTreeMap<String, usize>,
    links: Links,
    manifest: Manifest,
    findings: BTreeMap<String, Vec<String>>,
}

impl<'a> Reader<'a> {
    fn inspect(
        deck: &Path,
        route: Option<&'a legacy::Route>,
        graph: &'a Graph,
        sections: &[course::BookSection],
    ) -> Result<Self> {
        let mut rank = BTreeMap::new();
        for id in sections.iter().flat_map(|s| &s.cards) {
            let n = rank.len();
            rank.entry(id.clone()).or_insert(n);
        }
        ensure!(!rank.is_empty(), "empty reader");
        let mut links = Links::new();
        let mut cards = BTreeMap::new();
        let mut proofs = Vec::new();
        let mut findings: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for id in rank.keys() {
            let Some(card) = graph.cards.get(id) else {
                findings
                    .entry(id.clone())
                    .or_default()
                    .push("missing card".into());
                continue;
            };
            let parts = excerpt_parts(card, deck);
            if parts.is_empty() || parts.iter().all(|p| p.text.trim().is_empty()) {
                findings
                    .entry(id.clone())
                    .or_default()
                    .push("empty reading text".into());
            }
            let neighbours = neighbours(card, route, &parts)?;
            for (target, reasons) in &neighbours {
                if !rank.contains_key(target) {
                    findings
                        .entry(id.clone())
                        .or_default()
                        .push(format!("unplaced {target} ({reasons:?})"));
                }
                if reasons.contains("proves") {
                    proofs.push((target.clone(), id.clone()));
                }
            }
            if card.kind == "A3" && !neighbours.values().any(|rs| rs.contains("proves")) {
                findings
                    .entry(id.clone())
                    .or_default()
                    .push("missing proves target".into());
            }
            let hashes: Vec<_> = parts.iter().map(|p| (p.part, &p.sha256)).collect();
            let fields = route.and_then(|r| r.metadata.get(id));
            let data = serde_json::to_vec(&(
                &card.kind,
                &card.title,
                &card.source,
                &card.source_sha256,
                fields.map(|f| (&f["sources"], &f["owner"])),
                hashes,
                &neighbours,
            ))?;
            cards.insert(id.clone(), pool::digest(&data));
            links.insert(id.clone(), neighbours);
        }
        for (claim, proof) in proofs {
            if let Some(targets) = links.get_mut(&claim) {
                targets.entry(proof).or_default().insert("proof".into());
            }
        }
        for (id, targets) in &links {
            let card = &graph.cards[id];
            if card.kind == "A2"
                && card
                    .proof
                    .as_ref()
                    .is_none_or(|proof| proof.text.trim().is_empty())
                && !targets.values().any(|rs| rs.contains("proof"))
            {
                findings
                    .entry(id.clone())
                    .or_default()
                    .push("no proof in reader".into());
            }
        }
        let manifest = Manifest {
            schema: 1,
            deck: deck.into(),
            route: route.map(|r| r.slug.clone()),
            sections: sections
                .iter()
                .map(|s| Placement {
                    key: s.key.clone(),
                    title: s.title.clone(),
                    cards: s.cards.clone(),
                })
                .collect(),
            cards,
        };
        Ok(Self {
            graph,
            route,
            rank,
            links,
            manifest,
            findings,
        })
    }

    fn expand(&self, seeds: &[String], focused: bool) -> Result<BTreeSet<String>> {
        let mut selected: BTreeSet<_> = seeds.iter().cloned().collect();
        let mut queue = seeds.to_vec();
        while let Some(id) = queue.pop() {
            if let Some(errors) = self.findings.get(&id) {
                bail!("{id}: {errors:?}");
            }
            let neighbours = self
                .links
                .get(&id)
                .with_context(|| format!("unplaced card {id}"))?;
            for (target, reasons) in neighbours {
                if focused {
                    let source = self.graph.cards[&id].kind.as_str();
                    let kind = self.graph.cards[target].kind.as_str();
                    let keep = matches!(
                        kind,
                        "A2" | "A3"
                            | "A5"
                            | "theorem"
                            | "lemma"
                            | "proposition"
                            | "proof"
                            | "exercise"
                    ) || reasons.contains("proof")
                        || reasons.contains("proves")
                        || (matches!(source, "A3" | "A5" | "proof" | "exercise")
                            && matches!(kind, "A4" | "example"));
                    if !keep {
                        continue;
                    }
                }
                if selected.insert(target.clone()) {
                    queue.push(target.clone());
                }
            }
        }
        Ok(selected)
    }

    fn lesson(&self, workspace: &Path, args: &[String]) -> Result<Json> {
        let (mut goals, mut extra, mut decisions, mut verify) = (vec![], vec![], None, None);
        let mut seen = BTreeSet::new();
        for pair in args.chunks(2) {
            let [flag, value] = pair else {
                bail!("{USAGE}")
            };
            match flag.as_str() {
                "--goal" | "--include" => {
                    let id = canonical(self.route, value);
                    ensure!(
                        self.rank.contains_key(&id) && seen.insert(id.clone()),
                        "unplaced or repeated card {value}"
                    );
                    if flag == "--goal" {
                        goals.push(id);
                    } else {
                        extra.push(id);
                    }
                }
                "--decisions" if decisions.is_none() => {
                    decisions = Some(read_json(workspace, value)?)
                }
                "--verify" if verify.is_none() => verify = Some(read_json(workspace, value)?),
                _ => bail!("{USAGE}"),
            }
        }
        ensure!(!goals.is_empty(), "choose at least one --goal");
        let complete = self.expand(&goals, false)?;
        for id in &goals {
            ensure!(
                !matches!(
                    self.graph.cards[id].kind.as_str(),
                    "A3" | "proof" | "B1" | "B2" | "B3" | "B4" | "B5"
                ),
                "choose a result, example, exercise, definition or convention"
            );
        }
        ensure!(
            extra.iter().all(|id| complete.contains(id)),
            "unrelated support"
        );
        let order = ordered(&complete, &self.rank, &self.links)?;
        let seeds = [goals.as_slice(), extra.as_slice()].concat();
        let core = self.expand(&seeds, true)?;
        let mut boundary = Links::new();
        let mut titles = BTreeMap::new();
        for id in &core {
            titles.insert(id, &self.graph.cards[id].title);
            for (target, reasons) in &self.links[id] {
                if !core.contains(target) {
                    boundary
                        .entry(target.clone())
                        .or_default()
                        .insert(id.clone(), reasons.clone());
                    titles.insert(target, &self.graph.cards[target].title);
                }
            }
        }
        let sections: Vec<_> = self
            .manifest
            .sections
            .iter()
            .filter(|s| s.cards.iter().any(|id| core.contains(id)))
            .map(|s| &s.key)
            .collect();
        let focused: Vec<_> = order.iter().filter(|id| core.contains(*id)).collect();
        let mut plan = json!({"status":"candidate", "parent": self.manifest.digest()?, "goals": goals,
            "include": extra, "exhaustive": complete.len(), "order": order, "core": focused,
            "boundary": boundary, "titles": titles, "sections": sections});
        if let Some(choices) = decisions {
            validate_decisions(&choices, &boundary)?;
            plan["decisions"] = choices;
            plan["status"] = "plan-only".into();
        }
        if let Some(prior) = verify {
            ensure!(
                plan["status"] == "plan-only",
                "verification requires --decisions"
            );
            ensure!(prior == plan, "lesson changed, review again");
        }
        Ok(plan)
    }
}

fn validate_decisions(choices: &Json, boundary: &Links) -> Result<()> {
    let words = |text: &Json| {
        text.as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.trim() == s)
    };
    ensure!(
        words(&choices["outcome"]) && choices.as_object().is_some_and(|obj| obj.len() == 3),
        "state the lesson outcome and level"
    );
    let bridges = choices["bridges"].as_object().context("missing bridges")?;
    ensure!(
        bridges.len() == boundary.len() && bridges.keys().all(|id| boundary.contains_key(id)),
        "explain exactly the omitted prerequisites"
    );
    let mut assumed = false;
    for (id, bridge) in bridges {
        ensure!(
            bridge.as_object().is_some_and(|obj| obj.len() == 3)
                && words(&bridge["text"])
                && words(&bridge["check"]),
            "{id}: explain the bridge and give a check"
        );
        match bridge["mode"].as_str() {
            Some("teach" | "given") => (),
            Some("assume") => assumed = true,
            _ => bail!("{id}: choose teach, given or assume"),
        }
    }
    ensure!(
        choices["level"] == if assumed { "assumed" } else { "standalone" },
        "identify assumed material explicitly"
    );
    Ok(())
}

pub(super) fn run(
    workspace: &Path,
    deck: &Path,
    cfg: &DeckConfig,
    mut route: Option<legacy::Route>,
    command: &str,
    args: &[String],
) -> Result<bool> {
    let (args, output) = match args {
        [options @ .., flag, _] if flag == "--out" => {
            (options, output_path(workspace, &args[options.len()..])?)
        }
        _ => (args, None),
    };
    let (sections, graph) = match &mut route {
        Some(r) => (
            std::mem::take(&mut r.sections),
            std::mem::take(&mut r.graph),
        ),
        None => (
            layout(workspace, deck, cfg)?.1,
            load_cards(workspace, deck, cfg)?,
        ),
    };
    let reader = Reader::inspect(
        deck.strip_prefix(workspace)?,
        route.as_ref(),
        &graph,
        &sections,
    )?;
    if command == "plan-lesson" {
        emit_json(output.as_deref(), &reader.lesson(workspace, args)?)?;
        return Ok(true);
    }
    let mut findings = reader.findings.clone();
    if findings.is_empty() {
        if let Err(error) = ordered(
            &reader.rank.keys().cloned().collect(),
            &reader.rank,
            &reader.links,
        ) {
            findings
                .entry("reader".into())
                .or_default()
                .push(error.to_string());
        }
    }
    let ok = findings.is_empty();
    let report = json!({"ok":ok, "findings":findings, "manifest": reader.manifest, "sha256":reader.manifest.digest()?});
    match (command, args) {
        ("preflight", []) => emit_json(output.as_deref(), &report)?,
        ("reader-progress", options) => {
            ensure!(ok, "run preflight to resolve reader findings");
            let active = route.as_ref().context("reader-progress requires --route")?;
            let coverage = progress::measure(
                workspace,
                active,
                &graph,
                reader.rank.keys().cloned(),
                &reader.manifest.digest()?,
                options,
            )?;
            emit_json(output.as_deref(), &coverage)?;
        }
        ("compare-readers", [flag, name]) if flag == "--prior" => {
            ensure!(ok, "run preflight to resolve current reader findings");
            emit_json(
                output.as_deref(),
                &compare(read_json(workspace, name)?, &reader.manifest)?,
            )?;
        }
        ("split-reader", []) => {
            ensure!(ok, "run preflight to resolve reader findings");
            let out = output.context("split-reader requires --out DIR")?;
            let main = reading_sync::manuscript_main(workspace, deck, cfg)?;
            let source_root = main.as_deref().and_then(Path::parent).unwrap_or(deck);
            let mut files = vec![];
            // Publish the manifest last. Only numeric filenames are derived here,
            // never paths supplied by section metadata or a previous manifest.
            fs::create_dir(&out)?;
            for (n, section) in sections.iter().enumerate() {
                let file = format!("section-{:04}.json", n + 1);
                let excerpt = export_cards(
                    workspace,
                    deck,
                    source_root,
                    &graph,
                    route.as_ref(),
                    Some(section.clone()),
                    &section.cards,
                )?;
                let mut bytes = serde_json::to_vec_pretty(&excerpt)?;
                bytes.push(b'\n');
                emit(Some(&out.join(&file)), &bytes)?;
                files.push(json!({"file":file,"key": section.key,"sha256":pool::digest(&bytes)}));
            }
            let mut manifest = report;
            manifest["files"] = files.into();
            emit_json(Some(&out.join("manifest.json")), &manifest)?;
            write_json(&json!({"sections":sections.len(),"sha256":manifest["sha256"]}))?;
        }
        _ => bail!("{USAGE}"),
    }
    Ok(ok)
}
