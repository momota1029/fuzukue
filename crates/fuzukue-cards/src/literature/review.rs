//! Freeze only local claims and their cited records. Applying a reviewer report
//! checks all selected bases before changing the single reviews ledger.
use super::*;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::{fs, io::Write as _};

mod selection;
mod grounding;
mod inhibitor_find;

pub(super) const COMMANDS: &[&str] = &[
    "check",
    "excerpt",
    "comments",
    "fingerprints",
    "queue",
    "show",
    "impact",
    "closure",
    "search",
    "inhibitor-find",
    "diagram",
    "paper",
    "sketch",
    "classification",
    "wording",
    "grounding",
    "search-diff",
    "review-input",
    "record-review",
];
type Bases = BTreeMap<String, BTreeMap<String, String>>;

pub(super) fn run(root: &Path, explicit: bool, command: &str, args: &[String]) -> Result<bool> {
    if command == "inhibitor-find" {
        ensure!(explicit, "literature inhibitor-find requires an explicit --root");
        println!("{}", inhibitor_find::run(root, args)?);
        return Ok(true);
    }
    let writing = matches!(command, "review-input" | "record-review")
        || matches!(
            (command, args.first().map(String::as_str)),
            ("comments", Some("--save")) | ("excerpt", Some("create" | "add" | "drop"))
        );
    ensure!(
        !writing || explicit,
        "literature {command} requires an explicit --root"
    );
    let mut input = Input::new(root)?;
    #[cfg(unix)]
    let _lock = if writing {
        let dir = input::open_directory(root)?;
        rustix::fs::flock(&dir, rustix::fs::FlockOperation::NonBlockingLockExclusive)
            .context("another literature edit is active")?;
        Some(dir)
    } else {
        None
    };
    if writing {
        input.snapshot = Some(input::Snapshot::default());
    }
    if matches!(command, "comments" | "excerpt") {
        Harness::parse_config(&input.read(Path::new("harness.toml"))?)?;
        let result = if command == "comments" {
            selection::comments(root, &mut input, args)?
        } else {
            selection::excerpt(root, &mut input, args)?
        };
        println!("{result}");
        return Ok(true);
    }
    // These views only depend on their own input files, never the ledger.
    // Avoid parsing potentially thousands of unrelated records and reviews.
    if matches!(command, "sketch" | "classification") {
        let config: toml::Value = toml::from_str(&input.read(Path::new("harness.toml"))?)
            .context("harness.toml: invalid TOML")?;
        let report = if command == "sketch" {
            index::reading::sketch::render(&mut input, &config, args)?
        } else {
            index::reading::registry::run(&mut input, &config, args)?
        };
        println!("{report}");
        return Ok(true);
    }
    let h = Harness::load_input(&mut input, &BTreeMap::new())?;
    let result = match (command, args) {
        ("check", []) => {
            if h.config.get("primary_classification").is_some() {
                index::reading::registry::validate(&mut input, &h.config)?;
            }
            json!({"summary":h.summary(),"diagnostics":h.diagnostics})
        }
        ("fingerprints", []) => json!(h.fingerprints),
        ("queue", []) => queue(&h)?,
        ("search", [query]) => lookup::search(&h, query, 20)?,
        ("search", [query, flag, limit]) if flag == "--limit" => {
            lookup::search(&h, query, limit.parse()?)?
        }
        ("grounding", ids) => grounding::report(&h, ids)?,
        ("wording", []) => index::wording::report(&mut input, &h, None)?,
        ("wording", [opt, dir]) if opt == "--corpus" => {
            index::wording::report(&mut input, &h, Some(dir))?
        }
        ("paper", ids) => {
            println!("{}", index::reading::paper(&h, ids)?);
            return Ok(true);
        }
        ("diagram", [flag, id, options @ ..]) if flag == "--map" => {
            if !options.is_empty() && options[0] != "--audit" {
                println!("{}", index::reading::view(&mut input, id, options)?);
                return Ok(true);
            }
            let audit = match options {
                [] => false,
                [option] if option == "--audit" => true,
                _ => bail!("expected diagram --map ID [--audit]"),
            };
            println!("{}", index::map_report(&mut input, &h, id, audit)?);
            return Ok(true);
        }
        ("diagram", ids) => {
            println!("{}", lookup::diagram(&h, ids)?);
            return Ok(true);
        }
        ("show", [id]) => {
            if let Some(c) = h.claims.get(id) {
                json!({"id":id,"fields":c.metadata.fields,"body":c.body,"status":h.statuses[id],"review":h.reviews.get(id).map(|r|&r.fields)})
            } else if let Some(m) = h
                .records
                .get(id)
                .or_else(|| h.searches.get(id))
                .or_else(|| h.sources.get(id).map(|c| &c.metadata))
            {
                json!({"id":id,"fields":m.fields})
            } else {
                bail!("unknown ID")
            }
        }
        ("impact" | "closure", [_, ..]) => links(&h, args, command == "impact")?,
        ("search-diff", [name, file]) => {
            let search = h.searches.get(name).context("unknown search")?;
            let old = id_set(ledger::ids(&h, search).context("search has no local IDs")?)?;
            let new = id_set(&read(&mut input, file)?)?;
            json!({"added":new.difference(&old).collect::<Vec<_>>(),"removed":old.difference(&new).collect::<Vec<_>>(),"kept":old.intersection(&new).count()})
        }
        ("review-input", _) => freeze(root, &h, &mut input, args)?,
        ("record-review", _) => record(root, &h, &mut input, args)?,
        _ => bail!("invalid arguments for literature {command}"),
    };
    println!("{result}");
    Ok(command != "check" || h.diagnostics.is_empty())
}

fn id_set(text: &str) -> Result<BTreeSet<String>> {
    let mut ids = BTreeSet::new();
    for (id, _) in ledger::hits(text) {
        ids.insert(id.into_owned());
        ensure!(ids.len() <= 40_000, "too many search IDs");
    }
    Ok(ids)
}

fn queue(h: &Harness) -> Result<Json> {
    let recorded: BTreeSet<_> = h
        .records
        .values()
        .filter_map(|m| {
            Some((
                string(m.fields.get("search"))?,
                string(m.fields.get("hit"))?,
            ))
        })
        .collect();
    let mut rows = Vec::new();
    for (name, search) in &h.searches {
        let decisions = search.fields.get("decisions").and_then(Value::as_mapping);
        for (hit, inline) in ledger::hits(ledger::ids(h, search).unwrap_or_default()) {
            let local = decisions
                .and_then(|m| m.get(hit.as_ref()))
                .map(serde_json::to_value)
                .transpose()?;
            ensure!(
                local.is_none() || inline.is_none(),
                "conflicting screening decisions"
            );
            let Some(choice) = local.or(inline) else {
                continue;
            };
            if choice == "include" || choice["decision"] == "include" {
                let done = recorded.contains(&(name.as_str(), hit.as_ref()));
                ensure!(rows.len() < 40_000, "too many queued hits");
                rows.push((
                    done,
                    json!({"search":name,"id":hit,"state":if done{"recorded"}else{"unread"}}),
                ));
            }
        }
    }
    rows.sort_by_key(|row| row.0);
    Ok(Json::Array(rows.into_iter().map(|row| row.1).collect()))
}

fn links(h: &Harness, ids: &[String], reverse: bool) -> Result<Json> {
    let mut graph: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (claim, status) in &h.statuses {
        for target in status.basis.keys().filter(|k| *k != claim) {
            let (a, b) = if reverse {
                (target, claim)
            } else {
                (claim, target)
            };
            graph.entry(a).or_default().insert(b);
        }
    }
    let mut seen = BTreeSet::new();
    let mut todo: Vec<_> = ids.iter().map(String::as_str).collect();
    ensure!(
        todo.iter().all(|id| h.fingerprints.contains_key(*id)),
        "unknown ID"
    );
    while let Some(id) = todo.pop() {
        if seen.insert(id) {
            if let Some(edges) = graph.get(id) {
                todo.extend(edges.iter().copied());
            }
        }
    }
    Ok(json!(seen))
}

fn read(input: &mut Input<'_>, name: &str) -> Result<String> {
    ensure!(index::relative(name), "expected a corpus-relative path");
    input.read(Path::new(name))
}

fn unchanged(root: &Path, input: &Input<'_>) -> Result<()> {
    ensure!(
        input
            .snapshot
            .as_ref()
            .context("missing snapshot")?
            .matches(root)?,
        "inputs changed, retry"
    );
    Ok(())
}

fn freeze(root: &Path, h: &Harness, input: &mut Input<'_>, args: &[String]) -> Result<Json> {
    let mut args = args.iter();
    let mut ids = Vec::new();
    let mut out = None;
    let mut max = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" if out.is_none() => out = Some(args.next().context("missing directory")?),
            "--max" if max.is_none() => {
                max = Some(args.next().context("missing limit")?.parse::<usize>()?)
            }
            id if !id.starts_with("--") => ids.push(id),
            _ => bail!("expected review-input --out DIR [--max N] [CLAIM ...]"),
        }
    }
    let out = out.context("missing --out DIR")?;
    ensure!(
        index::relative(out) && max != Some(0),
        "expected a relative output and positive limit"
    );
    if ids.is_empty() {
        ids.extend(
            h.statuses
                .iter()
                .filter(|(_, s)| s.review != "pass")
                .map(|(id, _)| id.as_str()),
        );
    }
    let mut cards = String::new();
    let mut claims = BTreeMap::new();
    for id in ids.into_iter().take(max.unwrap_or(usize::MAX)) {
        let status = h.statuses.get(id).context("unknown claim")?;
        ensure!(
            status.basis_complete && claims.insert(id, &status.basis).is_none(),
            "missing dependency or duplicate claim"
        );
        ensure!(!id.contains(['<', '>', '|', ',']), "unsupported review ID");
        let c = &h.claims[id];
        writeln!(
            cards,
            "<!-- REVIEW {id} -->\n{}",
            input.read(&c.metadata.path)?.trim_end()
        )?;
        for dep in status.basis.keys() {
            if let Some(r) = h.records.get(dep) {
                ensure!(!dep.contains(['<', '>']), "unsupported record ID");
                writeln!(
                    cards,
                    "\n<!-- CONTEXT {dep} -->\n{}",
                    serde_yaml::to_string(&r.fields)?.trim_end()
                )?;
                ensure!(
                    cards.len() <= input::FILE_LIMIT,
                    "use --max to limit review size"
                );
            }
        }
        ensure!(
            cards.len() <= input::FILE_LIMIT,
            "use --max to limit review size"
        );
    }
    if claims.is_empty() {
        return Ok(json!({"frozen":0}));
    }
    let manifest = serde_json::to_string_pretty(&json!({"claims":claims}))?;
    ensure!(
        manifest.len() <= input::FILE_LIMIT,
        "use --max to limit review size"
    );
    unchanged(root, input)?;
    let dir = root.join(out);
    input::open_directory(dir.parent().context("missing parent")?)?;
    fs::create_dir(&dir).context("review output must be a new directory")?;
    input::open_directory(&dir)?;
    let guide="Review only REVIEW claims against CONTEXT records. Do not quote source text. Return one line per checked claim, e.g. CLAIM id | ok or CLAIM id | minor | finding | repair. Use major for a material finding.\n";
    for (name, text) in [
        ("cards.md", cards.as_str()),
        ("README.md", guide),
        ("manifest.json", &manifest),
    ] {
        fs::File::create_new(dir.join(name))?.write_all(text.as_bytes())?;
    }
    Ok(json!({"frozen":claims.len()}))
}

#[derive(Deserialize)]
struct Manifest {
    claims: Bases,
}

fn record(root: &Path, h: &Harness, input: &mut Input<'_>, args: &[String]) -> Result<Json> {
    let mut flags = BTreeMap::new();
    for pair in args.chunks(2) {
        ensure!(
            pair.len() == 2
                && matches!(pair[0].as_str(), "--manifest" | "--report" | "--ids")
                && flags.insert(pair[0].as_str(), pair[1].as_str()).is_none(),
            "expected --manifest FILE --report FILE [--ids ID,ID]"
        );
    }
    let frozen: Manifest = serde_json::from_str(&read(
        input,
        flags.get("--manifest").context("missing --manifest")?,
    )?)?;
    let report = read(input, flags.get("--report").context("missing --report")?)?;
    let digest = format!("{:x}", Sha256::digest(report.as_bytes()));
    let mut results = BTreeMap::new();
    for line in report.lines().map(str::trim) {
        let Some(rest) = line.strip_prefix("CLAIM ") else {
            continue;
        };
        let parts: Vec<_> = rest.splitn(4, '|').map(str::trim).collect();
        let (id, severity, finding, repair) = match parts.as_slice() {
            [id, "ok"] => (*id, "ok", "", ""),
            [id, s @ ("minor" | "major"), finding, repair]
                if !finding.is_empty() && !repair.is_empty() =>
            {
                (*id, *s, *finding, *repair)
            }
            _ => bail!("malformed CLAIM line"),
        };
        ensure!(
            frozen.claims.contains_key(id)
                && results.insert(id, (severity, finding, repair)).is_none(),
            "unknown or duplicate CLAIM line"
        );
    }
    let selected: Vec<_> = match flags.get("--ids") {
        None => frozen.claims.keys().map(String::as_str).collect(),
        Some(ids) => ids.split(',').map(str::trim).collect(),
    };
    ensure!(!selected.is_empty(), "empty selection");
    let path = Path::new("pool/reviews.yaml");
    let old = input.read_optional(path)?;
    let mut text = old.clone().unwrap_or_default();
    let mut fields = Mapping::new();
    for (id, r) in &h.reviews {
        fields.insert(id.as_str().into(), Value::Mapping(r.fields.clone()));
    }
    let mut updated = BTreeSet::new();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();

    for id in selected {
        let status = h.statuses.get(id).context("unknown claim")?;
        ensure!(
            updated.insert(id)
                && status.basis_complete
                && frozen.claims.get(id) == Some(&status.basis),
            "duplicate or changed claim or evidence"
        );
        let &(level, finding, repair) = results.get(id).context("missing CLAIM line")?;
        let mut entry = h
            .reviews
            .get(id)
            .map(|r| r.fields.clone())
            .unwrap_or_default();
        for field in ["severity", "finding", "repair", "date"] {
            entry.remove(field);
        }
        let result = if level == "ok" {
            "pass"
        } else {
            for (k, v) in [
                ("severity", level),
                ("finding", finding),
                ("repair", repair),
            ] {
                entry.insert(k.into(), v.into());
            }
            "findings"
        };
        entry.insert("result".into(), result.into());
        entry.insert("basis".into(), serde_yaml::to_value(&status.basis)?);
        entry.insert("report".into(), digest[..12].into());
        entry.insert("recorded_at_unix".into(), now.into());
        if old.is_some() {
            let encoded = serde_json::to_string(&entry)?;
            text = crate::translation::yaml::replace_quoted_field(&text, id, &encoded)?;
            ensure!(
                text.len() <= input::FILE_LIMIT,
                "reviews exceed file size limit"
            );
        }
        fields.insert(id.into(), Value::Mapping(entry));
    }
    if let Some(previous) = &old {
        for comment in previous
            .lines()
            .filter_map(|s| s.split_once('#').map(|(_, v)| v))
        {
            ensure!(
                text.contains(&format!("#{comment}")),
                "edit would remove a YAML comment"
            );
        }
    }
    unchanged(root, input)?;
    ledger::publish(root, path, old.map(|s| (s, text)), Value::Mapping(fields))?;
    Ok(json!({"recorded":updated.len()}))
}
