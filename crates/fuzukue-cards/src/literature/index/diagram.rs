//! Offline view of a selected map, built from the same projection as the client.
use super::*;
use std::fmt::Write as _;

pub(in crate::literature) fn map_report(
    input: &mut Input<'_>,
    harness: &Harness,
    name: &str,
    audit: bool,
) -> Result<String> {
    let maps = navigation::maps(input)?;
    let available: BTreeSet<_> = maps.iter().map(|m| m.id.as_str()).collect();
    let map = maps.iter().find(|m| m.id == name).context("unknown map")?;
    let list = |key: &str| map.data[key].as_array().unwrap();
    let nodes = list("nodes");
    let edges = list("edges");
    ensure!(nodes.len() <= 2000 && edges.len() <= 4000, "map too large");
    let mut ids = BTreeMap::new();
    let mut unconnected = BTreeSet::new();
    let mut dot = String::from("digraph map {\n  rankdir=LR;\n");
    for node in nodes {
        let id = node["id"].as_str().unwrap();
        let ordinal = ids.len();
        ensure!(ids.insert(id, ordinal).is_none(), "duplicate map node");
        unconnected.insert(id);
        if !audit {
            writeln!(dot, "  n{ordinal} [label={}];", node["label"])?;
        }
    }
    let mut missing = BTreeSet::<(&str, &str)>::new();
    let mut incomplete = BTreeSet::new();
    let mut unbound = Vec::new();
    let mut counts = BTreeMap::from([("claim", 0), ("record", 0), ("basis", 0), ("none", 0)]);
    for (ordinal, edge) in edges.iter().enumerate() {
        let mut ends = [0usize; 2];
        for (slot, key) in ["from", "to"].into_iter().enumerate() {
            let id = edge[key]
                .as_str()
                .filter(|id| !id.is_empty())
                .context("missing map endpoint")?;
            let next = ids.len();
            if !ids.contains_key(id) {
                missing.insert(("node", id));
                ids.insert(id, next);
                if !audit {
                    writeln!(
                        dot,
                        "  n{next} [style=dashed,label={}];",
                        json!(format!("{id} (missing)"))
                    )?;
                }
            }
            ends[slot] = ids[id];
            unconnected.remove(id);
        }
        let claims = edge["claims"].as_array().unwrap();
        let evidence = edge["evidence"].as_array().unwrap();
        let kind = if !claims.is_empty() {
            "claim"
        } else if !evidence.is_empty() {
            "record"
        } else if edge["basis"].as_str().is_some_and(|s| !s.trim().is_empty()) {
            "basis"
        } else {
            unbound.push(ordinal + 1);
            "none"
        };
        *counts.get_mut(kind).unwrap() += 1;
        for id in claims.iter().filter_map(Json::as_str) {
            if let Some(status) = harness.statuses.get(id) {
                if !status.basis_complete || status.review == "stale" {
                    incomplete.insert(id);
                }
            } else {
                missing.insert(("claim", id));
            }
        }
        for id in evidence.iter().filter_map(Json::as_str) {
            if !harness.records.contains_key(id) {
                missing.insert(("record", id));
            }
        }
        for id in edge["maps"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Json::as_str)
        {
            if !available.contains(id) {
                missing.insert(("map", id));
            }
        }
        if !audit {
            let label = ["label", "type", "id"]
                .into_iter()
                .filter_map(|field| edge[field].as_str())
                .find(|v| !v.is_empty())
                .unwrap_or(kind);
            let style = if kind == "none" { "dashed" } else { "solid" };
            writeln!(
                dot,
                "  n{} -> n{} [label={},style={style}];",
                ends[0],
                ends[1],
                json!(label)
            )?;
        }
    }
    if !audit {
        dot.push('}');
        return Ok(dot);
    }
    for region in list("regions") {
        for id in region["maps"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Json::as_str)
        {
            if !available.contains(id) {
                missing.insert(("map", id));
            }
        }
    }
    if let Some(parent) = map.data["region_of"].as_str().filter(|id| !id.is_empty()) {
        if !available.contains(parent) {
            missing.insert(("map", parent));
        }
    }
    let gaps: Vec<_> = missing
        .into_iter()
        .map(|(kind, id)| json!({"kind":kind,"id":id}))
        .collect();
    Ok(json!({
        "map":map.id, "nodes":nodes.len(), "edges":edges.len(),
        "bases":counts, "unbound_edges":unbound, "isolated":unconnected,
        "missing":gaps, "incomplete_or_stale_claims":incomplete,
    })
    .to_string())
}
