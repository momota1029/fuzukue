//! A rendered chart can contain hundreds of coordinates for one change
//! to a coefficient. Match the editable function against its original
//! pgfplots expression before the generic text or TeX diff is attempted.
use super::super::super::{
    normalize::Curve,
    syntax::{command, group, opaque, option},
};
use super::{BTreeMap, Leaf, Patch};

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
enum Kind {
    Function,
    Legend,
}

fn part(s: &str) -> Option<(Kind, &str, &str)> {
    if let Some((prefix, body)) = s.split_once(r"\x -> ") {
        if prefix.contains(", graph(frame, ") {
            return Some((Kind::Function, prefix, body.strip_suffix("))")?));
        }
    }
    if s.trim_start().starts_with("text_at(align=\"start\", size=") {
        let (prefix, text) = s.split_once(", \"")?;
        let text = text.strip_suffix("\")")?;
        // A plain legend can only replace plain legend text. No new
        // commands, control symbols, comments, math or active characters.
        if text.len() <= 120
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || " .,:;()/+!?-".contains(c))
        {
            return Some((Kind::Legend, prefix, text));
        }
    }
    None
}

pub(super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
) -> Option<(String, Vec<Patch>)> {
    if !before.contains(" = plot_area(") {
        return None;
    }
    let mut edits = BTreeMap::new();
    let mut clean = String::with_capacity(after.len());
    // Pair the calls rather than their line numbers. A coauthor or the
    // local editor may have inserted an unrelated paragraph before them.
    let mut previous = before
        .split_inclusive('\n')
        .filter_map(|s| Some((s, part(s.trim_end())?)));
    for right in after.split_inclusive('\n') {
        if let Some((next, new_prefix, replacement)) = part(right.trim_end()) {
            let (left, (kind, prefix, value)) = previous.next()?;
            if kind != next || prefix != new_prefix {
                return None;
            }
            if value != replacement {
                if edits.len() >= 128
                    || edits
                        .insert((kind, value.to_owned()), replacement)
                        .is_some()
                {
                    return None;
                }
                clean.push_str(left);
                continue;
            }
        }
        clean.push_str(right);
    }
    if edits.is_empty() || previous.next().is_some() {
        return None;
    }
    let mut found = std::collections::BTreeSet::new();
    let mut patches = vec![];
    for leaf in leaves {
        let source = files.get(&leaf.path)?;
        let mut s = source.get(leaf.start..leaf.end)?;
        if !s.contains(r"\begin{axis}") {
            continue;
        }
        let mut active = false;
        while !s.is_empty() {
            if let Some(t) = s.strip_prefix(r"\begin{tikzpicture}") {
                s = t;
            } else if let Some(t) = s.strip_prefix(r"\begin{axis}") {
                active = true;
                s = option(t).map_or(t, |(_, tail)| tail);
            } else if let Some(t) = s.strip_prefix(r"\end{axis}") {
                active = false;
                s = t;
            } else if let Some(t) = opaque(s) {
                s = t;
            } else if let Some((cmd, t)) = command(s) {
                s = t;
                if !active || !matches!(cmd, "addplot" | "addlegendentry") {
                    continue;
                }
                let t = option(t).map_or(t, |(_, tail)| tail);
                let Some((raw, tail)) = group(t) else {
                    continue;
                };
                s = tail;
                let curve = if cmd == "addplot" {
                    Curve::read(raw)
                } else {
                    None
                };
                let key = match &curve {
                    Some(c) => (Kind::Function, c.code.clone()),
                    None if cmd == "addlegendentry" => (Kind::Legend, raw.to_owned()),
                    None => continue,
                };
                let Some(replacement) = edits.get(&key) else {
                    continue;
                };
                // When more than one source contains the same curve or
                // legend, it is unsafe to choose by its text alone.
                if !found.insert(key) {
                    return None;
                }
                let offset = raw.as_ptr().addr() - source.as_ptr().addr();
                let changes = if let Some(curve) = curve {
                    curve.edits(raw, replacement)?
                } else {
                    vec![(0..raw.len(), replacement.to_string())]
                };
                for (range, text) in changes {
                    patches.push(Patch {
                        path: leaf.path.clone(),
                        start: offset + range.start,
                        end: offset + range.end,
                        text,
                    });
                }
            } else {
                s = &s[s.chars().next()?.len_utf8()..];
            }
        }
    }
    (found.len() == edits.len()).then_some((clean, patches))
}
