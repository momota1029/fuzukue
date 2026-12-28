//! An exported \hyperref plus a page number can come from one call to
//! a local two-argument macro. Project its two arguments independently.
//! Only use the freshly imported map. The complete manuscript is then
//! re-imported and checked by project.rs before any write.
use super::super::super::{
    normalize::math_link_targets,
    syntax::{command, group, opaque, option},
};
use super::{BTreeMap, Leaf, Patch};
use serde_json::Value;
use std::{collections::BTreeSet, ops::Range};

#[derive(Clone)]
struct Link<'a> {
    range: Range<usize>,
    page: bool,
    key: &'a str,
    caption: &'a str,
}

fn calls(source: &str) -> Option<Vec<Link<'_>>> {
    let mut out = Vec::new();
    for (start, _) in source.match_indices(r"\mathlink(") {
        if out.len() >= 4096 {
            return None;
        }
        let tail = &source[start..source.floor_char_boundary((start + 1024).min(source.len()))];
        let tail = tail.strip_prefix(r"\mathlink(")?.trim_start();
        let paged = tail.strip_prefix("page=true,");
        let tail = paged.unwrap_or(tail).trim_start();
        let (key, tail) = tail.strip_prefix('"')?.split_once('"')?;
        let tail = tail.trim_start().strip_prefix(',')?.trim_start();
        let (caption, tail) = tail.strip_prefix('"')?.split_once('"')?;
        let tail = tail.trim_start().strip_prefix(')')?;
        let end = tail.as_ptr().addr() - source.as_ptr().addr();
        if key.is_empty()
            || caption.trim().is_empty()
            || caption.len() > 512
            || caption.contains([
                '\\', '{', '}', '$', '%', '#', '&', '^', '_', '~', '\u{e000}', '\u{e001}',
            ])
            || caption.chars().any(char::is_control)
        {
            return None;
        }
        out.push(Link {
            range: start..end,
            page: paged.is_some(),
            key,
            caption,
        });
    }
    Some(out)
}

fn safe_key(s: &str) -> bool {
    !s.is_empty() && s.len() <= 150 && s.chars().all(|c| c.is_alphanumeric() || ":-._".contains(c))
}

pub(super) fn arguments<'a>(cmd: &str, tail: &'a str) -> Option<(&'a str, &'a str, &'a str)> {
    let (key, t) = if cmd == "hyperref" {
        option(tail)?
    } else {
        group(tail)?
    };
    let (value, end) = group(t)?;
    let caption = value
        .strip_prefix(r"\text")
        .and_then(group)
        .filter(|(_, tail)| tail.is_empty())
        .map_or(value, |(c, _)| c);
    Some((key, caption, end))
}

pub(super) fn project(
    before: &str,
    after: &str,
    files: &BTreeMap<String, String>,
    leaves: &[Leaf],
    map: &Value,
) -> Option<(String, Vec<Patch>)> {
    let commands = map["project"]["math_link_commands"].as_array()?;
    let mut forms = BTreeSet::new();
    for field in commands {
        forms.insert((field[0].as_str()?, field[1].as_bool()?));
    }
    let old = calls(before)?;
    let new = calls(after)?;
    if old.len() != new.len() || old.is_empty() {
        return None;
    }
    let mut labels = BTreeMap::new();
    for (label, dest) in math_link_targets(map) {
        if let Some((name, _)) = dest {
            labels
                .entry(name)
                .and_modify(|e| *e = None)
                .or_insert(Some(label));
        }
    }
    let mut edits = vec![];
    let mut remaining = after.to_owned();
    let mut changes = vec![];
    let mut sites = BTreeMap::new();
    for (a, b) in old.iter().zip(&new).rev() {
        if a.page != b.page {
            return None;
        }
        if a.key == b.key && a.caption == b.caption {
            continue;
        }
        if !map["math"]["formulas"].as_array()?.iter().any(|r| {
            r["yu_start"]
                .as_u64()
                .is_some_and(|x| x <= a.range.start as u64)
                && r["yu_end"]
                    .as_u64()
                    .is_some_and(|x| x >= a.range.end as u64)
                && !r["reason"].is_string()
        }) {
            return None;
        }
        let from = labels.get(a.key).copied().flatten()?;
        let to = labels.get(b.key).copied().flatten()?;
        if !safe_key(from) || !safe_key(to) || changes.len() >= 2048 {
            return None;
        }
        let key = (from, a.caption, a.page);
        sites.entry(key).or_insert_with(BTreeMap::new);
        changes.push((key, a.range.clone(), to, b.caption));
        remaining.replace_range(b.range.clone(), before.get(a.range.clone())?);
    }
    if changes.is_empty() {
        return None;
    }
    // Record physical call sites. Repeated inputs can name the same site.
    let mut count = 0;
    for leaf in leaves {
        let source = files.get(&leaf.path)?;
        let mut s = source.get(leaf.start..leaf.end)?;
        while let Some(i) = s.find(['\\', '%']) {
            s = &s[i..];
            if let Some(rest) = opaque(s) {
                s = rest;
                continue;
            }
            // An input can end this leaf in the middle of its source.
            let start = leaf.end - s.len();
            let (cmd, rest) = command(s)?;
            s = rest;
            let tail = &s[..s.floor_char_boundary(s.len().min(2048))];
            for page in [false, true] {
                if !forms.contains(&(cmd, page)) {
                    continue;
                }
                let Some((key, caption, end)) = arguments(cmd, tail) else {
                    continue;
                };
                let Some(hits) = sites.get_mut(&(key.trim(), caption, page)) else {
                    continue;
                };
                let stop = end.as_ptr().addr() - source.as_ptr().addr();
                hits.insert((leaf.path.as_str(), start, stop), (key.trim(), caption));
                count += 1;
                if count > 8192 {
                    return None;
                }
            }
        }
    }
    // Two arrows may have identical captions and destinations. In that
    // case require the exact source call identified by token alignment
    // on the fresh import. Never choose by ordinal in the file.
    let mut anchors = BTreeMap::new();
    if sites.values().any(|hits| hits.len() > 1) {
        let notation = fuzukue_v3::math::Notation::on_disk(before);
        for (path, runs) in super::positions(&notation, files, leaves, map)
            .ok()?
            .commands
        {
            for [a, b, c, d] in runs {
                anchors
                    .entry((c, d))
                    .and_modify(|v| *v = None)
                    .or_insert(Some((path.clone(), a, b)));
            }
        }
    }
    for (id, range, to, text) in changes {
        let hits = sites.get(&id)?;
        let (&(path, _, _), &(key, caption)) = if hits.len() == 1 {
            hits.first_key_value()?
        } else {
            let (path, a, b) = anchors.get(&(range.start, range.end))?.as_ref()?;
            hits.get_key_value(&(path.as_str(), *a, *b))?
        };
        let source = files.get(path)?;
        for (part, replacement) in [(key, to), (caption, text)] {
            if part == replacement {
                continue;
            }
            let start = part.as_ptr().addr() - source.as_ptr().addr();
            edits.push(Patch {
                path: path.to_owned(),
                start,
                end: start + part.len(),
                text: replacement.to_owned(),
            });
        }
    }
    Some((remaining, edits))
}
