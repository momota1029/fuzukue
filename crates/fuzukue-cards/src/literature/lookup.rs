//! Local discovery. Never re-emit a search query or card body to the worker.
use super::*;
use serde_json::{json, Value as Json};

pub(super) fn search(h: &Harness, query: &str, limit: usize) -> Result<Json> {
    let needle = query.trim().to_lowercase();
    ensure!(
        !needle.is_empty() && needle.len() <= 512,
        "expected a short search term"
    );
    ensure!((1..=200).contains(&limit), "expected --limit from 1 to 200");
    // Prefer exact IDs and titles. Retain at most 'limit' rows, even for a
    // single common character in a large collection.
    let mut rows = BTreeMap::new();
    let mut total = 0;
    let mut visit = |kind: &str, id: &str, fields: &Mapping, body: &str| {
        let title = string(fields.get("title")).unwrap_or_default();
        let key = id.to_lowercase();
        let rank = if key == needle {
            0
        } else if key.contains(&needle) {
            1
        } else if title.to_lowercase().contains(&needle) {
            2
        } else if ["author", "authors", "doi", "year", "query", "hit", "src"]
            .iter()
            .any(|field| {
                fields.get(*field).is_some_and(|v| match v {
                    Value::Sequence(values) => values.iter().any(|v| {
                        v.as_str()
                            .is_some_and(|s| s.to_lowercase().contains(&needle))
                    }),
                    Value::Number(n) => n.to_string().contains(&needle),
                    _ => v
                        .as_str()
                        .is_some_and(|s| s.to_lowercase().contains(&needle)),
                })
            })
        {
            3
        } else if body.to_lowercase().contains(&needle) {
            4
        } else {
            return;
        };
        total += 1;
        let key = (rank, kind.to_owned(), id.to_owned());
        if rows.len() == limit && rows.last_key_value().is_some_and(|(last, _)| last < &key) {
            return;
        }
        let mut row =
            json!({"kind":kind,"id":id,"title":title.chars().take(180).collect::<String>()});
        if kind == "claim" {
            let status = &h.statuses[id];
            row["review"] = json!(status.review);
            row["basis_complete"] = json!(status.basis_complete);
        }
        rows.insert(key, row);
        if rows.len() > limit {
            rows.pop_last();
        }
    };
    for (id, c) in &h.claims {
        visit("claim", id, &c.metadata.fields, &c.body);
    }
    for (id, c) in &h.sources {
        visit("source", id, &c.metadata.fields, &c.body);
    }
    for (id, m) in &h.records {
        visit("record", id, &m.fields, "");
    }
    for (id, m) in &h.searches {
        visit("search", id, &m.fields, "");
    }
    Ok(json!({"total":total,"matches":rows.into_values().collect::<Vec<_>>() }))
}

// Use quoted DOT labels and generated node names. Edges are the author's
// evidence groups, including unresolved citations. No HTML, URLs or prose.
pub(super) fn diagram(h: &Harness, ids: &[String]) -> Result<String> {
    ensure!(
        !ids.is_empty() && ids.len() <= 100,
        "choose 1 to 100 claims"
    );
    let mut dot = String::from("digraph evidence {\n  rankdir=LR;\n");
    let mut nodes = BTreeMap::new();
    let mut edges = 0;
    for (i, id) in ids.iter().collect::<BTreeSet<_>>().into_iter().enumerate() {
        let status = h.statuses.get(id).context("unknown claim")?;
        let label = format!(
            "{id} ({:?}{})",
            status.classification,
            if status.basis_complete {
                ""
            } else {
                ", incomplete"
            }
        );
        writeln!(
            dot,
            "  c{i} [shape=box,label={}];",
            serde_json::to_string(&label)?
        )?;
        for (group, record) in status.groups.iter() {
            edges += 1;
            ensure!(edges <= 2000, "select fewer claims");
            let next = nodes.len();
            let n = *nodes.entry(record).or_insert(next);
            if n == next {
                let label = if h.records.contains_key(record) {
                    record.to_owned()
                } else {
                    format!("{record} (missing)")
                };
                writeln!(dot, "  r{n} [label={}];", serde_json::to_string(&label)?)?;
            }
            writeln!(dot, "  r{n} -> c{i} [label=\"{group}\"];")?;
        }
    }
    dot.push('}');
    Ok(dot)
}
