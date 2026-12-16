//! A fresh, private draft from a checked reader. Verify the independent join
//! inventory and reader files. No inherited approval, editorial or PDF verdict.
use super::*;
use std::collections::VecDeque;
use walkdir::WalkDir;
mod maps;
mod origin;

fn compact(value: &Json) -> String {
    match value {
        Json::Object(map) => {
            let mut keys = map.keys().collect::<Vec<_>>();
            keys.sort();
            format!(
                "{{{}}}",
                keys.into_iter()
                    .map(|k| format!("{}:{}", json!(k), compact(&map[k])))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Json::Array(items) => format!(
            "[{}]",
            items.iter().map(compact).collect::<Vec<_>>().join(",")
        ),
        _ => value.to_string(),
    }
}
fn pin(value: &Json) -> String {
    digest(compact(value).as_bytes())
}

fn checked_subdir(dir: &Path, name: &str) -> Result<PathBuf> {
    let child = dir.join(name);
    ensure!(
        child.symlink_metadata()?.is_dir(),
        "missing or linked {name}"
    );
    Ok(child)
}

fn verify_bundle(root: &Path, bundle: &Path) -> Result<(Json, PathBuf)> {
    let join = json_file(&bundle.join("join.json"))?;
    let mut inputs = join.clone();
    inputs
        .as_object_mut()
        .context("expected join metadata")?
        .remove("sha256");
    ensure!(
        join["schema"] == 1 && join["sha256"] == pin(&inputs),
        "invalid join digest"
    );
    for file in ["math.txt", "source.txt", "text.txt"] {
        ensure!(
            digest(&bytes(&bundle.join(file))?) == join["lists"][file],
            "changed review list {file}"
        );
    }
    for (name, hash) in join["editions"]
        .as_object()
        .context("missing source pins")?
    {
        ensure!(
            digest(&bytes(&path(root, name)?)?) == *hash,
            "changed source edition"
        );
    }
    let deck = checked_subdir(bundle, "book")?;
    let mut inventory = BTreeMap::new();
    for entry in WalkDir::new(&deck).follow_links(false) {
        let entry = entry?;
        let file = entry.path();
        let rel = file.strip_prefix(&deck)?;
        if rel.starts_with(".index") {
            continue;
        }
        ensure!(
            !entry.file_type().is_symlink(),
            "linked input in joined book"
        );
        if entry.file_type().is_file()
            && matches!(
                file.extension().and_then(|s| s.to_str()),
                Some("md" | "yaml")
            )
        {
            inventory.insert(
                rel.to_str()
                    .context("invalid file name")?
                    .replace('\\', "/"),
                digest(&bytes(file)?),
            );
        }
    }
    ensure!(
        join["files"] == pin(&json!(inventory)),
        "changed joined book inventory"
    );
    Ok((join, deck))
}

fn check_parent(parent: &Path, expected: &str) -> Result<(Json, Json)> {
    let final_dir = checked_subdir(parent, "final")?;
    let checked = checked_subdir(parent, "checked")?;
    let reader = checked_subdir(&checked, "reader")?;
    let checks = json_file(&final_dir.join("checks.json"))?;
    let proof = json_file(&checked.join("proof.json"))?;
    ensure!(
        sha(expected)
            && checks["state"] == "checked"
            && proof["state"] == "checked"
            && proof["edition"] == expected
            && checks["sha256"] == expected,
        "expected pinned checked parent"
    );
    for file in ["index.html", "main.tex"] {
        ensure!(
            digest(&bytes(&final_dir.join(file))?) == checks["files"][file],
            "changed parent {file}"
        );
    }
    ensure!(
        proof["html_sha256"] == checks["files"]["index.html"]
            && digest(&bytes(&reader.join("index.html"))?) == proof["html_sha256"]
            && digest(&bytes(&reader.join("book.pdf"))?) == proof["pdf_sha256"],
        "changed reader"
    );
    let cfg = json_file(&parent.join("references.json"))?;
    ensure!(
        cfg.get("reading_plan").is_some() && cfg["step_references"]["rows"].is_object(),
        "missing references"
    );
    Ok((checks, cfg))
}

// Hash checks on separate files are insufficient if the original join still
// has unresolved findings, a stale dependency or a different reading order.
fn closed_material(book: &review::Book, order: &[String]) -> Result<()> {
    let mut scope = order.iter().map(String::as_str).collect::<BTreeSet<_>>();
    for (id, item) in &book.items {
        if item.kind() == "C2" {
            scope.insert(id);
        }
    }
    for id in scope.clone() {
        for source in list(&book.items[id].meta, "sources")? {
            let sid = string(source, "src")?;
            ensure!(
                book.items.get(sid).is_some_and(|c| c.kind() == "C1"),
                "missing C1 record {sid}"
            );
            scope.insert(sid);
        }
    }
    for id in &scope {
        let meta = &book.items[*id].meta;
        if !meta["anchors"].is_null() {
            for (target, stored) in meta["anchors"].as_object().context("invalid anchors")? {
                let actual = book.items.get(target).context("missing anchored target")?;
                ensure!(stored == &actual.fp[..8], "stale anchor {id} -> {target}");
            }
        }
    }
    for (id, item) in &book.items {
        if item.kind() == "D1" && item.meta["status"] == "open" {
            ensure!(
                !scope.contains(string(&item.meta, "target")?),
                "open finding {id}"
            );
        }
    }
    // A deferred or explicit proof can appear at a different position. The
    // order of the reader's main cards must still match the joined outline.
    let mut seen = BTreeSet::new();
    let main = book
        .route
        .sections
        .iter()
        .flat_map(|row| &row.cards)
        .filter(|id| book.items[*id].kind() != "A3" && seen.insert(*id));
    ensure!(
        main.eq(order.iter().filter(|id| book.items[*id].kind() != "A3")),
        "reading order differs from joined outline"
    );
    Ok(())
}

type Edges = BTreeMap<String, BTreeMap<String, String>>;
fn graph(book: &review::Book, order: &[String], refs: &Json) -> Result<Edges> {
    let mut edges = Edges::new();
    let link = Regex::new(r"\[\[([a-z0-9-]+)(?:\|[^\]\n]+)?\]\]")?;
    for id in order {
        let item = book.items.get(id).context("missing parent card")?;
        ensure!(
            matches!(
                item.kind(),
                "A1" | "A2" | "A3" | "A4" | "A5" | "A6" | "B1" | "B2" | "B3" | "B4" | "B5"
            ),
            "private card in reading plan"
        );
        if let Some(parent) = item.meta["proves"].as_str() {
            edges
                .entry(parent.to_owned())
                .or_default()
                .insert(id.clone(), "proof".into());
        }
        let deps = edges.entry(id.clone()).or_default();
        let mut add = |key: &str, reason: &str| {
            deps.entry(key.to_owned())
                .or_insert_with(|| reason.to_owned());
        };
        for field in [
            "requires",
            "references",
            "forward",
            "between",
            "answered_by",
            "conventions",
            "well_defined",
        ] {
            for dep in item.refs(field)? {
                add(dep, field);
            }
        }
        for field in ["proves", "illustrates", "target"] {
            if let Some(dep) = item.meta[field].as_str() {
                add(dep, field);
            }
        }
        if let Some(pins) = item.meta["anchors"].as_object() {
            for dep in pins.keys() {
                add(dep, "anchor");
            }
        }
        for relation in list(&item.meta, "relations")? {
            if relation["type"] != "variant" || relation["diff"].is_null() {
                add(string(relation, "to")?, "relation");
            }
        }
        for cap in link.captures_iter(&item.body) {
            add(&cap[1], "mention");
        }
        for (i, step) in list(&refs["step_references"]["rows"], id)?
            .iter()
            .enumerate()
        {
            for dep in strings(step.as_array().context("invalid step references")?)? {
                add(dep, &format!("step-{}", i + 1));
            }
        }
    }
    Ok(edges)
}

fn closure(edges: &Edges, seeds: BTreeSet<String>, limit: usize) -> Result<BTreeMap<String, Json>> {
    ensure!(!seeds.is_empty(), "empty selection");
    let mut queue = VecDeque::from_iter(seeds.iter().cloned());
    let mut why = seeds
        .into_iter()
        .map(|id| (id, json!({"reason":"selected"})))
        .collect::<BTreeMap<_, _>>();
    while let Some(id) = queue.pop_front() {
        ensure!(why.len() <= limit, "selection exceeds card limit");
        for (key, reason) in edges
            .get(&id)
            .with_context(|| format!("missing dependency {id}"))?
        {
            if !why.contains_key(key) {
                why.insert(key.clone(), json!({"from":id,"reason":reason}));
                queue.push_back(key.clone());
            }
        }
    }
    Ok(why)
}

fn select(
    spec: &Json,
    sections: &BTreeMap<&str, &Json>,
    book: &review::Book,
) -> Result<BTreeSet<String>> {
    let selection = &spec["select"];
    ensure!(
        selection.as_object().is_some_and(|m| m
            .keys()
            .all(|k| matches!(k.as_str(), "cards" | "sections" | "focus"))),
        "invalid selection"
    );
    for field in ["cards", "sections", "focus"] {
        let ids = strings(list(selection, field)?)?;
        ensure!(
            ids.iter().collect::<BTreeSet<_>>().len() == ids.len(),
            "duplicate {field} selection"
        );
    }
    let mut seeds = strings(list(selection, "cards")?)?
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    for (key, field) in [("sections", "placed"), ("focus", "focus")] {
        for id in strings(list(selection, key)?)? {
            seeds.extend(
                strings(array(sections.get(id).context("unknown section")?, field)?)?
                    .into_iter()
                    .map(str::to_owned),
            );
        }
    }
    ensure!(
        seeds
            .iter()
            .any(|k| book.items.get(k).is_some_and(|v| v.kind().starts_with('A'))),
        "select at least one fact"
    );
    Ok(seeds)
}

pub(super) fn run(root: &Path, parent: &str, args: &[String]) -> Result<bool> {
    let [a, bundle, b, expected, rest @ ..] = args else {
        bail!("{USAGE}")
    };
    ensure!(a == "--bundle" && b == "--expected", "{USAGE}");
    let mut layers = Vec::new();
    let mut rest = rest;
    while let [flag, checked, source, stamp, tail @ ..] = rest {
        if flag != "--origin" {
            break;
        }
        layers.push(origin::Layer::new(root, checked, source, stamp)?);
        rest = tail;
    }
    layers.push(origin::Layer::new(root, parent, bundle, expected)?);
    let mut protected = layers
        .iter()
        .flat_map(|l| [l.checked.clone(), l.bundle.clone()])
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    let mut selection: Option<Json> = None;
    let mut prior_order: Option<Vec<String>> = None;
    for (n, layer) in layers.iter().enumerate() {
        let expected = layer.expected;
        let bundle = &layer.bundle;
        ensure!(seen.insert(bundle), "repeated excerpt bundle");
        let (join, deck) = match selection.as_ref() {
            None => verify_bundle(root, bundle)?,
            Some(sel) => (
                json!({"name":sel["route"],"sha256":pin(sel)}),
                checked_subdir(bundle, "book")?,
            ),
        };
        let (checks, refs) = check_parent(&layer.checked, expected)?;
        let mut cfg = DeckConfig::read_in_workspace(&deck, root)?;
        let route = Route::load(root, &deck, &mut cfg, string(&join, "name")?)?;
        let book = review::Book::load(root, &deck, &route)?;
        let plan = array(&checks, "reading_plan")?;
        let mut order = Vec::new();
        let mut sections = BTreeMap::new();
        for row in plan {
            let id = string(row, "id")?;
            ensure!(sections.insert(id, row).is_none(), "duplicate section");
            let ids = strings(array(row, "placed")?)?;
            ensure!(
                strings(array(row, "focus")?)?
                    .iter()
                    .all(|id| ids.contains(id)),
                "unplaced focus item"
            );
            order.extend(ids.into_iter().map(str::to_owned));
        }
        let placed = order.iter().map(String::as_str).collect::<BTreeSet<_>>();
        ensure!(
            placed.len() == order.len() && book.placed()? == placed,
            "parent placement differs from joined cards"
        );
        closed_material(&book, &order)?;
        let edges = graph(&book, &order, &refs)?;
        // Early native drafts used a flat reference plan and file-only pins.
        // They may be inspected but cannot serve as links in an ancestry chain.
        let strict = layers.len() > 1
            || refs.get("inherited_maps").is_some()
            || checks.get("reader_cards").is_some()
            || !refs["reading_plan"].is_array()
            || rest.first().is_some_and(|r| r == "--verify-edition");
        let cards = if strict {
            origin::verify(&book, &order, &checks, &refs, expected, selection.as_ref())?
        } else {
            ensure!(
                refs["reading_plan"] == checks["reading_plan"],
                "changed reference plan"
            );
            origin::versions(&book, &order)?
        };
        let donors = maps::verify(root, &book, &join, &refs, &cards)?;
        protected.extend(donors.iter().map(|d| d.path.clone()));
        if let Some(prior) = prior_order.take() {
            ensure!(prior == order, "reordered excerpt");
        }
        if let Some(next) = layers.get(n + 1) {
            let child = origin::replay(
                next, &book, &join, expected, &order, &sections, &edges, &cards, &donors,
            )?;
            if let Some(hash) = child.get("references_sha256") {
                ensure!(*hash == pin(&refs), "changed source reference digest");
            }
            prior_order = Some(
                order
                    .iter()
                    .filter(|id| child["cards"].get(*id).is_some())
                    .cloned()
                    .collect(),
            );
            selection = Some(child);
            continue;
        }
        let rest = if rest.first().is_some_and(|r| r == "--verify-edition") {
            &rest[1..]
        } else {
            rest
        };
        return project(
            root,
            rest,
            &protected.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
            Verified {
                plan,
                sections,
                order,
                edges,
                book,
                donors,
                join,
                expected,
                refs,
                cards,
                strict,
                ancestors: n,
            },
        );
    }
    bail!("missing checked parent")
}

struct Verified<'a> {
    plan: &'a [Json],
    sections: BTreeMap<&'a str, &'a Json>,
    order: Vec<String>,
    edges: Edges,
    book: review::Book<'a>,
    donors: Vec<maps::Donor>,
    join: Json,
    expected: &'a str,
    refs: Json,
    cards: Json,
    strict: bool,
    ancestors: usize,
}

fn project(
    root: &Path,
    rest: &[String],
    protected: &[&Path],
    edition: Verified<'_>,
) -> Result<bool> {
    let Verified {
        plan,
        sections,
        order,
        edges,
        book,
        donors,
        join,
        expected,
        refs,
        cards,
        strict,
        ancestors: n,
    } = edition;
    let placed = order.iter().map(String::as_str).collect::<BTreeSet<_>>();
    if matches!(rest,[flag] if flag=="--catalog")
        || matches!(rest,[flag,opt] if flag=="--catalog"&&opt=="--exercise-costs")
    {
        let mut catalog = Vec::new();
        for row in plan {
            let mut entry = row.clone();
            for field in ["placed", "focus"] {
                let seeds = strings(array(row, field)?)?
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<BTreeSet<_>>();
                let count = if seeds.is_empty() {
                    0
                } else {
                    closure(&edges, seeds, order.len())?.len()
                };
                entry[format!("{field}_with_dependencies")] = json!(count);
            }
            if rest.len() == 2 {
                let mut costs = Vec::new();
                for key in strings(list(row, "exercises")?)? {
                    let alone = closure(&edges, BTreeSet::from([key.to_owned()]), order.len())?;
                    let mut seeds = strings(array(row, "focus")?)?
                        .into_iter()
                        .map(str::to_owned)
                        .collect::<BTreeSet<_>>();
                    seeds.insert(key.to_owned());
                    let combined = closure(&edges, seeds, order.len())?;
                    costs.push(
                        json!({"id":key,"standalone":alone.len(),"with_focus":combined.len()}),
                    );
                }
                entry["exercise_costs"] = json!(costs);
            }
            catalog.push(entry);
        }
        write_json(
            &json!({"parent":expected,"sections":catalog,"edition_verified":strict,"ancestors":n,"approval_granted":false}),
        )?;
        return Ok(true);
    }
    let [pick, value, options @ ..] = rest else {
        bail!("{USAGE}")
    };
    let mut args = options.iter();
    let mut limit = 250usize;
    let mut out = None;
    let mut focus = false;
    let mut exercises = BTreeSet::new();
    while let Some(key) = args.next() {
        match key.as_str() {
            "--focus-only" => focus = true,
            "--exercise" => {
                exercises.insert(args.next().context("missing exercise")?.clone());
            }
            "--out" => {
                out = Some(new_dir(
                    root,
                    args.next().context("missing output")?,
                    protected,
                )?)
            }
            "--max-cards" => limit = args.next().context("missing limit")?.parse()?,
            _ => bail!("{USAGE}"),
        }
    }
    let out = out.context("expected fresh --out directory")?;
    let spec = match pick.as_str() {
        "--section" => {
            let row = sections.get(value.as_str()).context("unknown section")?;
            let allowed = strings(list(row, "exercises")?)?;
            ensure!(
                exercises.is_empty()
                    || focus && exercises.iter().all(|e| allowed.contains(&e.as_str())),
                "exercise outside selected focus section"
            );
            let mut cards = strings(array(row, if focus { "focus" } else { "placed" })?)?;
            cards.extend(exercises.iter().map(String::as_str));
            json!({"name":"excerpt","select":{"cards":cards}})
        }
        "--plan" if !focus && exercises.is_empty() => json_file(&path(root, value)?)?,
        _ => bail!("{USAGE}"),
    };
    let slug = string(&spec, "name")?;
    ensure!(valid_id(slug), "unsafe route name");
    let seeds = select(&spec, &sections, &book)?;
    let chosen = closure(&edges, seeds, limit)?;
    ensure!(
        chosen.keys().all(|id| placed.contains(id.as_str())),
        "unplaced dependency"
    );
    let mut layout = Vec::new();
    let mut reading = Vec::new();
    let mut pins = BTreeMap::new();
    let mut files = BTreeMap::new();
    let mut sources = BTreeSet::new();
    let mut last = None;
    let mut boundaries = Vec::new();
    for row in plan {
        let ids = strings(array(row, "placed")?)?
            .into_iter()
            .filter(|id| chosen.contains_key(*id))
            .collect::<Vec<_>>();
        if ids.is_empty() {
            continue;
        }
        // Proofs already have explicit positions in this draft. Avoid a
        // second automatic proof insertion when an old reader loads it.
        let items = ids
            .iter()
            .map(|id| {
                if book.proof.contains_key(*id) {
                    json!({"card":id,"proof":"omit"})
                } else {
                    json!(id)
                }
            })
            .collect::<Vec<_>>();
        layout.push(json!({"id":row["id"],"title":row["title"],"items":items}));
        let mut section = row.clone();
        for field in ["placed", "focus", "exercises"] {
            if let Some(values) = section[field].as_array_mut() {
                values.retain(|v| v.as_str().is_some_and(|id| chosen.contains_key(id)));
            }
        }
        reading.push(section);
    }
    for (index, id) in order
        .iter()
        .enumerate()
        .filter(|(_, id)| chosen.contains_key(*id))
    {
        ensure!(valid_id(id), "unsafe card name");
        if let Some((prev, key)) = last {
            if prev + 1 != index {
                boundaries.push([key, id]);
            }
        }
        last = Some((index, id));
        let card = &book.items[id];
        let mut meta = card.meta.clone();
        let fields = meta.as_object_mut().context("missing metadata")?;
        for key in ["status", "reviews", "owner_route", "searched"] {
            fields.remove(key);
        }
        if let Some(rows) = fields.get_mut("relations").and_then(Json::as_array_mut) {
            rows.retain(|row| {
                row["to"]
                    .as_str()
                    .is_some_and(|key| chosen.contains_key(key))
            });
        }
        if card.kind().starts_with('A') {
            meta["status"] = json!("drafted");
        }
        for source in list(&meta, "sources")? {
            sources.insert(string(source, "src")?.to_owned());
        }
        let body = crate::markdown::card_sections(&card.body)
            .filter(|(key, _)| {
                review::section_key(card.kind(), key).is_some_and(|k| k != "pattern")
            })
            .map(|(key, text)| format!("## {key}\n{}", text.trim_end()))
            .collect::<Vec<_>>()
            .join("\n\n");
        ensure!(!body.trim().is_empty(), "no excerpt text in {id}");
        // Preserve ordered nested YAML mappings. Their field order is part
        // of the historical public Markdown digest.
        let mut header = serde_yaml::to_value(&meta)?;
        for field in ["index", "formula_index", "source_attribution"] {
            if let Some(original) = book.route.metadata[id].get(field) {
                header[field] = original.clone();
            }
        }
        let text = format!("---\n{}---\n{body}\n", serde_yaml::to_string(&header)?);
        pins.insert(id, digest(text.as_bytes()));
        let dir = if card.kind().starts_with('A') {
            "pool/excerpt".to_string()
        } else {
            format!("route/{slug}/card")
        };
        files.insert(format!("book/{dir}/{id}.md"), text);
    }
    let mappings = maps::project(&book, &donors, &chosen, |key, meta, body| {
        for row in list(meta, "sources")? {
            sources.insert(string(row, "src")?.to_owned());
        }
        let body = crate::markdown::card_sections(body)
            .filter(|(name, _)| review::section_key("C2", name).is_some())
            .map(|(name, text)| format!("## {name}\n{text}"))
            .collect::<Vec<_>>()
            .join("\n");
        files.insert(
            format!("book/route/{slug}/map/{key}.md"),
            format!("---\n{}---\n{body}", serde_yaml::to_string(meta)?),
        );
        Ok(())
    })?;
    for source in &sources {
        ensure!(valid_id(source), "unsafe source name");
        let source_card = book
            .items
            .get(source)
            .filter(|s| s.kind() == "C1")
            .context("missing C1 source")?;
        let mut meta = source_card.meta.clone();
        meta.as_object_mut()
            .unwrap()
            .retain(|k, _| matches!(k.as_str(), "id" | "kind" | "title" | "edition" | "sha256"));
        let body = crate::markdown::card_sections(&source_card.body)
            .filter(|(name, _)| review::section_key("C1", name).is_some())
            .map(|(name, text)| format!("## {name}\n{text}"))
            .collect::<Vec<_>>()
            .join("\n");
        files.insert(
            format!("book/src/{source}.md"),
            format!("---\n{}---\n{body}", serde_yaml::to_string(&meta)?),
        );
    }
    let mut rows = refs["step_references"]["rows"].clone();
    rows.as_object_mut()
        .unwrap()
        .retain(|key, _| chosen.contains_key(key));
    let mut works = refs["works"].clone();
    if let Some(records) = works.as_object_mut() {
        records.retain(|id, _| sources.contains(id));
    }
    let mut manifest = json!({"schema":1,"state":"draft","parent":expected,"bundle":join["sha256"],"route":slug,"selection":chosen,
        "boundaries":boundaries,"mappings":mappings,"file_sha256":pins,"approval_granted":false,"references_sha256":pin(&refs),
        "historical_public_digest_rebuilt":true,"edition_verified":strict,"ancestors":n});
    let mut new_refs = json!({"reading_plan":reading,"step_references":{"rows":rows},"works":works,"state":"draft"});
    files.insert(
        format!("book/route/{slug}/route.yaml"),
        serde_yaml::to_string(&json!({"title":slug,"sections":layout}))?,
    );
    if let Some(all_pins) = refs["step_references"]["pins"].as_object() {
        let mut pins = json!({});
        for (id, digest) in all_pins {
            if chosen.contains_key(id) {
                ensure!(cards[id] == *digest, "stale step pin {id}");
                pins[id] = digest.clone();
            }
        }
        new_refs["step_references"]["pins"] = pins;
    }
    let temp = tempfile::tempdir_in(out.parent().context("missing output parent")?)?;
    let stage = temp.path();

    for (name, body) in files {
        let target = stage.join(name);
        fs::create_dir_all(target.parent().unwrap())?;
        emit(Some(&target), body.as_bytes())?;
    }
    let deck = stage.join("book");
    let mut cfg = DeckConfig::read_in_workspace(&deck, root)?;
    let route = Route::load(root, &deck, &mut cfg, slug)?;
    let projected = review::Book::load(root, &deck, &route)?;
    let kept = order
        .iter()
        .filter(|id| chosen.contains_key(*id))
        .cloned()
        .collect::<Vec<_>>();
    closed_material(&projected, &kept)?;
    let versions = origin::versions(&projected, &kept)?;
    ensure!(
        kept.iter().all(|id| versions[id] == cards[id]),
        "projection changed public text"
    );
    let (material, _) = origin::material(&projected, &kept)?;
    manifest["cards"] = versions;
    manifest["material"] = json!(material);
    manifest["spec"] = json!(pin(&spec));
    manifest["layout"] = json!(pin(&new_refs));
    let mut pairs = String::new();
    let mut ids = String::new();
    for id in &kept {
        pairs.push_str(&format!("{} {}\n", id, string(&manifest["cards"], id)?));
        ids.push_str(&format!("{id}\n"));
    }
    emit(Some(&stage.join("pairs.txt")), pairs.as_bytes())?;
    emit(Some(&stage.join("cards.txt")), ids.as_bytes())?;
    for (name, data) in [
        ("plan.json", &spec),
        ("references.json", &new_refs),
        ("selection.json", &manifest),
    ] {
        emit_json(Some(&stage.join(name)), data)?;
    }
    fs::create_dir(&out)?;
    for name in [
        "book",
        "cards.txt",
        "pairs.txt",
        "plan.json",
        "references.json",
        "selection.json",
    ] {
        fs::rename(stage.join(name), out.join(name))?;
    }
    write_json(
        &json!({"ancestors":n,"edition_verified":strict,"approval_granted":false,"route":slug,"total":chosen.len(),"new_boundaries":boundaries.len(),"checked_parent":expected,"state":"draft"}),
    )?;
    Ok(true)
}
