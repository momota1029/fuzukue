//! Resolve source coordinates from card metadata. Only selection() opens the
//! selected source, after applying the normal Method file boundary checks.
use super::{Card, Json, Root, Search};
use anyhow::{ensure, Context, Result};
use regex::Regex;
use serde_json::json;
use std::{path::Path, sync::LazyLock};

struct Block<'a> {
    id: &'a str,
    file: &'a str,
    path: String,
    first: u64,
    last: u64,
    card: &'a Card,
}

fn blocks<'a>(root: &'a Root, order: &'a [&'a str]) -> impl Iterator<Item = Block<'a>> {
    order.iter().filter_map(move |&id| {
        let card = root.card(id)?;
        if card.kind() != "step" {
            return None;
        }
        let code = card.get("code");
        let file = code["file"].as_str()?;
        let src = root.card(code["src"].as_str()?)?;
        let path = Path::new(src.get("code_root").as_str()?).join(file);
        let path = path.strip_prefix(&root.path).unwrap_or(&path);
        let path = path
            .components()
            .filter(|c| *c != std::path::Component::CurDir)
            .collect::<std::path::PathBuf>();
        Some(Block {
            id,
            file,
            path: path.to_str()?.to_owned(),
            first: code["lines"][0].as_u64()?,
            last: code["lines"][1].as_u64()?,
            card,
        })
    })
}

impl Block<'_> {
    fn target(&self, focus: &str, start: u64, end: u64) -> Json {
        json!({"kind":"code","focus":focus,"ids":[self.id],"label":self.card.text("title", self.id),"file":self.file,"lines":[start,end]})
    }

    fn covers(&self, n: u64) -> bool {
        if !(self.first..=self.last).contains(&n) {
            return false;
        }
        let Some((heading, notes)) = self
            .card
            .sections
            .iter()
            .find(|(name, _)| matches!(name.as_str(), "行別解説" | "擬似コード"))
        else {
            // Native steps may carry only a declared span.
            return true;
        };
        notes.lines().any(|row| {
            let Some((range, text)) = row.split_once('|') else {
                return false;
            };
            if text.trim().is_empty() {
                return false;
            }
            let range = range.trim();
            if heading == "擬似コード" {
                if let Some((first, last)) = range.split_once('-') {
                    return first.parse::<u64>().is_ok_and(|x| x <= n)
                        && last.parse::<u64>().is_ok_and(|x| x >= n);
                }
            }
            range.parse::<u64>() == Ok(n)
        })
    }
}

pub(super) fn suggest(root: &Root, order: &[&str], search: &mut Search) {
    for b in blocks(root, order) {
        let focus = format!("{}:{}-{}", b.path, b.first, b.last);
        let mut target = b.target(&focus, b.first, b.last);
        target["label"] = json!(focus);
        search.add(
            target,
            vec![
                b.path,
                b.file.to_owned(),
                format!("line-{}-{}", b.id, b.first),
            ],
        );
    }
}

pub(super) fn resolve(
    root: &Root,
    order: &[&str],
    query: &str,
    key: &str,
    rank: Option<u8>,
) -> Result<Option<Json>> {
    static ANCHOR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:code:)?(line-([a-z][a-z0-9-]*)-([0-9]+))$").unwrap());
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(.+?)[:：]\s*([0-9]+)(?:\s*[-–—−－]\s*([0-9]+))?$").unwrap()
    });
    if let Some(m) = ANCHOR.captures(key) {
        let n = m[3].parse::<u64>()?;
        let block = blocks(root, order)
            .find(|b| b.id == &m[2] && b.covers(n))
            .context("unknown code line anchor")?;
        return Ok(Some(block.target(&m[1], n, n)));
    }
    let Some(m) = RANGE.captures(query) else {
        return Ok(None);
    };
    let file = m[1].trim();
    if rank == Some(0) || (rank.is_some() && !file.contains(['.', '/', '~', '\\'])) {
        return Ok(None);
    }
    ensure!(
        !file.starts_with(['/', '~'])
            && !file.contains([':', '\\'])
            && !file.chars().any(char::is_control)
            && file.split('/').all(|p| !p.is_empty() && p != ".."),
        "unsafe code selector"
    );
    let file = file
        .split('/')
        .filter(|p| *p != ".")
        .collect::<Vec<_>>()
        .join("/");
    ensure!(!file.is_empty(), "empty code selector");
    let first = m[2].parse::<u64>()?;
    let last = m
        .get(3)
        .map(|v| v.as_str().parse())
        .transpose()?
        .unwrap_or(first);
    ensure!(first > 0 && last >= first, "invalid code range");
    let mut hits: Vec<_> = blocks(root, order)
        .filter(|b| {
            b.path == file || b.file == file || b.file.rsplit('/').next() == Some(file.as_str())
        })
        .collect();
    if file.contains('/') && hits.iter().any(|b| b.path == file) {
        hits.retain(|b| b.path == file);
    }
    // A basename must identify one source even when the other source only
    // has lines outside the requested range.
    let path = &hits.first().context("unknown code file")?.path;
    ensure!(
        hits.iter().all(|b| &b.path == path),
        "ambiguous code file; specify code_root/file or use --suggest"
    );
    let mut spans = hits.iter().filter(|b| b.first <= last && first <= b.last);
    let block = spans.next().context("code range outside route")?;
    ensure!(
        spans.next().is_none() && block.covers(first) && block.covers(last),
        "missing, overlapping or split code range"
    );
    let focus = if m.get(3).is_some() {
        format!("{file}:{first}-{last}")
    } else {
        format!("{file}:{first}")
    };
    Ok(Some(block.target(&focus, first, last)))
}
