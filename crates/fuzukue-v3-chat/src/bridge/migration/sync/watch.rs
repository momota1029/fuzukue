//! Cheap subscription for editor file watchers. A notification only checks
//! files already named by a migration, including awaited inputs. No
//! Yulang or TeX is started.
//! A later write always rebuilds the correspondence from the chosen entry.
pub(super) mod cache;
use super::super::book::Waiting;
use super::{files, project_component, stamp, Batch, Project, Result, Value};
use crate::bridge::skill_style_asset;
use anyhow::{ensure, Context};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

// The pair can move to a different directory or be opened with a different
// editor workspace root. Rebase only the prefix shared with the old entry.
fn relocated(old: &str, entry: &str, path: &str) -> Option<String> {
    if ![old, entry]
        .iter()
        .all(|s| s.split('/').all(project_component))
    {
        return None;
    }
    if !path.split('/').all(project_component) {
        // A skill asset is relative to the original workspace root.
        // Never transplant a hidden path to a different workspace prefix.
        return (old == entry && skill_style_asset(path)).then(|| path.to_owned());
    }
    let mut a = old.split('/').collect::<Vec<_>>();
    let mut b = entry.split('/').collect::<Vec<_>>();
    if a.last() != b.last() {
        return None;
    }
    while !a.is_empty() && a.last() == b.last() {
        a.pop();
        b.pop();
    }
    let input = path.split('/').collect::<Vec<_>>();
    b.extend_from_slice(input.strip_prefix(&a[..])?);
    Some(b.join("/"))
}

// A coauthor can add a new \input before its file. Preserve the existing
// draft if this could actually be a lost or renamed chapter. Compare the
// freshly imported dependencies, not just the files still present on disk.
pub(super) fn keeps_sources(previous: &Value, incoming: &Value, entry: &str) -> bool {
    let map = &previous["project"];
    let Some(current) = incoming["project"]["inputs"].as_object() else {
        return false;
    };
    let Some(old) = map["entry"].as_str() else {
        // A plain one-file import has no project manifest.
        return !map.is_object()
            && previous["origin"]["path"].as_str() == Some(entry)
            && current.contains_key(entry);
    };
    map["inputs"].as_object().is_some_and(|files| {
        files.contains_key(old)
            && files.keys().all(|key| {
                relocated(old, entry, key).is_some_and(|path| current.contains_key(&path))
            })
    })
}

pub(super) fn recorded<'a>(
    entry: &str,
    previous: &'a Value,
) -> Result<(&'a str, BTreeMap<String, String>)> {
    let origin = &previous["origin"];
    let map = &previous["project"];
    let old = map["entry"]
        .as_str()
        .or_else(|| origin["path"].as_str())
        .context("移行元の情報がありません")?;
    let mut known = BTreeMap::<String, String>::new();
    if map.is_object() {
        for field in ["inputs", "media"] {
            if let Some(files) = map.get(field) {
                for (name, hash) in
                    serde_json::from_value::<BTreeMap<String, String>>(files.clone())?
                {
                    let path = relocated(old, entry, &name).context(
                        "参照先が作業フォルダの外です。親フォルダを開いて同期してください",
                    )?;
                    known.insert(path, hash);
                }
            }
        }
    } else {
        known.insert(
            entry.to_owned(),
            origin["revision"]
                .as_str()
                .context("原本の情報がありません")?
                .to_owned(),
        );
    }
    ensure!(
        known.contains_key(entry) && known.len() <= 4096,
        "入力の記録が不正です"
    );
    Ok((old, known))
}

pub(super) fn status(
    project: &Project,
    entry: &str,
    draft: &str,
    previous: &Value,
    batch: &Batch,
) -> Result<Value> {
    let (old, mut known) = recorded(entry, previous)?;
    let map = &previous["project"];
    // A missing dependency at import time is different from a previously
    // used file being deleted. Notify only when the former appears, and
    // include its revision in the follow ticket just like a regular input.
    let mut awaited = BTreeSet::new();
    for name in Waiting::from_map(project, old, map).paths {
        if let Some(path) = relocated(old, entry, &name) {
            if known.contains_key(&path) || batch.pins.contains_key(&path) {
                continue;
            }
            match project.attachment(&path) {
                Ok(p) if p.is_file() => {
                    known.insert(path, String::new());
                }
                Err(e)
                    if e.downcast_ref::<std::io::Error>()
                        .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) =>
                {
                    awaited.insert(path);
                }
                _ => (),
            }
        }
    }
    let mut changed = Vec::new();
    let mut missing = Vec::new();
    let mut total = 0usize;
    let mut revisions = BTreeMap::new();
    for (path, revision) in &known {
        // Never trust digests, file types or paths from a received map
        // as authority to read outside the project or select a write.
        let Ok(bytes) = files::input(project, path) else {
            missing.push(path);
            continue;
        };
        total += bytes.len();
        ensure!(total <= 192 << 20, "同期用の入力が大きすぎます");
        let actual = stamp(bytes);
        if &actual != revision {
            changed.push(path);
        }
        revisions.insert(path, actual);
    }
    let saved = previous["sync"]["revision"]
        .as_str()
        .or_else(|| previous["draft"]["revision"].as_str());
    let local = batch.pins[draft].as_deref() != saved;
    let inputs = known
        .keys()
        .chain(batch.pins.keys())
        .chain(&awaited)
        .collect::<Vec<_>>();
    let version = stamp(serde_json::to_vec(&(&batch.pins, &revisions, &missing))?);
    Ok(json!({
        "status":"tracked", "entry":entry, "draft":draft, "inputs":inputs, "files":[],
        "changed":changed, "missing":missing, "local":local, "version":version
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_paths_are_relative_to_the_new_workspace() {
        for (old, new, key, result) in [
            (
                "src/a/main.tex",
                "a/main.tex",
                "src/a/part.tex",
                Some("a/part.tex"),
            ),
            (
                "a/main.tex",
                "paper/a/main.tex",
                "shared/b.tex",
                Some("paper/shared/b.tex"),
            ),
            ("a/main.tex", "main.tex", "shared/b.tex", None),
            ("main.tex", "main.tex", "../other.tex", None),
            ("main.tex", "main.tex", "/a/other.tex", None),
            ("main.tex", "wrong.tex", "a/other.tex", None),
            (
                "main.tex",
                "main.tex",
                ".agents/skills/talk/assets/tex/colors.def",
                Some(".agents/skills/talk/assets/tex/colors.def"),
            ),
            (
                "main.tex",
                "paper/main.tex",
                ".agents/skills/talk/assets/a.sty",
                None,
            ),
            (
                "main.tex",
                "main.tex",
                ".agents/skills/talk/secret.sty",
                None,
            ),
            (
                "main.tex",
                "main.tex",
                ".agents/skills/talk/assets/../secret.sty",
                None,
            ),
            (
                "main.tex",
                "main.tex",
                ".agents/skills/talk/assets/.secret.sty",
                None,
            ),
            (
                "main.tex",
                "main.tex",
                ".agents/skills/talk/assets/a.tex",
                None,
            ),
        ] {
            assert_eq!(relocated(old, new, key).as_deref(), result);
        }
    }
}
