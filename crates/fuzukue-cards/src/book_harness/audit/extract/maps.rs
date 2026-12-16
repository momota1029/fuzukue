//! Rebuild the C2 ledger identically for a fresh draft and for each replay.
//! A pinned donor can supply missing evidence only. It grants no approval.
use super::*;

type Items = BTreeMap<String, review::Item>;
pub(super) struct Donor {
    pub path: PathBuf,
    stamp: String,
    items: Items,
    targets: BTreeMap<(String, String), Vec<Json>>,
}

pub(super) fn project(
    book: &review::Book,
    donors: &[Donor],
    chosen: &BTreeMap<String, Json>,
    mut emit: impl FnMut(&str, &Json, &str) -> Result<()>,
) -> Result<Json> {
    let mut mappings = json!({});
    let mut add = |items: &Items,
                   id: &str,
                   borrowed: Option<(&str, &str, &[Json])>|
     -> Result<()> {
        let item = &items[id];
        let original = list(&item.meta, "maps_to")?;
        let rows = original
            .iter()
            .filter(|row| {
                row["card"].as_str().is_some_and(|key| {
                    borrowed
                        .map_or_else(|| chosen.contains_key(key), |(_, target, _)| target == key)
                })
            })
            .collect::<Vec<_>>();
        if rows.is_empty() {
            return Ok(());
        }
        let omitted = item
            .refs("requires")?
            .into_iter()
            .filter(|key| !chosen.contains_key(*key))
            .collect::<Vec<_>>();
        ensure!(
            omitted.iter().all(|key| items
                .get(*key)
                .is_some_and(|card| card.kind().starts_with('B'))),
            "mapping {id} needs an omitted fact"
        );
        let mut meta = item.meta.clone();
        let fields = meta.as_object_mut().context("invalid map")?;
        fields.remove("reviews");
        fields.remove("status");
        let key = if borrowed.is_some() || original.len() != rows.len() || !omitted.is_empty() {
            let stamp = if let Some((stamp, _, sources)) = borrowed {
                meta["sources"] = json!(sources);
                pin(&json!([id, rows, omitted, stamp, sources]))
            } else {
                pin(&json!([id, rows, omitted]))
            };
            let key = format!("extract-map-{}", &stamp[..24]);
            meta["id"] = json!(key);
            meta["maps_to"] = json!(rows);
            if let Some(req) = meta["requires"].as_array_mut() {
                req.retain(|r| r.as_str().is_some_and(|k| chosen.contains_key(k)));
            }
            if let Some(anchors) = meta["anchors"].as_object_mut() {
                anchors.retain(|k, _| chosen.contains_key(k));
            }
            key
        } else {
            id.to_owned()
        };
        ensure!(
            valid_id(&key) && mappings.get(&key).is_none(),
            "duplicate projected map"
        );
        let targets = rows.iter().map(|row| &row["card"]).collect::<Vec<_>>();
        mappings[&key] = json!({"parent":id,"targets":targets,"parent_only_glue":omitted});
        if let Some((stamp, _, _)) = borrowed {
            mappings[&key]["bundle"] = json!(stamp);
        }
        emit(&key, &meta, &item.body)
    };
    for (id, item) in &book.items {
        if item.kind() == "C2" {
            add(&book.items, id, None)?;
        }
    }
    for donor in donors {
        for ((target, id), sources) in &donor.targets {
            if chosen.contains_key(target) {
                add(&donor.items, id, Some((&donor.stamp, target, sources)))?;
            }
        }
    }
    Ok(mappings)
}

#[derive(Clone, Copy)]
struct Span<'a> {
    section: &'a str,
    start: u32,
    end: u32,
    shift: Option<i64>,
}

impl<'a> Span<'a> {
    fn parse(row: &'a Json) -> Result<Self> {
        static LOC: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
            Regex::new(r"^§((?:[0-9]+|[A-Z])(?:\.[0-9]+)*|Glossary) 印刷 ([0-9]+)(?:[-–]([0-9]+))? 頁(?:、PDF ([0-9]+)(?:[-–]([0-9]+))? 頁)?$").unwrap()
        });
        let m = LOC
            .captures(string(row, "loc")?)
            .context("invalid source location")?;
        let start = m[2].parse::<u32>()?;
        let end = m.get(3).map_or(&m[2], |s| s.as_str()).parse::<u32>()?;
        ensure!(start > 0 && start <= end, "invalid printed page range");
        let mut shift = None;
        if let Some(pdf) = m.get(4) {
            let first = pdf.as_str().parse::<u32>()?;
            let last = m.get(5).unwrap_or(pdf).as_str().parse::<u32>()?;
            ensure!(
                first > 0 && last.checked_sub(first) == Some(end - start),
                "inconsistent PDF span"
            );
            shift = Some(i64::from(first) - i64::from(start));
        }
        Ok(Self {
            section: m.get(1).unwrap().as_str(),
            start,
            end,
            shift,
        })
    }
    fn covers(&self, other: &Self) -> bool {
        self.shift.is_some()
            && self.shift == other.shift
            && self.start <= other.start
            && other.end <= self.end
    }
}

type Coverage<'a> = BTreeMap<(&'a str, &'a str, &'a str), Vec<(Span<'a>, &'a str, &'a Json)>>;

fn coverage<'a>(book: &'a review::Book, refs: &Json) -> Result<Coverage<'a>> {
    let mut out = Coverage::new();
    for (id, item) in book.items.iter().filter(|(_, item)| item.kind() == "C2") {
        for source in list(&item.meta, "sources")? {
            let sid = string(source, "src")?;
            if refs["works"][sid]["verify_maps"] != true {
                continue;
            }
            let span = Span::parse(source)?;
            for row in array(&item.meta, "maps_to")? {
                let key = (sid, string(row, "card")?, span.section);
                out.entry(key).or_default().push((span, id, source));
            }
        }
    }
    Ok(out)
}

// A donor is a joined edition, never a draft or a second level of donors.
// Check fresh share receipts for its whole reader, including omitted cards.
fn shareable(book: &review::Book) -> Result<Json> {
    let placed = book.placed()?;
    let mut seen = BTreeSet::new();
    let mut order = book
        .route
        .sections
        .iter()
        .flat_map(|s| &s.cards)
        .filter(|id| seen.insert(id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    order.extend(placed.difference(&seen).map(|id| id.to_string()));
    closed_material(book, &order)?;
    let edges = graph(book, &order, &json!({}))?;
    closure(&edges, order.iter().cloned().collect(), order.len())?;
    let mut receipts = BTreeMap::<String, BTreeSet<String>>::new();
    for route in fs::read_dir(book.deck.join("route"))? {
        let share = route?.path().join("share");
        if !share.is_dir() {
            continue;
        }
        for file in fs::read_dir(share)? {
            let file = file?.path();
            if file.extension().is_none_or(|s| s != "json") {
                continue;
            }
            let data = json_file(&file)?;
            for (id, pin) in data["cards"].as_object().context("invalid share receipt")? {
                let stamp = pin
                    .as_str()
                    .filter(|s| sha(s))
                    .context("invalid share digest")?;
                ensure!(valid_id(id), "invalid receipt card");
                receipts
                    .entry(id.clone())
                    .or_default()
                    .insert(stamp.to_owned());
            }
        }
    }
    static LOCAL: std::sync::LazyLock<Regex> = std::sync::LazyLock::new(|| {
        Regex::new(
        r"file://|/(?:Users|home|private/tmp)/|\\(?:input|include|includegraphics|includepdf|verbatiminput|lstinputlisting)\b",
    ).unwrap()
    });
    static LINKED: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"\]\(\./([a-z0-9-]+)\.md\)").unwrap());
    let mut versions = json!({});
    for id in order {
        let text = public::markdown(book, &id)?;
        ensure!(
            !LOCAL.is_match(&text) && LINKED.captures_iter(&text).all(|m| placed.contains(&m[1])),
            "nonlocal donor input {id}"
        );
        let stamp = digest(text.as_bytes());
        ensure!(
            receipts.get(&id).is_some_and(|all| all.contains(&stamp)),
            "missing donor share receipt {id}"
        );
        versions[id] = json!(stamp);
    }
    Ok(versions)
}

pub(super) fn verify(
    root: &Path,
    book: &review::Book,
    join: &Json,
    refs: &Json,
    cards: &Json,
) -> Result<Vec<Donor>> {
    let Some(requested) = refs.get("inherited_maps") else {
        return Ok(vec![]);
    };
    let requests = requested
        .as_array()
        .filter(|v| !v.is_empty())
        .context("expected inherited maps")?;
    ensure!(
        join["versions"].is_object(),
        "only original joins may inherit maps"
    );
    let mut groups = BTreeMap::<PathBuf, (&str, Vec<&str>)>::new();
    let mut seen = BTreeSet::new();
    for row in requests {
        let name = string(row, "bundle")?;
        let stamp = string(row, "sha256")?;
        let ids = strings(array(row, "cards")?)?;
        ensure!(
            Path::new(name).is_absolute()
                && row.as_object().is_some_and(|o| o.len() == 3)
                && !ids.is_empty(),
            "invalid mapping donor"
        );
        let path = folder(root, name)?;
        ensure!(path.join("book") != book.deck, "cannot inherit own maps");
        let group = groups.entry(path).or_insert_with(|| (stamp, vec![]));
        ensure!(
            group.0 == stamp && ids.iter().all(|id| seen.insert(*id)),
            "conflicting or repeated borrowed map"
        );
        group.1.extend(ids);
    }
    let local = coverage(book, refs)?;
    let mut donors = Vec::new();
    for (path, (stamp, ids)) in groups {
        let (old, deck) = verify_bundle(root, &path)?;
        ensure!(old["sha256"] == stamp, "changed mapping donor");
        let mut cfg = DeckConfig::read_in_workspace(&deck, root)?;
        let route = Route::load(root, &deck, &mut cfg, string(&old, "name")?)?;
        let mut donor = review::Book::load(root, &deck, &route)?;
        let public = shareable(&donor)?;
        let prior = coverage(&donor, refs)?;
        let same = |id: &str| {
            join["versions"][id].as_str().is_some_and(sha)
                && old["versions"][id] == join["versions"][id]
        };
        let mut targets = BTreeMap::<(String, String), Vec<Json>>::new();
        let mut verified_sources = BTreeSet::new();
        for id in ids {
            ensure!(
                same(id)
                    && cards.get(id).is_some()
                    && public[id] == cards[id]
                    && book.items[id].kind().starts_with('A'),
                "missing or changed borrowed card {id}"
            );
            let mut added = false;
            for source in array(&book.items[id].meta, "sources")? {
                let sid = string(source, "src")?;
                ensure!(
                    refs["works"][sid]["verify_maps"] == true && same(sid),
                    "changed source edition {sid}"
                );
                if verified_sources.insert(sid) {
                    // The join can project A-card relations. C1 source records,
                    // however, must still match the original edition verbatim.
                    for library in [book, &donor] {
                        let record = library.items.get(sid).context("missing donor source")?;
                        ensure!(
                            record.kind() == "C1"
                                && origin::source_version(record)? == join["versions"][sid],
                            "changed C1 source {sid}"
                        );
                    }
                }
                let loc = Span::parse(source)?;
                let key = (sid, id, loc.section);
                if let Some(own) = local.get(&key) {
                    ensure!(
                        own.iter().any(|(span, _, _)| span.covers(&loc)),
                        "conflicting local mapping {id}"
                    );
                    continue;
                }
                let mut found = false;
                for (span, decision, row) in prior.get(&key).into_iter().flatten() {
                    if !span.covers(&loc) {
                        continue;
                    }
                    let rows = targets
                        .entry((id.to_owned(), decision.to_string()))
                        .or_default();
                    if !rows.contains(row) {
                        rows.push((*row).clone());
                    }
                    found = true;
                }
                ensure!(found, "missing verified donor location {id}");
                added = true;
            }
            ensure!(added, "unnecessary inherited mapping {id}");
        }
        let selected = targets.keys().map(|(_, id)| id).collect::<BTreeSet<_>>();
        donor
            .items
            .retain(|id, v| selected.contains(id) || v.kind().starts_with('B'));
        donors.push(Donor {
            path,
            stamp: stamp.to_owned(),
            items: donor.items,
            targets,
        });
    }
    Ok(donors)
}
