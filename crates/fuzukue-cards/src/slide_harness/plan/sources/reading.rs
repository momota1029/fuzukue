//! Evidence-level validation of Method readings. The Method checker owns
//! formula, pedagogy and presentation rules. Only the cited closure is hashed.
use super::*;

fn location(at: &Yaml) -> Result<()> {
    let section = match &at["section"] {
        Yaml::Number(n) => n.to_string(),
        Yaml::String(s) => s.clone(),
        _ => bail!("missing passage section"),
    };
    ensure!(
        Regex::new(r"^[0-9]+(?:\.[0-9]+)*$")?.is_match(&section),
        "invalid passage section"
    );
    let map = at.as_mapping().context("missing passage location")?;
    let positive = |field: &str| at[field].as_u64().is_some_and(|n| n > 0);
    ensure!(
        match map.len() {
            2 =>
                positive("paragraph")
                    || positive("equation")
                    || at["heading"].as_bool() == Some(true),
            3 => positive("algorithm") && positive("step"),
            _ => false,
        },
        "invalid passage location"
    );
    Ok(())
}

fn refs<'a>(entry: &'a Yaml, key: &str) -> Result<Vec<&'a str>> {
    let Some(values) = entry.get(key) else {
        return Ok(vec![]);
    };
    values
        .as_sequence()
        .context("invalid Method reading references")?
        .iter()
        .map(|v| v.as_str().context("expected reading reference ID"))
        .collect()
}

pub(super) fn version(workspace: &Path, root: &Path, id: &str, cards: &Cards) -> Result<String> {
    let (passage_id, claim_id) = id
        .split_once("--claim--")
        .context("expected passage--claim--id")?;
    let valid = Regex::new(r"^[a-z][a-z0-9]*(?:-[a-z0-9]+)*$")?;
    ensure!(
        valid.is_match(passage_id) && valid.is_match(claim_id),
        "invalid Method reading locator"
    );
    let mut maps = cards
        .values()
        .filter(|(_, m)| m["kind"] == "map")
        .flat_map(|(_, m)| m["passages"].as_sequence().into_iter().flatten())
        .filter(|p| p["id"] == passage_id);
    let passage = maps.next().context("missing Method passage")?;
    ensure!(
        maps.next().is_none(),
        "ambiguous Method passage {passage_id}"
    );
    location(&passage["at"])?;
    ensure!(
        !passage["reading"].is_null(),
        "missing Method passage reading"
    );
    let mut links = BTreeMap::new();
    for link in passage["links"]
        .as_sequence()
        .context("missing passage links")?
    {
        ensure!(link.is_mapping(), "invalid passage link");
        if let Some(key) = link["key"].as_str() {
            ensure!(
                links.insert(key, link).is_none(),
                "duplicate passage link {key}"
            );
        }
    }
    let manifest = workspace_paths::resolve(workspace, root, Path::new("harness.toml"))?;
    let cfg: toml::Table = toml::from_str(&fs::read_to_string(manifest)?)?;
    let reader = cfg.get("reader").context("missing Method reader")?;
    let file = reader
        .get("claim_readings")
        .and_then(toml::Value::as_str)
        .context("missing claim_readings file")?;
    let path = workspace_paths::resolve(workspace, root, Path::new(file))?;
    ensure!(
        path.starts_with(root) && path.is_file(),
        "expected claim_readings within Method project"
    );
    let readings = legacy_harness_yaml(&fs::read_to_string(path)?)?;
    let entries = readings[passage_id]
        .as_sequence()
        .context("missing reading statements")?;
    let mut by_id = BTreeMap::new();
    for item in entries {
        let name = item["id"]
            .as_str()
            .filter(|id| valid.is_match(id))
            .context("invalid reading statement ID")?;
        let kind = item["kind"].as_str().context("missing reading kind")?;
        let nonempty = |key: &str| item[key].as_str().is_some_and(|s| !s.trim().is_empty());
        ensure!(
            ["title", "statement", "reason"]
                .iter()
                .all(|field| nonempty(field)),
            "incomplete reading statement {name}"
        );
        let requires = refs(item, "requires")?;
        let basis = refs(item, "basis")?;
        ensure!(
            requires.iter().all(|v| by_id.contains_key(v))
                && basis.iter().all(|v| links.contains_key(v)),
            "unknown or forward reading reference in {name}"
        );
        let role = |r: &str| basis.iter().any(|key| links[key]["role"] == r);
        ensure!(
            match kind {
                "math" | "definition" => nonempty("formula"),
                "code" => nonempty("formula") && role("code"),
                "observation" => role("figure") || role("run"),
                "cost" => nonempty("model"),
                "cited" => item["origin"].is_mapping(),
                _ => false,
            },
            "incomplete evidence for reading statement {name}"
        );
        ensure!(
            by_id.insert(name, item).is_none(),
            "duplicate reading statement {name}"
        );
    }
    let mut statements = BTreeMap::new();
    let mut evidence = BTreeMap::new();
    let mut pending = vec![claim_id];
    while let Some(name) = pending.pop() {
        if statements.contains_key(name) {
            continue;
        }
        let entry = by_id
            .get(name)
            .context("missing Method reading statement")?;
        statements.insert(name, entry);
        pending.extend(refs(entry, "requires")?);
        for key in refs(entry, "basis")? {
            evidence.insert(key, links[key]);
        }
    }
    let payload = serde_json::to_value(BTreeMap::from([
        ("passage", json!(passage_id)),
        ("claim", json!(claim_id)),
        ("at", serde_json::to_value(&passage["at"])?),
        ("statements", serde_json::to_value(statements)?),
        ("evidence", serde_json::to_value(evidence)?),
    ]))?;
    Ok(format!(
        "{:x}",
        Sha256::digest(method::tokens(&payload, false))
    ))
}
