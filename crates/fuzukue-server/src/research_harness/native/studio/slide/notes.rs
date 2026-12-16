//! Preserve the original JSON, including foreign fields and legacy DOM
//! signatures. Only a path captured by the checked snapshot may be edited.
use super::*;
use std::collections::BTreeMap;

const MAX_NOTE: usize = 65536;
const MAX_FILES: usize = 16384;
const MAX_ARCHIVE: usize = 8 * 1024 * 1024;

pub(super) struct Archive {
    pub revision: String,
    pub notes: Vec<Comment>,
    pub bytes: usize,
    pub count: usize,
}

#[derive(Serialize)]
pub(super) struct Comment {
    id: String,
    hash: String,
    #[serde(flatten)]
    pub fields: Value,
    #[serde(skip)]
    relative: PathBuf,
}

pub(super) fn directory(config: &str) -> PathBuf {
    Path::new(config)
        .with_file_name("reviews")
        .join("html-comments")
}

fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn read(root: &Path, config: &str, with_rows: bool) -> Result<Archive> {
    let dir = checked(root, &directory(config))?;
    let mut files = BTreeMap::new();
    let mut bytes = 0;
    if dir.try_exists()? {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let path = checked(root, path.strip_prefix(root)?)?;
            ensure!(path.is_file(), "expected a regular comment");
            let size = path.metadata()?.len();
            ensure!(
                size <= MAX_NOTE as u64 && files.len() < MAX_FILES,
                "comment archive too large"
            );
            bytes += size as usize;
            ensure!(bytes <= MAX_ARCHIVE, "comment archive too large");
            files.insert(path, size);
        }
    }
    // Include metadata-only edits, deleted records and renames. These are
    // invisible in the private HTML but matter to concurrent editors.
    let mut digest = Sha256::new();
    let mut notes = Vec::new();
    let count = files.len();
    for (path, size) in files {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("invalid comment path")?;
        let data = fs::read(&path)?;
        ensure!(size == data.len() as u64, "EDIT-CONFLICT: comment changed");
        let hash = Sha256::digest(&data);
        digest.update(stem.as_bytes());
        digest.update([0]);
        digest.update(hash);
        if !with_rows {
            continue;
        }
        let row: Value = serde_json::from_slice(&data)?;
        if !row["text"].is_string() || !(row["updated"].is_null() || row["updated"].is_string()) {
            continue;
        }
        // Old exports can omit both ID and timestamps. Derive a stable handle
        // from the basename only, independent of edits and other files. Never
        // write the handle into the record or trust a conflicting stored ID.
        let id = if row["id"].is_null() || row["id"] == "" {
            format!("legacy-{:x}", Sha256::digest(stem.as_bytes()))
        } else if valid_id(stem) && row["id"] == stem {
            stem.to_owned()
        } else {
            continue;
        };
        let mut public = json!({});
        for key in [
            "slide", "version", "state", "created", "text", "quote", "target", "kind", "point",
            "image",
        ] {
            public[key] = row[key].clone();
        }
        // The old editor stored a point relative to a DOM target. Even a
        // single rendered image cannot establish that target's identity.
        // Keep its coordinates in the private HTML and untouched on disk.
        if row["signature"] != "" || !row["studio_revision"].is_string() || !row["image"].is_u64() {
            public["point"] = Value::Null;
        }
        if row["state"] == "deleted"
            && !matches!(row["previous"].as_str(), Some("open" | "resolved"))
        {
            continue;
        }
        notes.push(Comment {
            id,
            hash: format!("{hash:x}"),
            fields: public,
            relative: path.strip_prefix(root)?.to_owned(),
        });
    }
    notes.sort_by(|a, b| {
        a.fields["created"]
            .as_str()
            .cmp(&b.fields["created"].as_str())
    });
    Ok(Archive {
        revision: format!("{:x}", digest.finalize()),
        notes,
        bytes,
        count,
    })
}

// The legacy HTML editor takes an exclusive file lock on this same path.
// Do not queue browser requests behind an indefinitely busy editor.
pub(super) fn lock(root: &Path, config: &str) -> Result<fs::File> {
    let sub = directory(config);
    fs::create_dir_all(checked(root, &sub)?)?;
    let path = checked(root, &sub.join(".lock"))?;
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    file.try_lock()
        .context("EDIT-CONFLICT: another editor is saving comments")?;
    Ok(file)
}

fn staged(dir: &Path, data: &[u8]) -> Result<tempfile::NamedTempFile> {
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    Ok(file)
}

pub(super) fn save(
    root: &Path,
    config: &str,
    current: &Snapshot,
    note: Value,
    previous: Option<(&Comment, &[u8])>,
) -> Result<Value> {
    let sub = directory(config);
    let relative = if let Some((listed, _)) = previous {
        listed.relative.clone()
    } else {
        let id = note["id"]
            .as_str()
            .filter(|s| valid_id(s))
            .context("invalid comment ID")?;
        sub.join(format!("{id}.json"))
    };
    let data = serde_json::to_vec_pretty(&note)?;
    ensure!(data.len() <= MAX_NOTE, "comment record too large");
    let archive = read(root, config, false)?;
    ensure!(
        archive.revision == current.archive,
        "EDIT-CONFLICT: comments changed"
    );
    ensure!(
        (previous.is_some() || archive.count < MAX_FILES)
            && archive.bytes - previous.map_or(0, |(_, old)| old.len()) + data.len() <= MAX_ARCHIVE,
        "comment archive too large"
    );
    let file = staged(&checked(root, &sub)?, &data)?;
    if let Some((listed, old)) = previous {
        // Keep exact source bytes privately, including creation metadata.
        // Old native readers only enumerate top-level *.json.
        let history = sub.join(".history").join(&listed.id);
        fs::create_dir_all(checked(root, &history)?)?;
        let backup = checked(
            root,
            &history.join(format!("{:x}.json", Sha256::digest(old))),
        )?;
        if !backup.try_exists()? {
            staged(&checked(root, &history)?, old)?.persist_noclobber(&backup)?;
        }
        ensure!(fs::read(backup)? == old, "invalid comment archive copy");
        let path = checked(root, &relative)?;
        ensure!(
            fs::read(&path)? == old,
            "EDIT-CONFLICT: comment changed during save"
        );
        file.persist(path)?;
    } else {
        file.persist_noclobber(checked(root, &relative)?)?;
    }
    Ok(json!({"path":relative,"state":note["state"]}))
}

pub(super) fn change(
    root: &Path,
    config: &str,
    current: &Snapshot,
    slide: &str,
    id: &str,
    op: ReviewOp,
    text: Option<String>,
) -> Result<Value> {
    let listed = current
        .comments
        .iter()
        .find(|n| n.fields["slide"] == slide && n.id == id)
        .context("unknown or read-only comment")?;
    let path = checked(root, &listed.relative)?;
    let old = fs::read(path)?;
    ensure!(
        listed.hash == format!("{:x}", Sha256::digest(&old)),
        "EDIT-CONFLICT: comment changed"
    );
    let mut note: Value = serde_json::from_slice(&old)?;
    ensure!(
        text.is_some() == matches!(op, ReviewOp::Edit),
        "unexpected or missing edit text"
    );
    match (op, note["state"].as_str()) {
        (ReviewOp::Edit, Some("open")) => {
            let body = text.as_deref().unwrap_or_default().trim();
            ensure!(
                !body.is_empty() && !body.contains('\0') && body.chars().count() <= 6000,
                "invalid comment"
            );
            ensure!(note["text"] != body, "no change to save");
            note["text"] = json!(body);
        }
        (ReviewOp::Resolve, Some("open")) => note["state"] = json!("resolved"),
        (ReviewOp::Reopen, Some("resolved")) => note["state"] = json!("open"),
        (ReviewOp::Delete, Some("open" | "resolved")) => {
            note["previous"] = note["state"].clone();
            note["state"] = json!("deleted");
        }
        (ReviewOp::Restore, Some("deleted")) => {
            ensure!(
                matches!(note["previous"].as_str(), Some("open" | "resolved")),
                "missing previous state"
            );
            // Private preview skips deleted records before checking the frame
            // and point. Never publish a record that would break the next open.
            let point: Option<[f64; 2]> = serde_json::from_value(note["point"].clone())?;
            ensure!(
                note["version"]
                    .as_str()
                    .is_some_and(|version| version.len() == 16
                        && version.bytes().all(|b| b.is_ascii_hexdigit()))
                    && point.is_none_or(|xy| xy.iter().all(|n| (0.0..=1.0).contains(n))),
                "cannot restore a comment with an invalid frame version or position"
            );
            let previous = note.as_object_mut().unwrap().remove("previous").unwrap();
            note["state"] = previous;
        }
        _ => bail!("invalid comment transition"),
    }
    note["updated"] = json!(Utc::now().to_rfc3339());
    save(root, config, current, note, Some((listed, &old)))
}
