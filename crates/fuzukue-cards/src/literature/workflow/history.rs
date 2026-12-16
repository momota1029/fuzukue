//! A single immutable Markdown snapshot carries the recipe and the comparison data.
//! Its filename is the digest of the complete rendered bytes reviewed at plan time.
use super::*;
use engine::{Item, Plan};
use std::fmt::Write;

pub(super) fn path(name: &str, token: &str) -> PathBuf {
    PathBuf::from("collections")
        .join(name)
        .join(format!("{token}.md"))
}

fn stamps(items: &[Item]) -> Result<BTreeMap<String, String>> {
    items
        .iter()
        .map(|i| Ok((i.key.clone(), hash(&serde_json::to_vec(i)?))))
        .collect()
}

pub(super) fn render(plan: &Plan, recipe: &str) -> Result<String> {
    let mut md = format!("# {}\n\n{} 件\n\n", plan.name, plan.count);
    if let Some(q) = &plan.query {
        writeln!(md, "    検索　{q}\n")?;
    }
    // Untrusted labels are displayed as literal text, never links or HTML.
    for hit in &plan.items {
        use serde_json::Value;
        let item = serde_json::to_value(hit)?;
        let line = |field: &str| item.get(field).and_then(Value::as_str).unwrap_or("");
        writeln!(
            md,
            "    {}  [{}]  {}",
            line("key"),
            line("kind"),
            line("title")
        )?;
        writeln!(
            md,
            "    {}  {}  {}\n",
            line("via"),
            line("class"),
            line("review")
        )?;
    }
    md.push_str("## 工程\n\n");
    for step in &plan.steps {
        writeln!(
            md,
            "- {} · {} · {} 件 · {}（重複 {}、未解決 {}）",
            step["id"].as_str().unwrap(),
            step["op"].as_str().unwrap(),
            step["count"],
            step["state"].as_str().unwrap(),
            step["duplicates"],
            step["unresolved"]
        )?;
    }
    md.push_str("\n## 手順の控え\n\n");
    for line in recipe.lines() {
        writeln!(md, "    {line}")?;
    }
    let metadata = json!({
        "version":1, "name":plan.name, "recipe":plan.recipe_sha256, "revisions":plan.revisions,
        "siblings":plan.siblings,"since":plan.since,"diff":plan.diff,
        "plan":hash(&serde_json::to_vec(plan)?), "items":stamps(&plan.items)?,
    });
    writeln!(
        md,
        "\n## 照合用の記録\n\n    {}",
        serde_json::to_string(&metadata)?
    )?;
    ensure!(md.len() <= input::FILE_LIMIT, "collection too large");
    Ok(md)
}

fn load(input: &mut Input<'_>, name: &str, token: &str) -> Result<BTreeMap<String, String>> {
    ensure!(is_hash(token), "invalid previous snapshot");
    let text = input.read(&path(name, token))?;
    ensure!(hash(text.as_bytes()) == token, "collection has been edited");
    let meta: Json = serde_json::from_str(text.lines().next_back().context("missing snapshot")?)?;
    ensure!(
        meta["version"] == 1 && meta["name"] == name,
        "unexpected collection"
    );
    Ok(serde_json::from_value(meta["items"].clone())?)
}

pub(super) fn list(input: &mut Input<'_>, name: &str) -> Result<Json> {
    let mut rows = Vec::new();
    for file in input.list(&Path::new("collections").join(name), "md")? {
        let Some(h) = file
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|h| is_hash(h))
        else {
            continue;
        };
        let count = load(input, name, h)?.len();
        rows.push(json!({"confirmation":h,"path":file,"count":count}));
    }
    Ok(json!({"runs":rows}))
}

pub(super) fn diff(input: &mut Input<'_>, plan: &mut Plan, token: &str) -> Result<()> {
    ensure!(
        !plan.blocked,
        "complete or narrow the plan before comparing"
    );
    let prev = load(input, &plan.name, token)?;
    let now = stamps(&plan.items)?;
    let added: Vec<_> = now.keys().filter(|k| !prev.contains_key(*k)).collect();
    let removed: Vec<_> = prev.keys().filter(|k| !now.contains_key(*k)).collect();
    let changed: Vec<_> = now
        .keys()
        .filter(|k| prev.get(*k).is_some_and(|v| v != &now[*k]))
        .collect();
    plan.since = Some(token.into());
    plan.diff = Some(
        json!({"added":added,"removed":removed,"changed":changed,"unchanged":now.len()-added.len()-changed.len()}),
    );
    Ok(())
}
