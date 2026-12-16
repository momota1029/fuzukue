//! Local review and publication diagnostics. No command grants approval, updates
//! historical packets, or changes a source card. Paths are workspace-relative.
use super::{legacy::Route, pool::digest, *};
use regex::Regex;
use serde_json::Value as Json;

mod edition;
mod extract;
mod frozen;
mod pdf;
mod public;
mod review;

pub(super) fn standalone(
    root: &Path,
    command: &str,
    source: &str,
    args: &[String],
) -> Option<Result<bool>> {
    Some(match command {
        "view-truth-rows" if args.is_empty() => frozen::view(root, source),
        "omission-evidence" => frozen::omission(root, source, args),
        "review-exposure" => frozen::exposure(root, source, args),
        "estimate-walk" => edition::estimate(root, source, args),
        "check-lesson-links" => pdf::links(root, source, args),
        "extract-reader" => extract::run(root, source, args),
        _ => return None,
    })
}

pub(super) fn route_check(
    root: &Path,
    deck: &Path,
    route: &Route,
    command: &str,
    args: &[String],
) -> Result<bool> {
    let book = review::Book::load(root, deck, route)?;
    match command {
        "trial-check" => review::trial(root, &book, args),
        "review-ledger" => review::ledger(root, &book, args),
        "plan-review-batches" => review::batches(root, &book, args),
        "audit-density" => edition::density(root, &book, args),
        "locator-audit" => edition::locators(root, &book, args),
        _ => bail!("{USAGE}"),
    }
}

fn path(root: &Path, name: &str) -> Result<PathBuf> {
    ensure!(!name.is_empty(), "empty input path");
    workspace_paths::resolve(root, root, Path::new(name))
}

fn bytes(p: &Path) -> Result<Vec<u8>> {
    ensure!(
        p.symlink_metadata()?.is_file(),
        "expected a regular file {}",
        p.display()
    );
    Ok(fs::read(p)?)
}

fn json_file(p: &Path) -> Result<Json> {
    serde_json::from_slice(&bytes(p)?).with_context(|| format!("invalid JSON {}", p.display()))
}

fn folder(root: &Path, name: &str) -> Result<PathBuf> {
    let p = path(root, name)?;
    ensure!(p.is_dir(), "expected a directory {}", p.display());
    Ok(p)
}

fn new_dir(root: &Path, name: &str, protected: &[&Path]) -> Result<PathBuf> {
    let dest = path(root, name)?;
    ensure!(
        !protected.iter().any(|p| dest.starts_with(p)),
        "choose a location outside the original inputs"
    );
    ensure!(!dest.try_exists()?, "output already exists");
    Ok(dest)
}

fn valid_id(id: &str) -> bool {
    id.split('-').all(|s| {
        !s.is_empty()
            && s.bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

fn string<'a>(v: &'a Json, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .with_context(|| format!("missing {key}"))
}

fn array<'a>(v: &'a Json, key: &str) -> Result<&'a [Json]> {
    v[key]
        .as_array()
        .map(Vec::as_slice)
        .with_context(|| format!("missing list {key}"))
}

fn list<'a>(v: &'a Json, key: &str) -> Result<&'a [Json]> {
    if v[key].is_null() {
        return Ok(&[]);
    }
    array(v, key)
}

fn strings(values: &[Json]) -> Result<Vec<&str>> {
    values
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .context("expected nonempty strings")
        })
        .collect()
}

fn sha(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

// Legacy evidence hashes encode sorted, unescaped Unicode JSON with a space
// following each separator. Adding whitespace inside string values is incorrect.
fn legacy_json(value: &Json) -> String {
    match value {
        Json::Array(items) => format!(
            "[{}]",
            items.iter().map(legacy_json).collect::<Vec<_>>().join(", ")
        ),
        Json::Object(map) => {
            let mut keys = map.keys().collect::<Vec<_>>();
            keys.sort();
            format!(
                "{{{}}}",
                keys.into_iter()
                    .map(|key| format!("{}: {}", json!(key), legacy_json(&map[key])))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        _ => value.to_string(),
    }
}
