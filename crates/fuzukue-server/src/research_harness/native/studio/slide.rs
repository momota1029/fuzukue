//! Use the checked static PLAN snapshot, never the project's own web page.
use super::*;
use chrono::Utc;
use project::checked;
use regex::Regex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs;
mod notes;

#[derive(Serialize)]
struct Frame {
    id: String,
    version: String,
    targets: Vec<String>,
    images: usize,
}

#[derive(Serialize)]
struct Snapshot {
    family: &'static str,
    revision: String,
    frames: Vec<Frame>,
    html: String,
    comments: Vec<notes::Comment>,
    #[serde(skip)]
    archive: String,
}

fn snapshot(root: &Path, config: &str) -> Result<Snapshot> {
    let manifest = checked(root, Path::new(config))?;
    ensure!(manifest.is_file(), "missing slide configuration");
    let path = Path::new(config).with_file_name("slide-anchors.json");
    let anchors = fs::read(checked(root, &path)?)
        .context("run slide check --html and review the anchors first")?;
    let versions: Value = serde_json::from_slice(&anchors)?;
    let before = notes::read(root, config, false)?.revision;
    // preview will only write to a fresh .html file inside the workspace.
    // Drop the isolated copy before replying, including on errors.
    let tmp = tempfile::Builder::new()
        .prefix(".studio-")
        .tempdir_in(root)?;
    let page = tmp.path().join("private.html");
    let name = page
        .strip_prefix(root)?
        .to_str()
        .context("invalid temporary path")?;
    let output = project::native(
        root,
        "slide",
        &["preview", config, "--out", name, "--with-comments"],
        None,
    )?;
    ensure!(
        output.status.success(),
        "Slide: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let html = fs::read_to_string(checked(root, Path::new(name))?)?;
    ensure!(
        anchors == fs::read(checked(root, &path)?)?,
        "EDIT-CONFLICT: slide anchors changed during preview"
    );
    let archive = notes::read(root, config, true)?;
    ensure!(
        before == archive.revision,
        "EDIT-CONFLICT: comments changed during preview"
    );
    // Only recognize markers emitted by the native renderer. Its allowlist
    // removes source attributes, structural wrappers and authored links.
    let articles = Regex::new(r#"(?s)<article id="([a-z0-9-]+)">(.*?)</article>"#)?;
    let marker = Regex::new(r#"<span class="target" id="([a-z0-9-]+)\.([a-z0-9-]+)"></span>"#)?;
    let mut frames = Vec::new();
    for article in articles.captures_iter(&html) {
        let id = &article[1];
        let version = versions[id]["html"]["frame"]
            .as_str()
            .context("missing checked HTML frame version")?;
        let targets = marker
            .captures_iter(&article[2])
            .filter(|m| &m[1] == id)
            .map(|m| m[2].to_owned())
            .collect();
        frames.push(Frame {
            id: id.to_owned(),
            version: version.to_owned(),
            targets,
            images: article[2].matches("<img ").count(),
        });
    }
    ensure!(!frames.is_empty(), "no reviewed HTML slides");
    let revision = format!(
        "{:x}",
        Sha256::new()
            .chain_update(&anchors)
            .chain_update(b"\0")
            .chain_update(archive.revision.as_bytes())
            .chain_update(html.as_bytes())
            .finalize()
    );
    Ok(Snapshot {
        family: "slide",
        revision,
        comments: archive
            .notes
            .into_iter()
            .filter(|note| frames.iter().any(|frame| note.fields["slide"] == frame.id))
            .collect(),
        archive: archive.revision,
        frames,
        html,
    })
}

pub(super) fn review(root: &Path, config: &str, action: Action) -> Result<Value> {
    if matches!(action, Action::Open) {
        return Ok(serde_json::to_value(snapshot(root, config)?)?);
    }
    let (id, revision) = match &action {
        Action::Note { id, revision, .. } | Action::SlideNote { id, revision, .. } => {
            (id.clone(), revision.clone())
        }
        _ => bail!("slide sources are read-only"),
    };
    let _lock = notes::lock(root, config)?;
    let current = snapshot(root, config)?;
    ensure!(
        revision == current.revision,
        "EDIT-CONFLICT: the reviewed slides or comments changed; reopen before commenting"
    );
    let frame = current
        .frames
        .iter()
        .find(|f| f.id == id)
        .context("unknown slide")?;
    if let Action::SlideNote { note, op, text, .. } = action {
        return notes::change(root, config, &current, &id, &note, op, text);
    }
    let Action::Note {
        text,
        quote,
        target,
        point,
        image,
        kind,
        ..
    } = action
    else {
        unreachable!()
    };
    ensure!(
        point.is_none_or(|xy| xy.iter().all(|n| (0.0..=1.0).contains(n)))
            && image.is_none_or(|n| point.is_some() && n < frame.images),
        "invalid figure coordinates"
    );
    ensure!(
        matches!(kind.as_str(), "" | "text" | "tex")
            && (kind.is_empty() || !quote.trim().is_empty()),
        "invalid quote kind"
    );
    ensure!(
        target.is_empty() || frame.targets.contains(&target),
        "unknown slide target"
    );
    let note_id = random_hex::<16>()?;
    let now = Utc::now().to_rfc3339();
    let note = json!({
        "id":note_id,"slide":id,"target":target,"version":frame.version,
        // A static snapshot has no legacy DOM signature. Keep the review
        // digest separate so old viewers recheck targets conservatively.
        "signature":"","studio_revision":revision,"state":"open",
        "kind":if quote.is_empty(){""}else if kind=="tex"{"tex"}else{"text"},"quote":quote,
        "point":point,"image":image,"created":now,"updated":now,"text":text.trim()
    });
    notes::save(root, config, &current, note, None)
}
