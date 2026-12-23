//! Resolve a short external-document name from an archived submission.
//! Never read a .aux or recurse through other workspaces. Accept only one
//! sibling with a matching directory and entry stem and an independent
//! inventory of all referenced labels.
use super::{command, group, opaque, Project};
use crate::bridge::migration::normalize::Catalog;
use std::collections::BTreeSet;

fn folded(name: &str) -> Option<String> {
    if name.is_empty()
        || name.len() > 100
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return None;
    }
    let key = name.replace(['-', '_'], "").to_ascii_lowercase();
    (key.len() >= 3).then_some(key)
}

fn keys<'a>(mut s: &'a str, prefix: &str) -> Option<BTreeSet<&'a str>> {
    let mut keys = BTreeSet::new();
    while let Some(index) = s.find(['%', '\\']) {
        s = &s[index..];
        if let Some(t) = opaque(s) {
            s = t;
            continue;
        }
        let (name, tail) = command(s)?;
        s = tail;
        if !matches!(
            name,
            "ref" | "eqref" | "Cref" | "cref" | "pageref" | "autoref"
        ) {
            continue;
        }
        let Some((arg, after)) = group(s.trim_start_matches('*')) else {
            continue;
        };
        for key in arg
            .split(',')
            .map(str::trim)
            .filter(|k| k.starts_with(prefix))
        {
            if key.len() > 180 || keys.len() >= 2048 {
                return None;
            }
            keys.insert(key);
        }
        s = after;
    }
    (keys.len() >= 3).then_some(keys)
}

pub(super) fn submitted(
    project: &Project,
    entry: &str,
    short: &str,
    prefix: &str,
    referring: &str,
) -> Option<String> {
    if prefix.is_empty() || prefix.len() > 64 {
        return None;
    }
    let target = folded(short.strip_suffix(".tex").unwrap_or(short))?;
    let expected = keys(referring, prefix)?;
    let (top, rest) = entry.split_once('/')?;
    let base = if rest.contains('/') { top } else { "" };
    let basename = |path: &str| path.rsplit('/').next().and_then(folded);
    let dirs = project.entries(base, false).ok()?;
    let mut matches = dirs
        .into_iter()
        .filter(|(path, dir)| *dir && basename(path).as_ref() == Some(&target));
    let (dir, _) = matches.next()?;
    if matches.next().is_some() || entry.starts_with(&format!("{dir}/")) {
        return None;
    }
    let mut candidates = project
        .entries(&dir, false)
        .ok()?
        .into_iter()
        .filter(|(path, folder)| {
            if *folder {
                return false;
            }
            let Some(stem) = path.strip_suffix(".tex") else {
                return false;
            };
            let stem = stem
                .rsplit_once(['_', '-'])
                .filter(|(_, s)| matches!(*s, "en" | "ja" | "jp"))
                .map_or(stem, |(stem, _)| stem);
            basename(stem).as_ref() == Some(&target)
        });
    let (candidate, _) = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    let source = project.tex(&candidate).ok()?;
    let mut labels = Catalog::default();
    labels.add(prefix, &source);
    let actual = labels
        .entries()
        .map(|(name, _)| name)
        .collect::<BTreeSet<_>>();
    expected.is_subset(&actual).then_some(candidate)
}
