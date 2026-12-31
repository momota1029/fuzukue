//! A flattened table may have few matches with its TeX source. Use the
//! fresh importer's formula spans for literal variable edits. The
//! projected change must still pass the full re-import in project.rs.
use super::super::super::syntax::sized_operand;
use super::{tokens, BTreeMap, Correspondence, DiffOp, Leaf, Patch, Token};
use serde_json::Value;

fn number(value: &Value) -> Option<usize> {
    value.as_u64()?.try_into().ok()
}

// The independent printer writes the implicit space of \min_i\big(
// as \min_{i}\,\bigl(. A change to that single space belongs to the
// size command in the source. Require the same literal opening mark on
// all three sides and an adjacent operator in the same original file.
pub(super) fn operand_gap(
    old: &[Token<'_>],
    reverse: &Correspondence<'_>,
    change: DiffOp,
) -> Option<Patch> {
    let before = change.old_range();
    let after = change.new_range();
    let add = match (&old[before.clone()], &reverse.new[after.clone()]) {
        ([], [t]) if t.value == r"\," => true,
        ([t], []) if t.value == r"\," && reverse.hits[before.start].is_none() => false,
        _ => return None,
    };
    let [size, mark, ..] = old.get(before.end..)? else {
        return None;
    };
    let [next, opening, ..] = reverse.new.get(after.end..)? else {
        return None;
    };
    if size.value != next.value
        || mark.value != opening.value
        || !matches!(
            mark.value,
            "(" | "[" | r"\{" | r"\langle" | r"\lfloor" | r"\lceil"
        )
    {
        return None;
    }
    let plain = size.value.strip_suffix('l')?;
    let index = reverse.hits[before.end + 1]?.checked_sub(1)?;
    let original = reverse.raw[index];
    let delimiter = reverse.raw[index + 1];
    if delimiter.leaf != original.leaf
        || delimiter.value != mark.value
        || original.value != if add { size.value } else { plain }
    {
        return None;
    }
    let path = &reverse.leaves[original.leaf].path;
    let source = reverse.files.get(path)?;
    let adjacent = reverse.raw[..index]
        .iter()
        .rev()
        .take_while(|t| t.leaf == original.leaf && !matches!(t.value, "$" | "$$" | "&" | r"\\"))
        .any(|t| {
            t.value.strip_prefix('\\').is_some_and(|cmd| {
                sized_operand(cmd, &source[t.end()..original.end()], None) == Some(0)
            })
        });
    adjacent.then(|| Patch {
        path: path.clone(),
        start: original.offset,
        end: original.end(),
        text: if add { plain } else { size.value }.to_owned(),
    })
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
    let start = number(&formula["yu_start"])?;
    let ink = before.get(start..number(&formula["yu_end"])?)?;
    let item = map["items"].get(number(&formula["item"])?)?;
    let base = number(&item["start"])?;
    let span = number(&formula["start"])?.checked_sub(base)?
        ..number(&formula["end"])?.checked_sub(base)?;
    let tex = item["original"].as_str()?.get(span)?;
    match formula["kind"].as_str()? {
        "equation" | "display" => {
            return display(ink, byte - start, tex, replacement, files, leaves);
        }
        "inline" => {}
        _ => return None,
    }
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

// A displayed equation in the map may have flattened TeX line endings,
// indentation and tabs. Match the complete token sequence inside one
// literal delimiter pair. Patch one byte of the original, never the
// normalized snapshot. The normal roundtrip check still has to succeed.
fn display(
    ink: &str,
    byte: usize,
    tex: &str,
    replacement: char,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
) -> Option<Patch> {
    if ink.len().max(tex.len()) > 4096 || tex.contains(['%', '\u{e000}']) {
        return None;
    }
    let old = ink.get(byte..byte + 1)?;
    let body = ink.strip_prefix("$$")?.strip_suffix("$$")?;
    let body = if body.starts_with(':') {
        body.split_once('\n')?.1
    } else {
        body
    };
    let only = |ts: &[Token<'_>]| {
        let mut hit = None;
        let mut iter = ts.iter().enumerate();
        while let Some((i, token)) = iter.next() {
            if token.value == r"\label" {
                // A label such as eq:x is part of the matching context,
                // but the x inside it is never the variable to edit.
                if iter.next()?.1.value != "{" {
                    return None;
                }
                loop {
                    match iter.next()?.1.value {
                        "}" => break,
                        "{" => return None,
                        _ => {}
                    }
                }
            } else if token.value == old && hit.replace((i, token.offset)).is_some() {
                return None;
            }
        }
        hit
    };
    if ink.len() - 2 - body.len() + only(&tokens(body, false).ok()?)?.1 != byte {
        return None;
    }
    let numbered = (r"\begin{equation}", r"\end{equation}");
    let bracket = (r"\[", r"\]");
    let dollars = ("$$", "$$");
    let star = (r"\begin{equation*}", r"\end{equation*}");
    let (open, close) = [numbered, bracket, dollars, star]
        .into_iter()
        .find(|(a, b)| tex.starts_with(a) && tex.ends_with(b))?;
    let inner = tex.strip_prefix(open)?.strip_suffix(close)?;
    let expected = tokens(inner, true).ok()?;
    let (index, _) = only(&expected)?;
    let mut found = None;
    for leaf in leaves {
        let source = files.get(&leaf.path)?;
        let active = source.get(leaf.start..leaf.end)?;
        // The importer spells an unnumbered equation as \[ ... \].
        for (left, right) in [(open, close)]
            .into_iter()
            .chain(((open, close) == bracket).then_some(star))
        {
            for (at, _) in active.match_indices(left) {
                let first = at + left.len();
                let limit = active.floor_char_boundary(first + 8192 + right.len());
                let Some((raw, _)) = active[first..limit].split_once(right) else {
                    continue;
                };
                if raw.contains('%')
                    || source[..leaf.start + at].ends_with('\\')
                    || source[..leaf.start + at].rsplit('\n').next()?.contains('%')
                {
                    continue;
                }
                let actual = tokens(raw, true).ok()?;
                if !actual
                    .iter()
                    .map(|t| t.value)
                    .eq(expected.iter().map(|t| t.value))
                {
                    continue;
                }
                if found.is_some() {
                    return None;
                }
                let start = leaf.start + first + actual[index].offset;
                found = Some(Patch {
                    path: leaf.path.clone(),
                    start,
                    end: start + 1,
                    text: replacement.to_string(),
                });
            }
        }
    }
    found
}

#[test]
fn display_letters_match_literal_delimiters_and_keep_source_spacing() {
    let ink = "$$:eq_x\n        x^2=2 dot 2.\n    $$";
    let mapped = r"\begin{equation}\label{eq:x}  x^2=2 \cdot 2. \end{equation}";
    let original = "\\begin{equation}\\label{eq:x}\r\n\t x^2 = 2 \\cdot 2.\r\n\\end{equation}";
    let project = |source: &str, formula: &str, tex: &str| {
        let path = "part.tex".to_owned();
        let files = BTreeMap::from([(path.clone(), source.to_owned())]);
        let leaf = Leaf {
            path,
            start: 0,
            end: source.len(),
        };
        display(
            formula,
            formula.find("x^").unwrap(),
            tex,
            't',
            &files,
            &[leaf],
        )
    };
    let hit = project(original, ink, mapped).unwrap();
    assert_eq!(hit.start, original.find("x^").unwrap());
    assert_eq!(hit.end, hit.start + 1);
    assert_eq!(hit.text, "t");
    for source in [
        format!("%{original}"),
        original.repeat(2),
        original.replace("x^", "\\x^"),
    ] {
        assert!(project(&source, ink, mapped).is_none());
    }
    let plain = "$$ x^2=4 $$";
    for (source, tex) in [
        (r"\[ x^2 = 4 \]", r"\[x^2=4\]"),
        (r"\begin{equation*} x^2 = 4 \end{equation*}", r"\[x^2=4\]"),
        ("$$ x^2=4 $$", "$$x^2=4$$"),
    ] {
        assert_eq!(
            project(source, plain, tex).unwrap().start,
            source.find("x^").unwrap()
        );
    }
    assert!(project("$$x^2=x$$", "$$ x^2=x $$", "$$x^2=x$$").is_none());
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
