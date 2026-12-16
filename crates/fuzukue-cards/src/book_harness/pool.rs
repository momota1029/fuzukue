//! Narrow edits to imported pool cards. The route, review files, catalogue,
//! and separate proof are independent originals, never regenerated on save.
use super::{legacy::Route, reading_sync, workspace_paths, write_json, DeckConfig, USAGE};
use anyhow::{bail, ensure, Context, Result};
use serde_json::json;
use serde_yaml::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn body_part(body: &str) -> Result<std::ops::Range<usize>> {
    let mut names = crate::markdown::card_sections(body)
        .filter(|(name, _)| matches!(*name, "本文" | "Body" | "Body (imported text)"));
    let name = names.next().context("expected an imported Body section")?.0;
    ensure!(names.next().is_none(), "ambiguous imported Body section");
    crate::markdown::section_range(body, name).context("missing Body section")
}

fn replace_body(text: &str, body: &str, draft: &str) -> Result<String> {
    let draft = draft.trim();
    ensure!(
        !draft.is_empty()
            && !draft.contains('\0')
            && !draft
                .lines()
                .any(|line| line.starts_with("## ") || line == "---"),
        "expected nonempty Body text only"
    );
    let range = body_part(body)?;
    let old = &body[range.clone()];
    ensure!(
        !old.contains("<!--") && !old.trim().is_empty(),
        "inline comments or empty Body need manual reconciliation"
    );
    let offset = text.len() - body.len() + range.start + old.len() - old.trim_start().len();
    let mut result = text.to_owned();
    let newline = if text.starts_with("---\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    result.replace_range(
        offset..offset + old.trim().len(),
        &draft.replace("\r\n", "\n").replace('\n', newline),
    );
    Ok(result)
}

// Change just the plain YAML scalar, retaining its comment and all other bytes.
// Reject unsupported syntax (e.g. a block scalar), then check the parsed delta.
fn change_owner(text: &str, front: &str, body: &str, owner: &str) -> Result<String> {
    let mut fields: Value = serde_yaml::from_str(front)?;
    let start = text.len()
        - text
            .strip_prefix("---\r\n")
            .or_else(|| text.strip_prefix("---\n"))
            .unwrap()
            .len();
    let mut result = text.to_owned();
    if let Some(previous) = fields.get("owner_route") {
        let previous = previous.as_str().context("invalid owner_route")?;
        let pattern =
            regex::Regex::new(r"(?m)^owner_route:[ \t]+([a-zA-Z0-9_-]+)[ \t]*(?:#[^\r\n]*)?\r?$")?;
        let value = pattern
            .captures(front)
            .and_then(|m| m.get(1))
            .context("expected a plain owner_route")?;
        ensure!(previous == value.as_str(), "ambiguous owner_route");
        result.replace_range(start + value.start()..start + value.end(), owner);
    } else {
        let newline = if text.starts_with("---\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        result.insert_str(start, &format!("owner_route: {owner}{newline}"));
    }
    fields["owner_route"] = Value::String(owner.to_owned());
    let (new_front, new_body) = crate::split_frontmatter(&result).context("invalid card edit")?;
    ensure!(
        new_body == body && serde_yaml::from_str::<Value>(new_front)? == fields,
        "invalid owner_route update"
    );
    Ok(result)
}

pub(super) fn update(
    workspace: &Path,
    deck: &Path,
    route: &Route,
    command: &str,
    args: &[String],
) -> Result<()> {
    let [card_flag, id, rev_flag, revision, flag, value] = args else {
        bail!("{USAGE}")
    };
    ensure!(card_flag == "--card" && rev_flag == "--revision", "{USAGE}");
    let card = route
        .graph
        .cards
        .get(id)
        .context("use the canonical pool card ID")?;
    let path = deck.join(&card.path);
    ensure!(
        card.path.starts_with("pool")
            && path.extension().is_some_and(|ext| ext == "md")
            && path.canonicalize()? == path,
        "expected an original Markdown pool card"
    );
    ensure!(
        route.revisions[id] == *revision,
        "book card changed since inspection"
    );
    let file = fs::File::open(&path)?;
    file.try_lock().context("book card already being edited")?;
    let meta = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.nlink() == 1, "linked book card");
    }
    ensure!(
        meta.is_file() && !meta.permissions().readonly(),
        "expected a writable regular book card"
    );
    let original = fs::read_to_string(&path)?;
    ensure!(
        digest(original.as_bytes()) == *revision,
        "book card changed before saving"
    );
    let (front, body) = crate::split_frontmatter(&original).context("missing front matter")?;
    let fields = &route.metadata[id];
    ensure!(
        fields["legacy"].as_bool() == Some(true),
        "only imported legacy pool cards support this edit"
    );
    let result = match (command, flag.as_str()) {
        ("save", "--from") => {
            let draft = workspace_paths::resolve(workspace, workspace, Path::new(value))?;
            ensure!(
                draft.is_file() && draft != path,
                "expected a separate Body draft"
            );
            replace_body(&original, body, &fs::read_to_string(draft)?)?
        }
        ("set-owner", "--owner") => {
            let mut cfg = DeckConfig::read_in_workspace(deck, workspace)?;
            let destination = Route::load(workspace, deck, &mut cfg, value)?;
            ensure!(
                destination.sections.iter().any(|s| s.cards.contains(id)),
                "new owner route must list this card"
            );
            change_owner(&original, front, body, value)?
        }
        _ => bail!("{USAGE}"),
    };
    if original != result {
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        temp.write_all(result.as_bytes())?;
        temp.as_file().set_permissions(meta.permissions())?;
        temp.as_file().sync_all()?;
        ensure!(
            path.canonicalize()? == path && fs::read(&path)? == original.as_bytes(),
            "book card changed during save"
        );
        temp.persist(&path)?;
    }
    write_json(
        &json!({"id":id,"path":path.strip_prefix(workspace)?,"revision":digest(result.as_bytes()),"changed":original!=result}),
    )
}

// The legacy importer stores only the Body section. The Python card fingerprint
// excludes reviews and normalizes whitespace; it is independent of the file revision.
fn fingerprint(route: &Route, id: &str) -> Option<String> {
    let fields = route.metadata.get(id)?;
    if fields["legacy"].as_bool() != Some(true) {
        return None;
    }
    let card = route.graph.cards.get(id)?;
    let body = card
        .statement
        .as_ref()?
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let data = format!(
        "{}\n{}\nbody:{body}",
        fields["kind"].as_str()?,
        fields["variant"].as_str().unwrap_or("")
    );
    Some(digest(data.as_bytes())[..8].to_owned())
}

pub(super) fn sync(workspace: &Path, deck: &Path, cfg: &DeckConfig, route: &Route) -> Result<bool> {
    let main = reading_sync::manuscript_main(workspace, deck, cfg)?;
    let base = main.as_deref().and_then(Path::parent).unwrap_or(deck);
    let mut files = BTreeMap::new();
    let mut checked = 0;
    let mut findings = Vec::new();
    let mut versions = BTreeMap::new();
    let ids: BTreeSet<_> = route.sections.iter().flat_map(|s| &s.cards).collect();
    for id in ids {
        let Some(card) = route.graph.cards.get(id) else {
            findings.push(json!({"id":id,"status":"missing"}));
            continue;
        };
        if let Some(version) = fingerprint(route, id) {
            versions.insert(id, version);
        }
        for loc in reading_sync::range_locations(card) {
            let status = match card.source_sha256.get(loc) {
                Some(hash) => {
                    checked += 1;
                    reading_sync::compare_range(workspace, base, loc, hash, &mut files).err()
                }
                None => Some("untracked"),
            };
            if let Some(status) = status {
                findings.push(json!({"id":id,"location":loc,"status":status}));
            }
        }
        if let Some(anchors) = route.metadata[id].get("anchors") {
            for (target, expected) in anchors.as_mapping().context("invalid Book anchors")? {
                let target =
                    route.canonical(target.as_str().context("invalid Book anchor target")?);
                let expected = expected
                    .as_str()
                    .context("invalid Book anchor fingerprint")?;
                let actual = fingerprint(route, target);
                checked += 1;
                if actual.as_deref() != Some(expected) {
                    findings.push(json!({"id":id,"target":target,"expected":expected,"actual":actual,"status":if actual.is_some(){"stale"}else{"unverified"}}));
                }
            }
        }
    }
    let ok = checked > 0 && findings.is_empty();
    write_json(
        &json!({"ok":ok,"route":route.slug,"checked":checked,"fingerprints":versions,"findings":findings}),
    )?;
    Ok(ok)
}
