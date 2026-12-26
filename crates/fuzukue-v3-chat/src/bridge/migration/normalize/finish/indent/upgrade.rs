//! Bring an edited braced draft into the same notation as a new import.
//! The same sentence can occur several times. Compare the actual block
//! delimiters, never the ordinal of a line or a diff between runs of '$'.
use super::{layout, lines, manuscript, Action, Change, Context, Result, Value};
use crate::bridge::migration::normalize::Document;
use std::collections::BTreeMap;

// Record structural locations only. Prose, including newly typed paragraphs
// and line breaks, belongs to each individual version of the manuscript.
fn delimiters(source: &str) -> Vec<(&str, usize)> {
    let mut marks = Vec::new();
    for row in lines(source) {
        let mut text = row.text;
        let end = row.start
            + source[row.start..row.end]
                .trim_end_matches(['\n', '\r'])
                .len();
        match row.action {
            Action::Body(i) => {
                marks.push((&text[..=i], end - text.len()));
                text = text[i + 1..].trim_start();
            }
            Action::Left | Action::Right(_) | Action::Close => {
                marks.push((text, end - text.len()));
                continue;
            }
            Action::Text => {}
        }
        if text == "$$" || text.starts_with("$$:") || matches!(text, "}" | "}{") {
            marks.push((text, end - text.len()));
        }
    }
    marks
}

fn apply(text: &str, mut edits: Vec<Change>) -> Result<String> {
    edits.sort_by_key(|c| (c.start, c.end));
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for c in edits {
        out.push_str(
            text.get(from..c.start)
                .context("Overlapping indentation changes")?,
        );
        out.push_str(&c.insert);
        from = c.end;
    }
    out.push_str(text.get(from..).context("Invalid indentation offset")?);
    Ok(out)
}

impl Document {
    /// This is only an in-memory merge base. The import and write targets
    /// are always derived afresh from TeX.
    pub(in crate::bridge::migration) fn indented_versions(
        map: &Value,
        snapshot: &str,
        saved: &str,
        local: &str,
    ) -> Result<Option<(String, String, String)>> {
        if map["draft"]["source"].as_str() != Some(snapshot) {
            return Ok(None);
        }
        let edits = manuscript(snapshot, map)?;
        if edits.is_empty() {
            return Ok(None);
        }
        let original = delimiters(snapshot);
        let reformat = |version: &str| -> Result<String> {
            let markers = delimiters(version);
            anyhow::ensure!(
                original.iter().map(|a| a.0).eq(markers.iter().map(|a| a.0)),
                "旧版のブロックや数式の区切りが変更されています。編集中の原稿を保ったまま同期を中断しました"
            );
            let positions: BTreeMap<usize, usize> = original
                .iter()
                .zip(markers)
                .map(|(old, new)| (old.1, new.1))
                .collect();
            let edits = layout(snapshot, map, version, |at| positions.get(&at).copied())?;
            apply(version, edits)
        };
        let canonical = apply(snapshot, edits)?;
        let accepted = if saved == snapshot {
            canonical.clone()
        } else {
            reformat(saved)?
        };
        let edited = if local == saved {
            accepted.clone()
        } else {
            reformat(local)?
        };
        Ok(Some((canonical, accepted, edited)))
    }
}
