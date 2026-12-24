//! A flattened table may have few matches with its TeX source. Use the
//! fresh importer's formula span for a single literal variable. The
//! projected change must still pass the full re-import in project.rs.
use super::{tokens, BTreeMap, Leaf, Patch};
use serde_json::Value;

fn number(value: &Value) -> Option<usize> {
    value.as_u64()?.try_into().ok()
}

pub(super) fn variable(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    map: &Value,
) -> Option<Patch> {
    if before.len() != after.len() {
        return None;
    }
    let byte = before
        .bytes()
        .zip(after.bytes())
        .position(|(a, b)| a != b)?;
    if !before.as_bytes()[byte].is_ascii_alphabetic()
        || !after.as_bytes()[byte].is_ascii_alphabetic()
        || before[byte + 1..] != after[byte + 1..]
    {
        return None;
    }
    let old = &before[byte..byte + 1];
    let formula = map["math"]["formulas"].as_array()?.iter().find(|row| {
        number(&row["yu_start"]).is_some_and(|start| start <= byte)
            && number(&row["yu_end"]).is_some_and(|end| byte < end)
    })?;
    if formula["kind"] != "inline" {
        return None;
    }
    let start = number(&formula["yu_start"])?;
    let ink = before.get(start..number(&formula["yu_end"])?)?;
    let item = map["items"].get(number(&formula["item"])?)?;
    let base = number(&item["start"])?;
    let span = number(&formula["start"])?.checked_sub(base)?
        ..number(&formula["end"])?.checked_sub(base)?;
    let tex = item["original"].as_str()?.get(span)?;
    // Only take a whole letter in math, never part of a control word.
    let sole = |text: &str, is_tex: bool| {
        if text.len() > 4096
            || !text.starts_with('$')
            || !text.ends_with('$')
            || text.matches('$').count() != 2
            || text.contains(['%', '\n', '\r'])
        {
            return None;
        }
        let parts = tokens(text, is_tex).ok()?;
        let mut candidates = parts.iter().filter(|t| t.math && t.value == old);
        let offset = candidates.next()?.offset;
        candidates.next().is_none().then_some(offset)
    };
    if sole(ink, false)? + start != byte {
        return None;
    }
    let offset = sole(tex, true)?;
    let mut found = None;
    for (path, source) in files {
        let Some(at) = source.find(tex) else { continue };
        if found.is_some()
            || source[at + 1..].contains(tex)
            || source[..at].ends_with(['\\', '$'])
            || source[..at].rsplit('\n').next()?.contains('%')
            || source[at + tex.len()..].starts_with('$')
            || !leaves
                .iter()
                .any(|leaf| leaf.path == *path && leaf.start <= at && at + tex.len() <= leaf.end)
        {
            return None;
        }
        found = Some(Patch {
            path: path.clone(),
            start: at + offset,
            end: at + offset + 1,
            text: after[byte..byte + 1].into(),
        });
    }
    found
}

#[test]
fn variables_respect_control_words_byte_offsets_and_ambiguous_formulas() {
    use serde_json::json;
    let before = "項 │ $ cal(P)_lambda^star $";
    let after = before.replace("cal(P)", "cal(Z)");
    let source = "表の項 & $\\mathcal P_\\lambda^\\star$";
    let example = |text: &str, raw: &str, start: usize, end: usize| {
        let map = json!({
           "items": [{"start": 13,"original":raw}],
           "math":{"formulas":[{"kind":"inline","item":0,"start":13,"end":13+raw.len(),
             "yu_start":before.find('$').unwrap(),"yu_end":before.len()}]}
        });
        let path = "節.tex".to_owned();
        let files = BTreeMap::from([(path.clone(), text.to_owned())]);
        variable(before, &after, &files, &[Leaf { path, start, end }], &map)
    };
    let raw = &source[source.find('$').unwrap()..];
    let edit = example(source, raw, 0, source.len()).unwrap();
    assert_eq!(edit.start, source.find('P').unwrap());
    assert_eq!(edit.end, edit.start + 1);
    assert_eq!(edit.text, "Z");
    assert!(example(source, raw, source.find('P').unwrap(), source.len()).is_none());
    for text in [source.repeat(2), format!("%{source}"), format!("${raw}$")] {
        assert!(example(&text, raw, 0, text.len()).is_none());
    }
    for text in [r"$\P$", r"$\mathcal{P}_P$", r"$\mathcal Q$"] {
        assert!(example(text, text, 0, text.len()).is_none());
    }
}
