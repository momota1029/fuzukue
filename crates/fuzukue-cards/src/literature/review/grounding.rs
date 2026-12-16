//! An editorial cross-check, never an automatic evidence or approval decision.
//! Compare only cited support fields and report positions, never the source text.
use super::*;

static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?x) \[\[[^\]\n]*\]\] | [A-Za-z][A-Za-z0-9_]* | [-+−]?[0-9]+(?:\.[0-9]+)?(?:[eE][-+]?[0-9]+)?(?:[\t\x20]*(?:%|°|(?:mm|cm|km|ms|kg|m|s)\b))?"
).unwrap()
});

fn tokens(text: &str) -> impl Iterator<Item = (usize, String)> + '_ {
    TOKENS.find_iter(text).filter_map(|m| {
        let word = m.as_str();
        if word.starts_with("[[") || word.len() > 128 {
            return None;
        }
        if word.as_bytes()[0].is_ascii_alphabetic()
            && (word.len() < 3
                || !word
                    .bytes()
                    .skip(1)
                    .any(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
        {
            return None;
        }
        Some((
            m.start(),
            word.replace([' ', '\t'], "")
                .replace('−', "-")
                .to_ascii_lowercase(),
        ))
    })
}

fn collect(value: &Value, seen: &mut BTreeSet<String>, left: &mut usize) -> Result<()> {
    match value {
        Value::Sequence(list) => {
            for entry in list {
                collect(entry, seen, left)?
            }
        }
        Value::Mapping(fields) => {
            for (key, item) in fields {
                if !matches!(
                    key.as_str(),
                    Some(
                        "id" | "src"
                            | "doi"
                            | "url"
                            | "path"
                            | "note"
                            | "status"
                            | "date"
                            | "hit"
                            | "search"
                            | "same_data_as"
                    )
                ) {
                    collect(item, seen, left)?;
                }
            }
        }
        Value::String(s) => {
            *left = left
                .checked_sub(s.len())
                .context("support text budget exceeded")?;
            for (_, token) in tokens(s) {
                seen.insert(token);
                ensure!(seen.len() <= 100_000, "too many distinct tokens");
            }
        }
        Value::Number(n) => {
            *left = left.checked_sub(16).context("support budget exceeded")?;
            seen.insert(n.to_string());
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn report(h: &Harness, ids: &[String]) -> Result<Json> {
    ensure!((1..=64).contains(&ids.len()), "select 1 to 64 claims");
    let mut unique = BTreeSet::new();
    let mut rows = Vec::new();
    let mut left = 8 * 1024 * 1024usize;
    for id in ids {
        ensure!(unique.insert(id), "repeated claim");
        let card = h.claims.get(id).context("unknown claim")?;
        let groups = &h.statuses[id].groups;
        let mut seen = BTreeSet::new();
        let mut unresolved = 0;
        let mut included = BTreeSet::new();
        for record in &groups.supports {
            if !included.insert(record) {
                continue;
            }
            if let Some(entry) = h.records.get(record) {
                for (key, value) in &entry.fields {
                    if matches!(
                        key.as_str(),
                        Some(
                            "text"
                                | "finding"
                                | "findings"
                                | "result"
                                | "results"
                                | "quote"
                                | "value"
                                | "outcome"
                                | "evidence"
                                | "summary"
                                | "statement"
                                | "excerpt"
                                | "description"
                        )
                    ) {
                        collect(value, &mut seen, &mut left)?;
                    }
                }
            } else {
                unresolved += 1;
            }
        }
        let mut count = 0;
        let mut positions = Vec::new();
        for (pos, term) in tokens(&card.body) {
            if !seen.contains(&term) {
                count += 1;
                if positions.len() < 32 {
                    positions.push(pos);
                }
            }
        }
        rows.push(
            json!({"claim":id,"supports":included.len(),"unresolved":unresolved,
            "counterevidence":groups.against.len(),"unmatched":count,"byte_offsets":positions}),
        );
    }
    Ok(json!({"claims":rows,"review_required":true}))
}
