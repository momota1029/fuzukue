//! A flattened table may have few matches with its TeX source. Use the
//! fresh importer's formula spans for literal variable edits. The
//! projected change must still pass the full re-import in project.rs.
use super::{tokens, BTreeMap, Correspondence, DiffOp, Leaf, Patch, Token};
use serde_json::Value;

fn number(value: &Value) -> Option<usize> {
    value.as_u64()?.try_into().ok()
}

// A save can strip trailing spaces, replace CRLF or remove a final
// blank line. The importer records offsets in the *original* bytes.
// Walk both texts without allocating a second, normalized manuscript.
fn changed_letter(before: &str, after: &str) -> Option<(usize, char)> {
    let mut other = after.trim_ascii_end().lines();
    let mut offset = 0;
    let mut change = None;
    for line in before.trim_ascii_end().split_inclusive('\n') {
        let old = line.trim_ascii_end().as_bytes();
        let new = other.next()?.trim_ascii_end().as_bytes();
        if old != new {
            if change.is_some() || old.len() != new.len() {
                return None;
            }
            let i = old.iter().zip(new).position(|(a, b)| a != b)?;
            if !old[i].is_ascii_alphabetic()
                || !new[i].is_ascii_alphabetic()
                || old[i + 1..] != new[i + 1..]
            {
                return None;
            }
            change = Some((offset + i, char::from(new[i])));
        }
        offset += line.len();
    }
    if other.next().is_some() {
        return None;
    }
    change
}

pub(super) fn variable(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    map: &Value,
) -> Option<Patch> {
    let (byte, replacement) = changed_letter(before, after)?;
    project(before, byte, replacement, files, leaves, map)
}

// A save can also include changes outside this equation. Diff offsets
// are relative to the imported body, while the map uses the full file.
// Resolve bytes in the old text even if earlier edits moved the new token.
pub(super) fn in_diff(
    document: &str,
    body_start: usize,
    old: &[Token<'_>],
    view: &Correspondence<'_>,
    op: DiffOp,
    map: &Value,
) -> Option<Patch> {
    let ([from], [to]) = (&old[op.old_range()], &view.new[op.new_range()]) else {
        return None;
    };
    let letter =
        |t: &Token<'_>| t.math && t.value.len() == 1 && t.value.as_bytes()[0].is_ascii_alphabetic();
    if !letter(from) || !letter(to) {
        return None;
    }
    project(
        document,
        body_start + from.offset,
        char::from(to.value.as_bytes()[0]),
        view.files,
        view.leaves,
        map,
    )
}

fn project(
    before: &str,
    byte: usize,
    replacement: char,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    map: &Value,
) -> Option<Patch> {
    let old = before.get(byte..byte + 1)?;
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
            text: replacement.to_string(),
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

#[test]
fn keep_original_byte_offset_when_an_editor_trims_lines_on_save() {
    let raw = "式の説明  \r\n\r\n項 │ $ cal(P) $ \t\r\n終わり\r\n\r\n";
    let tidy = "式の説明\n\n項 │ $ cal(Z) $\n終わり\n";
    assert_eq!(
        changed_letter(raw, tidy),
        Some((raw.find('P').unwrap(), 'Z'))
    );
    assert_eq!(
        changed_letter(tidy, raw),
        Some((tidy.find('Z').unwrap(), 'P'))
    );
    for other in [
        tidy.replace('Z', "P"),
        tidy.replace("cal", "Cal"),
        tidy.replace("項 ", "項"),
        tidy.replace("\n\n", "\n"),
        tidy.replace("終わり", "終えり"),
        tidy.replace('Z', "9"),
        format!("{tidy}追記"),
    ] {
        assert_eq!(changed_letter(raw, &other), None);
    }
}

#[test]
fn find_several_variables_after_a_prose_edit_in_the_same_save() {
    use serde_json::json;
    let header = "---\n名前\n...\n";
    let first = "$ cal(P) $";
    let second = "$ cal(Q) $";
    let before = format!("{header}ここにある表。   \n値 │ {first} │ {second}\n");
    let after = format!("{header}ここにある新しい表。\n値 │ $ cal(X) $ │ $ cal(Y) $\n");
    let path = String::from("表.tex");
    let source = r"ここにある表。 値 & $\mathcal P$ & $\mathcal{Q}$";
    let files = BTreeMap::from([(path.clone(), source.to_owned())]);
    let leaves = [Leaf {
        path,
        start: 0,
        end: source.len(),
    }];
    let formula = |ink: &str, tex: &str| {
        let pos = before.find(ink).unwrap();
        let start = source.find(tex).unwrap();
        json!({"kind":"inline","item":0,"start":start,"end":start+tex.len(),
            "yu_start":pos,"yu_end":pos+ink.len()})
    };
    let map = json!({
        "items":[{"start":0,"original":source}],
        "math":{"formulas":[formula(first,r"$\mathcal P$"),formula(second,r"$\mathcal{Q}$")]}
    });
    let changes = super::transfer(&before, &after, &files, &leaves, false, &map).unwrap();
    assert_eq!(changes.len(), 3);
    let mut actual = source.to_owned();
    for patch in changes.iter().rev() {
        assert_eq!(patch.path, "表.tex");
        actual.replace_range(patch.start..patch.end, &patch.text);
    }
    assert_eq!(
        actual,
        r"ここにある新しい表。 値 & $\mathcal X$ & $\mathcal{Y}$"
    );
    for invalid in [
        after.replace("cal(Y)", "cal(dot)"),
        after.replace("cal(X)", "cal(XX)"),
    ] {
        assert!(super::transfer(&before, &invalid, &files, &leaves, false, &map).is_err());
    }
}
