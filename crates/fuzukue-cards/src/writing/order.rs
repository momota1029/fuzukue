use super::*;

#[derive(Deserialize, Default)]
pub(super) struct Structure {
    pub title: Option<String>,
    pub sections: Vec<Section>,
    #[serde(default, deserialize_with = "optional")]
    pub appendix: Vec<serde_yaml::Value>,
    #[serde(default, deserialize_with = "optional")]
    external: Set<String>,
}
#[derive(Deserialize)]
pub(super) struct Section {
    pub title: String,
    pub label: Option<String>,
    pub numbered: Option<bool>,
    #[serde(default, deserialize_with = "optional")]
    pub items: Vec<serde_yaml::Value>,
}

#[derive(Default, Debug)]
pub struct Entry {
    pub id: String,
    pub section: String,
    pub position: Option<usize>,
    pub proof: Option<String>,
    pub proof_position: Option<usize>,
    pub warnings: Vec<String>,
    pub used_by: Vec<String>,
    pub explained_by: Vec<String>,
}

fn order(entries: &mut Map<String, Entry>, structure: &Structure) -> Result<()> {
    let mut pos = 0;
    let sections = structure
        .sections
        .iter()
        .map(|s| (s.title.as_str(), &s.items))
        .chain(std::iter::once(("Appendix", &structure.appendix)));
    for (name, items) in sections {
        let mut section = name.to_owned();
        for item in items {
            if let Some(title) = item.get("subsection").and_then(|s| s.as_str()) {
                section = format!("{name} / {title}");
                continue;
            }
            if let Some(title) = item.get("section").and_then(|s| s.as_str()) {
                section = title.to_owned();
                continue;
            }
            pos += 1;
            let proof = item.get("proof_of");
            let id = proof
                .or_else(|| item.get("card"))
                .unwrap_or(item)
                .as_str()
                .context("structure.yaml に不正な項目があります")?;
            let entry = entries
                .get_mut(id)
                .with_context(|| format!("読順に不明なカードがあります ({id})"))?;
            if proof.is_some() {
                ensure!(
                    entry.proof_position.replace(pos).is_none(),
                    "{id} の証明が重複しています"
                );
                continue;
            }
            ensure!(
                entry.position.replace(pos).is_none(),
                "読順で {id} が重複しています"
            );
            entry.section = section.clone();
            if let Some(mode) = item.get("proof") {
                let mode = mode.as_str().context("proof の指定が不正です")?;
                ensure!(
                    matches!(mode, "fact" | "author" | "omit" | "appendix" | "later"),
                    "{id} の proof が不正です"
                );
                entry.proof = Some(mode.to_owned());
            }
        }
    }
    for e in entries.values() {
        ensure!(
            (e.proof.as_deref() == Some("later")) == e.proof_position.is_some(),
            "{} の proof: later と proof_of が対応しません",
            e.id
        );
        if let (Some(start), Some(end)) = (e.position, e.proof_position) {
            ensure!(start < end, "{} の証明が主張より前にあります", e.id);
        }
    }
    Ok(())
}

#[derive(Deserialize, Default)]
struct Config {
    #[serde(default)]
    external_harnesses: Map<String, String>,
}

/// Compute the reading and proof order, reverse dependencies and warnings
/// without following paths or invoking evidence providers named by the user.
pub fn analyze(
    cards: &Map<String, Card>,
    structure: Option<&str>,
    config: Option<&str>,
) -> Result<Vec<Entry>> {
    let cfg: Config = config
        .map(toml::from_str)
        .transpose()
        .context("harness.toml を読めません")?
        .unwrap_or_default();
    let mut entries = cards
        .keys()
        .map(|id| {
            (
                id.clone(),
                Entry {
                    id: id.clone(),
                    ..Entry::default()
                },
            )
        })
        .collect::<Map<_, _>>();
    let has_order = structure.is_some();
    let structure: Structure = structure
        .map(serde_yaml::from_str)
        .transpose()
        .context("structure.yaml を読めません")?
        .unwrap_or_default();
    order(&mut entries, &structure)?;
    let mut waiting = Map::new();
    let mut ready = Vec::new();
    for (id, card) in cards {
        let row = &entries[id];
        let use_at = row.proof_position.or(row.position);
        let mut warnings = vec![];
        let mut degree = 0usize;
        if has_order && row.position.is_none() {
            warnings.push("UNUSED".to_string());
        }
        for key in &card.meta.requires {
            if let Some(required) = entries.get_mut(key) {
                degree += 1;
                required.used_by.push(id.clone());
                if !structure.external.contains(key) {
                    match (use_at, required.position) {
                        (Some(a), Some(b)) if a < b => warnings.push(format!("FORWARD {key}")),
                        (Some(_), None) => warnings.push(format!("MISSING {key}")),
                        _ => (),
                    }
                }
            } else {
                let external = key.split_once(':').is_some_and(|(ns, rid)| {
                    cfg.external_harnesses.contains_key(ns) && valid_id(rid)
                });
                ensure!(external, "{id} の依存先 {key} が見つかりません");
                warnings.push(format!("EXTERNAL {key}"));
            }
        }
        for key in &card.meta.explains {
            let fp = cards
                .get(key)
                .and_then(|c| c.fingerprint.as_ref())
                .with_context(|| format!("{id} の説明先 {key} が見つかりません"))?;
            entries.get_mut(key).unwrap().explained_by.push(id.clone());
            match card.meta.anchors.get(key) {
                Some(anchor) if anchor != fp => warnings.push(format!("STALE {key}")),
                None => warnings.push(format!("NO_ANCHOR {key}")),
                _ => (),
            }
        }
        entries.get_mut(id).unwrap().warnings = warnings;
        waiting.insert(id.clone(), degree);
        if degree == 0 {
            ready.push(id.clone());
        }
    }
    // Do not recurse through a long dependency chain on the server thread.
    while let Some(id) = ready.pop() {
        for key in &entries[&id].used_by {
            let n = waiting.get_mut(key).unwrap();
            *n -= 1;
            if *n == 0 {
                ready.push(key.clone());
            }
        }
    }
    if let Some((id, _)) = waiting.iter().find(|(_, n)| **n != 0) {
        bail!("依存関係に循環があります ({id})")
    }
    let mut rows = entries.into_values().collect::<Vec<_>>();
    rows.sort_by_key(|e| e.position.unwrap_or(usize::MAX));
    Ok(rows)
}
