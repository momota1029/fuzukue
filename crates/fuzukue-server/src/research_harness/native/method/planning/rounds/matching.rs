//! Read only source headers, then route metadata of matching projects.
//! Broken unrelated drafts and links do not become adoption decisions.
use super::*;
use fuzukue_cards::legacy_harness_yaml;

fn children(dir: &Path, dirs: bool) -> Result<Vec<PathBuf>> {
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Ok(vec![]);
    }
    let mut paths = Vec::new();
    for (i, item) in fs::read_dir(dir)?.enumerate() {
        ensure!(i < 10000, "too many project entries");
        let Ok(entry) = item else { continue };
        if entry
            .file_type()
            .is_ok_and(|t| if dirs { t.is_dir() } else { t.is_file() })
        {
            paths.push(entry.path())
        }
    }
    paths.sort();
    Ok(paths)
}
fn metadata(path: &Path, front: bool, left: &mut usize) -> Option<serde_yaml::Value> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let raw = bounded(path, (*left).min(1 << 20) as u64).ok()?;
    *left -= raw.len();
    let text = std::str::from_utf8(&raw).ok()?;
    let header = if front {
        let mut parts = text.splitn(3, "---");
        if !parts.next()?.trim().is_empty() {
            return None;
        }
        let h = parts.next()?;
        parts.next()?;
        h
    } else {
        text
    };
    legacy_harness_yaml(header).ok()
}

pub(super) fn discover(root: &Path, sha: &str) -> Result<(Vec<String>, Vec<Json>)> {
    let mut existing = Vec::new();
    let mut lectures = Vec::new();
    let mut left = 64 << 20;
    let mut scanned = 0usize;
    for area in ["reading", "writing"] {
        for project in children(&root.join(area), true)? {
            let mut matched = false;
            for path in children(&project.join("src"), false)? {
                if path.extension().is_none_or(|s| s != "md") {
                    continue;
                }
                scanned += 1;
                ensure!(scanned <= 20000 && left > 0, "too many local source cards");
                if metadata(&path, true, &mut left).is_some_and(|v| {
                    v["sha256"].as_str() == Some(sha)
                        && (area == "reading" || v["kind"].as_str() == Some("source"))
                }) {
                    matched = true;
                    break;
                }
            }
            if !matched {
                continue;
            }
            let name = relative(root, &project)?;
            if area == "reading" {
                existing.push(name.to_owned());
                continue;
            }
            for path in children(&project.join("route"), true)? {
                let Some(route) = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|id| ID.is_match(id))
                else {
                    continue;
                };
                let Some(v) = metadata(&path.join("route.yaml"), false, &mut left) else {
                    continue;
                };
                if v["order"].as_str() != Some("strict") || !v["textbook"].is_mapping() {
                    continue;
                }
                let mut entry = json!({"project":name,"route":route});
                let exists = |file: &str| {
                    path.join(file)
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file())
                };
                if v["textbook"]["prerequisites"].as_bool() == Some(true) {
                    entry["prerequisites"] = json!(if exists("prerequisites.yaml") {
                        "textbook --prerequisites"
                    } else {
                        "missing"
                    });
                }
                if !v["textbook"]["paper"].is_null() && exists("excerpts.yaml") {
                    entry["excerpts"] = json!("excerpt --plan");
                }
                lectures.push(entry);
                ensure!(lectures.len() <= 2000, "too many lecture candidates");
            }
        }
    }
    Ok((existing, lectures))
}
