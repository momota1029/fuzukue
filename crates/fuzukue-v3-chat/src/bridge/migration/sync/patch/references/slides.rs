//! Project the link switch onto the original reference. The Beamer
//! printer may emit a wrapper even when the author wrote just \pageref.
//! Never apply that structural diff to a different occurrence.
use super::super::{align, lex, source_tokens, BTreeMap, Leaf, Patch};
use super::{anchors, command, group, option};
use serde_json::Value;
use std::ops::Range;

struct Number<'a> {
    range: Range<usize>,
    key: &'a str,
    page: bool,
    linked: bool,
}

fn numbers(text: &str) -> impl Iterator<Item = Number<'_>> {
    text.match_indices('\\').filter_map(|(start, _)| {
        let fragment = &text[start..text.floor_char_boundary((start + 320).min(text.len()))];
        let (cmd, args) = fragment.split_once(':')?;
        let (page, linked) = match cmd {
            r"\ref" | r"\number_ref" => (false, true),
            r"\plain_ref" => (false, false),
            r"\page_ref" => (true, true),
            r"\page_number" => (true, false),
            _ => return None,
        };
        let (key, tail) = args.split_once(';')?;
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        Some(Number {
            range: start..start + fragment.len() - tail.len(),
            key,
            page,
            linked,
        })
    })
}

fn switch(raw: &str, page: bool, linked: bool) -> Option<String> {
    let expected = if page { "pageref" } else { "ref" };
    let (cmd, args) = command(raw)?;
    if cmd == "hyperref" {
        // Removing the outer link is safe only for the same bare starred
        // number matched by linked_number. Preserve its exact spelling.
        let link = super::linked_number(args)?;
        let (_, tail) = option(args)?;
        let (inner, _) = group(tail)?;
        return (!linked
            && link.end.is_empty()
            && !raw.contains('%')
            && command(inner.trim())?.0 == expected)
            .then(|| inner.to_owned());
    }
    if cmd != expected {
        return None;
    }
    if !linked {
        return (!args.trim_start().starts_with('*')).then(|| format!(r"\{cmd}*{args}"));
    }
    let (left, right) = args.split_once('*')?;
    if !left.trim().is_empty() {
        return None;
    }
    if page {
        // In Beamer removing the star alone does not make a live link.
        let (label, rest) = group(right)?;
        if !rest.is_empty()
            || label.is_empty()
            || !label
                .chars()
                .all(|c| c.is_alphanumeric() || ":._-+".contains(c))
        {
            return None;
        }
        Some(format!(r"\hyperref[{label}]{{{raw}}}"))
    } else {
        Some(format!(r"\ref{left}{right}"))
    }
}

pub(in super::super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    map: &Value,
) -> Option<(String, Vec<Patch>)> {
    if ![r"\plain_ref:", r"\page_number:"]
        .iter()
        .any(|cmd| before.contains(cmd) || after.contains(cmd))
        || !map["items"]
            .as_array()?
            .iter()
            .any(|item| item["kind"] == "frame")
    {
        return None;
    }
    let mut changes = BTreeMap::new();
    let mut next = numbers(after);
    for old in numbers(before) {
        let new = next.next()?;
        if old.page != new.page {
            return None;
        }
        if old.linked != new.linked {
            if old.key != new.key || changes.len() >= 2048 {
                return None;
            }
            changes.insert((old.range.start, old.range.end), new);
        }
    }
    if changes.is_empty() || next.next().is_some() {
        return None;
    }
    // Match literal keys in the full document. The looser preview matcher
    // is for navigation only. The project also checks the full reimport.
    let body = before.split_once("\n...\n")?.1;
    let mut output = Vec::new();
    lex(body, before.len() - body.len(), 0, false, &mut output).ok()?;
    let (input, _) = source_tokens(files, leaves).ok()?;
    let pairs = align::pairs(&input, &output).ok()?;
    let mut sites = BTreeMap::new();
    anchors(
        files,
        leaves,
        map,
        (&input, &output),
        before,
        &pairs,
        |i, [a, b, c, d]| {
            if changes.contains_key(&(c, d)) {
                let site = (&leaves[i].path, a, b);
                sites
                    .entry((c, d))
                    .and_modify(|old| {
                        if *old != Some(site) {
                            *old = None;
                        }
                    })
                    .or_insert(Some(site));
            }
        },
    );
    let mut remaining = after.to_owned();
    let mut edits = vec![];
    for ((c, d), new) in changes.into_iter().rev() {
        let (path, start, end) = sites.get(&(c, d)).copied().flatten()?;
        let text = switch(files.get(path)?.get(start..end)?, new.page, new.linked)?;
        edits.push(Patch {
            path: path.clone(),
            start,
            end,
            text,
        });
        remaining.replace_range(new.range, before.get(c..d)?);
    }
    Some((remaining, edits))
}

#[test]
fn only_an_unambiguous_bare_number_can_lose_its_link() {
    for raw in [
        r"\hyperref[left]{\pageref*{right}}",
        r"\hyperref[left]{p.~\pageref*{left}}",
        r"\hyperref[left]{\ref*{left}}",
        "\\hyperref[left]% keep\n{\\pageref*{left}}",
    ] {
        assert_eq!(switch(raw, true, false), None, "{raw}");
    }
    let bare = r"\pageref* {fr:next}";
    let linked = switch(bare, true, true).unwrap();
    assert_eq!(linked, r"\hyperref[fr:next]{\pageref* {fr:next}}");
    assert_eq!(switch(&linked, true, false).as_deref(), Some(bare));
    assert_eq!(switch(r"\pageref*{\dynamic}", true, true), None);
}
