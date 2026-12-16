//! Reconstruct the checked edition from the joined route and every selected
//! descendant. A caller supplies each root and edition pin independently.
use super::*;

pub(super) struct Layer<'a> {
    pub checked: PathBuf,
    pub bundle: PathBuf,
    pub expected: &'a str,
}

impl<'a> Layer<'a> {
    pub fn new(root: &Path, checked: &str, bundle: &str, expected: &'a str) -> Result<Self> {
        ensure!(sha(expected), "invalid edition digest");
        Ok(Self {
            checked: folder(root, checked)?,
            bundle: folder(root, bundle)?,
            expected,
        })
    }
}

pub(super) fn source_version(card: &review::Item) -> Result<String> {
    let mut meta = card.meta.clone();
    let fields = meta.as_object_mut().context("invalid joined metadata")?;
    fields.remove("status");
    fields.remove("reviews");
    Ok(pin(&json!([meta, card.body])))
}

// One already-joined route, with its prerequisite cards materialized locally.
// The old checked edition hashes the normalized route, sequence, assembly
// report, and every source version, even for cards omitted from the reader.
pub(super) fn material(
    book: &review::Book,
    order: &[String],
) -> Result<(String, Vec<Vec<String>>)> {
    let slug = &book.route.slug;
    let layout = serde_json::to_value(&book.route.layout)?;
    ensure!(
        list(&layout, "includes")?.is_empty() && list(&layout, "appendix")?.is_empty(),
        "expected a joined main route"
    );
    let title = layout["title"].as_str().unwrap_or(slug);
    let mut sections = Vec::new();
    let mut seq = Vec::new();
    let mut groups = Vec::new();
    let mut hierarchical = false;
    for (number, part) in array(&layout, "sections")?.iter().enumerate() {
        let mut items = Vec::new();
        let mut ids = Vec::new();
        let mut push = |id: &str, role: &str| {
            ids.push(id.to_owned());
            seq.push(json!({"id":id,"section":number,"role":role}));
        };
        for raw in array(part, "items")? {
            let row = if raw.is_string() {
                json!({"card":raw})
            } else {
                raw.clone()
            };
            if let Some(id) = row["proof_of"].as_str() {
                push(
                    book.proof.get(id).context("missing deferred proof")?,
                    "proof",
                );
            } else {
                let id = string(&row, "card")?;
                push(id, "item");
                let card = book.items.get(id).context("unknown joined item")?;
                if matches!(card.kind(), "A1" | "A2" | "A5") {
                    match row["proof"].as_str().unwrap_or("owner") {
                        "omit" | "later" => (),
                        "owner" => {
                            if let Some(p) = book.proof.get(id) {
                                push(p, "proof")
                            }
                        }
                        "appendix" => bail!("unexpected proof appendix"),
                        other => push(other, "proof"),
                    }
                }
            }
            items.push(row);
        }
        let chapter = if let Some(id) = part["chapter"].as_str() {
            hierarchical = true;
            let heading = &layout["chapters"][id];
            json!({"id":id,"title":string(heading,"title")?,"appendix":heading["appendix"].as_bool().unwrap_or(false)})
        } else {
            Json::Null
        };
        let units = if !list(part, "work_units")?.is_empty() {
            part["work_units"].clone()
        } else if !part["work_unit"].is_null() {
            json!([part["work_unit"]])
        } else {
            json!([])
        };
        sections.push(json!({"title":part["title"].as_str().unwrap_or(""),"items":items,"id":part["id"],
            "chapter":chapter,"origin":[slug,title],"work_units":units,"preface":part["preface"].as_bool().unwrap_or(false)}));
        groups.push(ids);
    }
    ensure!(
        groups.iter().flatten().eq(order.iter()),
        "checked proof placement differs from joined sequence"
    );
    let mut route =
        json!({"slug":slug,"title":title,"sections":sections,"appendix":[],"strict_borrows":true});
    if hierarchical {
        route["hierarchical"] = json!(true);
    }
    if layout["reader_layout"] == "continuous" {
        route["continuous_reader"] = json!(true);
    }
    if layout["typed_navigation"] == true {
        route["typed_navigation"] = json!(true);
    }
    let detail = json!({"local":order.len(),"inserted":0,"roots":{},"links":{},"supplements":[]});
    let mut scope = order.iter().map(String::as_str).collect::<BTreeSet<_>>();
    for (id, card) in &book.items {
        if card.kind() == "C2" {
            scope.insert(id);
        }
    }
    for id in scope.clone() {
        for row in list(&book.items[id].meta, "sources")? {
            scope.insert(string(row, "src")?);
        }
    }
    let mut versions = BTreeMap::new();
    for id in scope {
        let card = book.items.get(id).context("missing joined source")?;
        versions.insert(id, source_version(card)?);
    }
    Ok((pin(&json!([route, seq, detail, versions])), groups))
}

pub(super) fn versions(book: &review::Book, order: &[String]) -> Result<Json> {
    let mut versions = json!({});
    for id in order {
        versions[id] = json!(public::version(book, id)?);
    }
    Ok(versions)
}

fn check_plan(
    book: &review::Book,
    groups: &[Vec<String>],
    refs: &Json,
    plan: &[Json],
) -> Result<()> {
    let cfg = &refs["reading_plan"];
    if let Some(rows) = cfg.as_array() {
        ensure!(rows == plan, "changed reference plan");
        return Ok(());
    }
    let layout = serde_json::to_value(&book.route.layout)?;
    let mut parts = array(&layout, "sections")?.iter().zip(groups);
    let mut placed = plan.iter();
    for chapter in array(cfg, "chapters")? {
        for section in array(chapter, "sections")? {
            let row = placed.next().context("missing checked section")?;
            for key in ["id", "title", "focus", "question", "outcome"] {
                ensure!(row[key] == section[key], "changed checked section {key}");
            }
            let mut ids = Vec::new();
            let mut from = Vec::new();
            for part in array(section, "parts")? {
                for expected in strings(array(part, "from")?)? {
                    let (input, cards) = parts.next().context("missing joined section")?;
                    ensure!(input["id"] == expected, "changed source section");
                    from.push(expected);
                    ids.extend(cards);
                }
            }
            let exercises = ids
                .iter()
                .filter(|id| book.items[id.as_str()].kind() == "A5")
                .collect::<Vec<_>>();
            ensure!(
                row["source_sections"] == json!(from)
                    && row["placed"] == json!(ids)
                    && row["exercises"] == json!(exercises),
                "changed checked placements"
            );
        }
    }
    ensure!(
        placed.next().is_none() && parts.next().is_none(),
        "extra checked or input sections"
    );
    Ok(())
}

pub(super) fn verify(
    book: &review::Book,
    order: &[String],
    checks: &Json,
    refs: &Json,
    expected: &str,
    selection: Option<&Json>,
) -> Result<Json> {
    let (material, groups) = material(book, order)?;
    let cards = versions(book, order)?;
    if let Some(sel) = selection {
        ensure!(
            sel["material"] == material && sel["cards"] == cards,
            "changed selected material or public cards"
        );
        if let Some(pins) = sel.get("file_sha256") {
            let current = order
                .iter()
                .map(|id| (id, &book.items[id].file_sha256))
                .collect::<BTreeMap<_, _>>();
            ensure!(pins == &json!(current), "changed excerpt files");
        }
    }
    ensure!(
        pin(&json!([material, checks["files"], cards, refs])) == expected,
        "edition digest differs from checked inputs"
    );
    check_plan(book, &groups, refs, array(checks, "reading_plan")?)?;
    if let Some(count) = checks.get("reader_cards") {
        ensure!(
            count.as_u64() == Some(order.len() as u64),
            "reader card count mismatch"
        );
    }
    if let Some(pins) = refs["step_references"].get("pins") {
        for (key, stamp) in pins.as_object().context("invalid step pins")? {
            ensure!(cards.get(key) == Some(stamp), "stale public step pin {key}");
        }
    }
    Ok(cards)
}

pub(super) fn replay(
    child: &Layer<'_>,
    book: &review::Book,
    source: &Json,
    expected: &str,
    order: &[String],
    sections: &BTreeMap<&str, &Json>,
    edges: &Edges,
    cards: &Json,
    donors: &[maps::Donor],
) -> Result<Json> {
    let bundle = &child.bundle;
    ensure!(
        bundle
            .join("join.json")
            .symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound),
        "expected excerpt without join.json"
    );
    let sel = json_file(&bundle.join("selection.json"))?;
    let plan = json_file(&bundle.join("plan.json"))?;
    let refs = json_file(&bundle.join("references.json"))?;
    ensure!(
        sel["schema"] == 1
            && sel["parent"] == expected
            && sel["bundle"] == source["sha256"]
            && sel["route"] == plan["name"]
            && sel["spec"] == pin(&plan)
            && sel["layout"] == pin(&refs)
            && refs == json_file(&child.checked.join("references.json"))?,
        "changed origin, plan, or layout"
    );
    let seeds = select(&plan, sections, book)?;
    let chosen = closure(edges, seeds, order.len())?;
    let mut kept = json!({});
    let mut boundaries = Vec::new();
    let mut last = None;
    for (i, id) in order
        .iter()
        .enumerate()
        .filter(|(_, id)| chosen.contains_key(*id))
    {
        kept[id] = cards[id].clone();
        let why = &sel["selection"][id];
        if chosen[id]["reason"] == "selected" {
            ensure!(why == &chosen[id], "changed direct selection");
        } else {
            let from = string(why, "from")?;
            ensure!(
                chosen.contains_key(from)
                    && edges
                        .get(from)
                        .and_then(|row| row.get(id))
                        .is_some_and(|r| r == &why["reason"]
                            || (r == "anchor" && why["reason"] == "anchors")),
                "changed dependency evidence"
            );
        }
        if let Some((index, key)) = last {
            if index + 1 != i {
                boundaries.push([key, id]);
            }
        }
        last = Some((i, id));
    }
    ensure!(
        sel["selection"]
            .as_object()
            .is_some_and(|m| m.len() == chosen.len())
            && sel["cards"] == kept
            && sel["boundaries"] == json!(boundaries),
        "changed excerpt selection or boundaries"
    );
    // Legacy and native exports also include convenient flat inventories.
    // Verify them if present. Neither file alone can prove a checked edition.
    let mut ids = String::new();
    let mut pairs = String::new();
    for key in order.iter().filter(|key| chosen.contains_key(*key)) {
        ids.push_str(&format!("{key}\n"));
        pairs.push_str(&format!("{key} {}\n", string(cards, key)?));
    }
    for (name, text) in [("cards.txt", ids), ("pairs.txt", pairs)] {
        let file = bundle.join(name);
        if !file
            .symlink_metadata()
            .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            ensure!(bytes(&file)? == text.as_bytes(), "changed excerpt {name}");
        }
    }
    ensure!(
        sel["mappings"] == maps::project(book, donors, &chosen, |_, _, _| Ok(()))?,
        "changed mapping provenance"
    );
    Ok(sel)
}
