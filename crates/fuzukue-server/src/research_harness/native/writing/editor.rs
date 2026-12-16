//! Revisioned editing of standalone Writing cards and independent review notes.

use std::collections::BTreeSet;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use serde_json::json;

use super::{
    affected, check, hash, portable_path, structure::Structure, Args, Harness, Spec, WritingCard,
    ID,
};

pub(super) fn spec(command: &str) -> Option<Spec> {
    Some(match command {
        "inspect" => Spec::new("ID", 1, 1, &[], &[]),
        "preview-edit" => Spec::new(
            "ID --revision SHA256 [--review] < draft.md",
            1,
            1,
            &["--revision"],
            &["--review"],
        )
        .requiring("--revision"),
        "save-edit" => Spec::new(
            "ID --revision SHA256 < draft.md",
            1,
            1,
            &["--revision"],
            &[],
        )
        .requiring("--revision"),
        "save-comments" => Spec::new("NAME < comments.md", 1, 1, &[], &[]),
        _ => return None,
    })
}

pub(super) fn run(command: &str, root: Option<&Path>, args: &Args<'_>) -> Result<i32> {
    let root = editor_root(root)?;
    let name = args.pos[0];
    ensure!(
        ID.is_match(name),
        "EDIT-INPUT: invalid ID or review name {name:?}"
    );
    let config = scoped(&root, Path::new("harness.toml"))?;
    ensure!(
        checked(&config)?.is_some_and(|meta| meta.is_file()),
        "EDIT-PATH: missing harness.toml"
    );
    if command == "save-comments" {
        return save_comments(&root, name, &stdin_text()?);
    }

    let mut cfg = toml::from_str(&source_text(&config)?)
        .with_context(|| format!("parse {}", config.display()))?;
    super::normalize_method_sources(&mut cfg);
    let harness = Harness {
        workspace: root.clone(),
        hook_outputs: None,
        root,
        cfg,
    };
    let paths = card_paths(&configured_path(&harness, "cards_dir", "cards")?)?;
    let filename = format!("{name}.md");
    let matches = paths
        .iter()
        .filter(|path| {
            path.file_name()
                .is_some_and(|file| file == filename.as_str())
        })
        .collect::<Vec<_>>();
    let [path] = matches.as_slice() else {
        bail!(
            "EDIT-INPUT: expected one card file for {name}, found {}",
            matches.len()
        );
    };
    let path = (*path).clone();
    let relative = portable_path(path.strip_prefix(&harness.root)?);

    // Read stdin before taking the lock so interactive clients never hold up saves.
    let draft = (command != "inspect").then(stdin_text).transpose()?;
    let parent = path.parent().context("card has no parent directory")?;
    let _lock = (command == "save-edit")
        .then(|| lock_directory(parent))
        .transpose()?;
    scoped(&harness.root, path.strip_prefix(&harness.root)?)?;
    let original = source_text(&path)?;
    let revision = checked_revision(name, &original, args.get("--revision"))?;
    let original_card = WritingCard::parse(&path, &normalized(&original))?;
    ensure!(
        original_card.id == name,
        "EDIT-INPUT: card ID does not match {relative}"
    );
    let Some(draft) = draft else {
        return write_json(&json!({
            "id": name, "path": relative, "revision": revision, "content": original,
        }));
    };

    let normalized_draft = normalized(&draft);
    let draft_card =
        WritingCard::parse(&path, &normalized_draft).context("EDIT-INPUT: invalid draft")?;
    ensure!(
        draft_card.id == name,
        "EDIT-INPUT: the card ID must stay {name}"
    );
    ensure!(
        header(&original)? == header(&draft)?,
        "EDIT-INPUT: keep the card's YAML front matter unchanged"
    );
    ensure!(
        draft_card.kind != "explanation" || !draft_card.body.trim().is_empty(),
        "EDIT-INPUT: explanation body is empty"
    );

    configured_path(&harness, "structure", "structure.yaml")?;
    scoped(&harness.root, Path::new("style.toml"))?;
    let structure = Structure::load(&harness)?;
    let (cards, errors) = harness.parse_cards(paths, |candidate| {
        if candidate == path {
            Ok(normalized_draft.clone())
        } else {
            scoped(&harness.root, candidate.strip_prefix(&harness.root)?)?;
            source_text(candidate).map(|text| normalized(&text))
        }
    })?;
    let diagnostics = check::validate(&harness, &cards, errors, structure.as_ref(), true)?;
    let valid = diagnostics.errors.is_empty();
    let proposed_revision = hash(draft.as_bytes());
    if command == "save-edit" && valid {
        let changed = save_locked(&harness.root, &path, name, &revision, &draft)?;
        return write_json(&json!({
            "id": name, "path": relative, "revision": proposed_revision, "changed": changed,
        }));
    }

    let mut seeds = Vec::new();
    if draft_card.is_fact() {
        seeds.push(name);
    } else {
        seeds.extend(draft_card.declared("explains"));
    }
    let (mut facts, mut prose) = affected(&cards, &seeds);
    let fact_ids = cards
        .iter()
        .filter(|card| card.is_fact())
        .map(|card| card.id.as_str())
        .collect::<BTreeSet<_>>();
    facts.retain(|id| fact_ids.contains(id));
    if draft_card.kind == "explanation" {
        prose.insert(name);
    }
    let mut report = json!({
        "id": name, "path": relative, "revision": revision, "draft_revision": proposed_revision,
        "valid": valid, "diagnostics": diagnostics, "affected_facts": facts, "affected_prose": prose,
    });
    if args.flags.contains("--review") {
        report["change"] = changed_lines(&original, &draft);
        if valid {
            report["html"] =
                super::html::draft(&draft_card, &cards, &structure.unwrap_or_default())?.into();
        }
    }
    write_json(&report)?;
    Ok(i32::from(!valid))
}

// A single replacement span. Compare complete lines, including their exact
// terminators, without allocating a line index for a potentially large draft.
fn changed_lines(original: &str, draft: &str) -> serde_json::Value {
    if original == draft {
        return serde_json::Value::Null;
    }
    let mut offset = 0;
    let mut line = 1;
    for (a, b) in original
        .split_inclusive('\n')
        .zip(draft.split_inclusive('\n'))
    {
        if a != b {
            break;
        }
        offset += a.len();
        line += 1;
    }
    let (before, after) = (&original[offset..], &draft[offset..]);
    let mut suffix = 0;
    for (a, b) in before
        .split_inclusive('\n')
        .rev()
        .zip(after.split_inclusive('\n').rev())
    {
        if a != b {
            break;
        }
        suffix += a.len();
    }
    json!({
        "line": line,
        "before": &before[..before.len()-suffix],
        "after": &after[..after.len()-suffix],
    })
}

pub(super) fn checked_revision(name: &str, text: &str, expected: Option<&str>) -> Result<String> {
    let revision = hash(text.as_bytes());
    if let Some(expected) = expected {
        ensure!(
            expected.len() == 64
                && expected
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "EDIT-INPUT: expected a lowercase SHA-256 revision"
        );
        ensure!(
            expected == revision,
            "EDIT-CONFLICT: {name} is at revision {revision}; reopen the card"
        );
    }
    Ok(revision)
}

// Both body saves and metadata refreshes hold lock_directory through publication.
pub(super) fn save_locked(
    root: &Path,
    path: &Path,
    name: &str,
    revision: &str,
    draft: &str,
) -> Result<bool> {
    let changed = revision != hash(draft.as_bytes());
    let stage = if changed {
        let stage = stage_text(
            path.parent().context("card has no parent directory")?,
            draft,
        )?;
        stage
            .as_file()
            .set_permissions(fs::symlink_metadata(path)?.permissions())?;
        stage.as_file().sync_all()?;
        Some(stage)
    } else {
        None
    };
    let relative = path.strip_prefix(root)?;
    scoped(root, relative)?;
    checked_revision(name, &source_text(path)?, Some(revision))?;
    if let Some(stage) = stage {
        stage
            .persist(path)
            .with_context(|| format!("save {}", relative.display()))?;
    }
    Ok(changed)
}

fn save_comments(root: &Path, name: &str, text: &str) -> Result<i32> {
    ensure!(
        !text.trim().is_empty(),
        "EDIT-INPUT: review comments are empty"
    );
    let relative = format!("reviews/{name}.md");
    let destination = scoped(root, Path::new(&relative))?;
    let directory = destination
        .parent()
        .context("review has no parent directory")?;
    match fs::create_dir(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error).with_context(|| format!("create {}", directory.display())),
    }
    let destination = scoped(root, Path::new(&relative))?;
    let stage = stage_text(directory, text)?;
    stage.as_file().sync_all()?;
    stage
        .persist_noclobber(&destination)
        .with_context(|| format!("create new {relative}"))?;
    write_json(&json!({ "path": relative }))
}

fn stdin_text() -> Result<String> {
    let mut text = String::new();
    io::stdin()
        .lock()
        .read_to_string(&mut text)
        .context("EDIT-INPUT: read UTF-8 from stdin")?;
    ensure!(!text.contains('\0'), "EDIT-INPUT: NUL in input");
    Ok(text)
}

pub(super) fn source_text(path: &Path) -> Result<String> {
    ensure!(
        checked(path)?.is_some_and(|metadata| metadata.is_file()),
        "EDIT-PATH: expected a regular file: {}",
        path.display()
    );
    let mut options = OpenOptions::new();
    options.read(true);
    refuse_link_open(&mut options);
    let mut file = options
        .open(path)
        .with_context(|| format!("read {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "EDIT-PATH: expected a regular file: {}",
        path.display()
    );
    let mut source = String::new();
    file.read_to_string(&mut source)
        .with_context(|| format!("read UTF-8 {}", path.display()))?;
    Ok(source)
}

fn stage_text(directory: &Path, text: &str) -> Result<tempfile::NamedTempFile> {
    let mut stage = tempfile::NamedTempFile::new_in(directory)?;
    stage.write_all(text.as_bytes())?;
    Ok(stage)
}

fn write_json(value: &serde_json::Value) -> Result<i32> {
    let mut stdout = io::stdout().lock();
    serde_json::to_writer(&mut stdout, value)?;
    writeln!(stdout)?;
    Ok(0)
}

pub(super) fn normalized(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

// Compare the original YAML bytes through the closing marker, including comments and key order.
fn header(text: &str) -> Result<&str> {
    let mut offset = 0;
    for (index, line) in text.split_inclusive('\n').enumerate() {
        if index > 0 && matches!(line, "---" | "---\n" | "---\r\n") {
            return Ok(&text[..offset + 3]);
        }
        offset += line.len();
    }
    bail!("EDIT-INPUT: YAML front matter needs a closing --- line")
}

pub(super) fn editor_root(root: Option<&Path>) -> Result<PathBuf> {
    let cwd = std::env::current_dir()?.canonicalize()?;
    let root = match root {
        Some(root) if !root.as_os_str().is_empty() => {
            ensure!(
                !root.components().any(|part| part == Component::ParentDir),
                "EDIT-PATH: parent traversal in harness root"
            );
            cwd.join(root)
        }
        Some(_) => bail!("EDIT-PATH: empty harness root"),
        None => cwd
            .ancestors()
            .find(|path| fs::symlink_metadata(path.join("harness.toml")).is_ok())
            .context("no harness.toml here or above; pass --root")?
            .to_owned(),
    };
    let parents = root
        .ancestors()
        .filter(|parent| !parent.as_os_str().is_empty())
        .collect::<Vec<_>>();
    for parent in parents.into_iter().rev() {
        ensure!(
            checked(parent)?.is_some_and(|metadata| metadata.is_dir()),
            "EDIT-PATH: expected a harness directory: {}",
            parent.display()
        );
    }
    Ok(root)
}

pub(super) fn configured_path(harness: &Harness, key: &str, default: &str) -> Result<PathBuf> {
    let setting = harness.setting(key, default);
    scoped(
        &harness.root,
        Path::new(if setting.is_empty() { default } else { setting }),
    )
}

pub(super) fn scoped(root: &Path, relative: &Path) -> Result<PathBuf> {
    let mut result = root.to_owned();
    ensure!(
        !relative.as_os_str().is_empty(),
        "EDIT-PATH: empty relative path"
    );
    for component in relative.components() {
        let Component::Normal(part) = component else {
            bail!(
                "EDIT-PATH: expected a normal relative path: {}",
                relative.display()
            );
        };
        let name = part.to_string_lossy();
        ensure!(
            !name.contains([':', '\\']),
            "EDIT-PATH: invalid component in {}",
            relative.display()
        );
        #[cfg(windows)]
        ensure!(
            !reserved_name(&name),
            "EDIT-PATH: reserved Windows path component in {}",
            relative.display()
        );
        result.push(part);
        checked(&result)?;
    }
    Ok(result)
}

#[cfg(windows)]
fn reserved_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    name.ends_with([' ', '.'])
        || matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|suffix| {
                matches!(
                    suffix,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

fn checked(path: &Path) -> Result<Option<Metadata>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("inspect {}", path.display())),
    };
    ensure!(
        metadata.is_dir() || metadata.is_file(),
        "EDIT-PATH: link or special file: {}",
        path.display()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            !metadata.is_file() || metadata.nlink() == 1,
            "EDIT-PATH: hard-linked file: {}",
            path.display()
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        ensure!(
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "EDIT-PATH: reparse point: {}",
            path.display()
        );
    }
    Ok(Some(metadata))
}

pub(super) fn card_paths(directory: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for subdirectory in
        fs::read_dir(directory).with_context(|| format!("read {}", directory.display()))?
    {
        let subdirectory = subdirectory?.path();
        if checked(&subdirectory)?.is_some_and(|metadata| metadata.is_dir()) {
            for entry in fs::read_dir(subdirectory)? {
                let path = entry?.path();
                if path.extension().is_some_and(|ext| ext == "md") {
                    ensure!(
                        checked(&path)?.is_some_and(|metadata| metadata.is_file()),
                        "EDIT-PATH: expected a card file: {}",
                        path.display()
                    );
                    paths.push(path);
                }
            }
        }
    }
    paths.sort();
    Ok(paths)
}

fn refuse_link_open(options: &mut OpenOptions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
}

#[cfg(unix)]
pub(super) fn lock_directory(directory: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(directory)?;
    rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive)?;
    Ok(file)
}

#[cfg(not(unix))]
pub(super) fn lock_directory(directory: &Path) -> Result<File> {
    let path = scoped(directory, Path::new(".writing-editor.lock"))?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    refuse_link_open(&mut options);
    let file = options.open(&path)?;
    checked(&path)?;
    file.lock()?;
    Ok(file)
}
