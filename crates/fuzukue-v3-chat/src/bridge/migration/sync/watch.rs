//! Cheap subscription for editor file watchers. A notification only checks
//! files already named by a valid migration. No Yulang or TeX is started.
//! A later write always rebuilds the correspondence from the chosen entry.
pub(super) mod cache;
use super::{files, project_component, stamp, Batch, Project, Result, Value};
use anyhow::{ensure, Context};
use serde_json::json;
use std::collections::BTreeMap;

// The pair can move to a different directory or be opened with a different
// editor workspace root. Rebase only the prefix shared with the old entry.
fn relocated(old: &str, entry: &str, path: &str) -> Option<String> {
    if ![old, entry, path]
        .iter()
        .all(|s| s.split('/').all(project_component))
    {
        return None;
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

pub(super) fn status(
    project: &Project,
    entry: &str,
    draft: &str,
    previous: &Value,
    batch: &Batch,
) -> Result<Value> {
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
    let inputs = known.keys().chain(batch.pins.keys()).collect::<Vec<_>>();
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
        ] {
            assert_eq!(relocated(old, new, key).as_deref(), result);
        }
    }
}
