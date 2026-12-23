//! Match a moved submission to a uniquely identifiable bibliography
//! of the same work. Never search unrelated folders or guess from a
//! single common author/year key.
use super::super::syntax::option;
use super::{bibliography, command, group, opaque, Book, Project, Result};
use std::collections::BTreeSet;

fn citations(mut tex: &str) -> Option<BTreeSet<&str>> {
    let mut keys = BTreeSet::new();
    while !tex.is_empty() {
        if let Some(t) = opaque(tex) {
            tex = t;
        } else if let Some((cmd, t)) = command(tex) {
            tex = t;
            if !cmd.to_ascii_lowercase().contains("cite") {
                continue;
            }
            if !matches!(
                cmd,
                "cite" | "citep" | "citet" | "autocite" | "parencite" | "textcite"
            ) {
                return None;
            }
            let mut tail = t.trim_start_matches('*');
            for _ in 0..2 {
                if let Some((_, t)) = option(tail) {
                    tail = t;
                }
            }
            let (list, tail) = group(tail)?;
            tex = tail;
            for k in list.split(',').map(str::trim) {
                if k.is_empty() || k.contains(['\\', '#', '{', '}']) {
                    return None;
                }
                keys.insert(k);
            }
        } else {
            tex = &tex[tex.chars().next()?.len_utf8()..];
        }
    }
    (keys.len() >= 2).then_some(keys)
}

impl Book {
    pub(super) fn related_database(&mut self, project: &Project, entry: &str) -> Result<bool> {
        let [missing] = self.missing.as_slice() else {
            return Ok(false);
        };
        let Some((origin, _)) = missing.rsplit_once('/') else {
            return Ok(false);
        };
        let topic = fuzukue_v3::leaf(origin);
        if topic.is_empty() || matches!(topic, "submitted" | "writing" | "papers" | "bib" | "refs")
        {
            return Ok(false);
        }
        let Some((dir, _)) = entry.rsplit_once('/') else {
            return Ok(false);
        };
        let Some((folder, _)) =
            std::iter::successors(Some(dir), |s| s.rsplit_once('/').map(|p| p.0))
                .take(4)
                .find_map(|dir| dir.rsplit_once('/').filter(|(_, name)| *name == topic))
        else {
            return Ok(false);
        };
        let Some(needed) = citations(&self.tex) else {
            return Ok(false);
        };
        let candidates = ["", "_en", "_ja", "-en", "-ja"]
            .into_iter()
            .map(|s| format!("{folder}/{topic}/{topic}{s}.bib"))
            .filter(|path| project.resolve(path).is_ok_and(|p| p.is_file()))
            .collect::<Vec<_>>();
        let [path] = candidates.as_slice() else {
            return Ok(false);
        };
        let Ok(contents) = project.read_bytes(path, false) else {
            return Ok(false);
        };
        let Ok(text) = String::from_utf8(contents) else {
            return Ok(false);
        };
        let mut found = BTreeSet::new();
        for line in text.lines() {
            let Some((kind, fields)) = line
                .trim_start()
                .strip_prefix('@')
                .and_then(|s| s.split_once(['{', '(']))
            else {
                continue;
            };
            if matches!(
                kind.trim().to_ascii_lowercase().as_str(),
                "string" | "comment" | "preamble"
            ) {
                continue;
            }
            if let Some((key, _)) = fields.split_once(',') {
                let k = key.trim();
                if needed.contains(k) && !found.insert(k) {
                    return Ok(false);
                }
            }
        }
        if found != needed {
            return Ok(false);
        }
        let old = missing.clone();
        let current = self.file(project, path, true)?;
        super::ensure!(current == text, "{path} が更新されました");
        self.relocated.insert(old, path.clone());
        self.bib = bibliography(current.trim_start_matches('\u{feff}'));
        Ok(true)
    }
}
