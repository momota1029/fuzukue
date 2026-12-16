//! One event batch, one trusted deck. The event selects no builders or roots.
use super::{build, editor, hash, Harness};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_EVENT: u64 = 256 * 1024;

pub(super) fn run(root: Option<&Path>) -> Result<i32> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(MAX_EVENT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_EVENT, "writing event too large");
    let event: Value = serde_json::from_slice(&bytes)?;
    ensure!(event.is_object(), "expected a writing event");
    let root = editor::editor_root(root)?;
    if let Some(changed) = event["changed"].as_bool() {
        if !changed {
            return Ok(0);
        }
        let relative = event["path"].as_str().context("missing saved card path")?;
        let id = event["id"].as_str().context("missing saved card ID")?;
        let revision = event["revision"]
            .as_str()
            .context("missing saved revision")?;
        let path = editor::scoped(&root, Path::new(relative))?;
        ensure!(
            super::ID.is_match(id) && path.file_stem().and_then(|s| s.to_str()) == Some(id),
            "expected saved card ID"
        );
        return refresh(&root, Trigger::Saved { path, id, revision });
    }
    let cwd = std::env::current_dir()?.canonicalize()?;
    let base = cwd.join(event["cwd"].as_str().unwrap_or(""));
    let input = &event["tool_input"];
    let paths = event["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .chain([&input["file_path"], &input["notebook_path"]])
        .chain(
            input["edits"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|edit| &edit["file_path"]),
        )
        .filter_map(Value::as_str)
        .map(|path| base.join(path))
        .filter(|path| path.starts_with(&root))
        .collect::<Vec<_>>();
    if paths.is_empty() {
        return Ok(0);
    }

    refresh(&root, Trigger::Paths(paths))
}

enum Trigger<'a> {
    Paths(Vec<PathBuf>),
    Saved {
        path: PathBuf,
        id: &'a str,
        revision: &'a str,
    },
    Watch(&'a [u8]),
}

pub(super) fn sources(h: &Harness) -> Result<Vec<PathBuf>> {
    let mut sources = vec![
        editor::configured_path(h, "structure", "structure.yaml")?,
        editor::scoped(&h.root, Path::new("style.toml"))?,
    ];
    for (key, default) in [
        ("preamble", ""),
        ("macros", "macros.tex"),
        ("bibliography", ""),
    ] {
        if !h.setting(key, default).is_empty() {
            sources.push(editor::configured_path(h, key, default)?);
        }
    }
    Ok(sources)
}

// Coalesce saves, hook batches and watcher notifications under one output lock.
fn refresh(root: &Path, trigger: Trigger<'_>) -> Result<i32> {
    let _lock = editor::lock_directory(root)?;
    let config = editor::scoped(root, Path::new("harness.toml"))?;
    let initial = fs::read(&config)?;
    if let Trigger::Watch(expected) = &trigger {
        ensure!(
            initial.as_slice() == *expected,
            "harness.toml changed, restart watch"
        );
    }
    let mut h = Harness::load(Some(root))?;
    let cards = editor::configured_path(&h, "cards_dir", "cards")?;
    let sources = sources(&h)?;
    let card_path = |path: &Path| {
        path.extension().is_some_and(|ext| ext == "md")
            && path.parent().and_then(Path::parent) == Some(&cards)
    };
    match trigger {
        Trigger::Paths(paths) => {
            ensure!(
                !paths.contains(&config),
                "review harness.toml and run build --no-pdf manually"
            );
            if !paths
                .iter()
                .any(|path| sources.contains(path) || card_path(path))
            {
                return Ok(0);
            }
        }
        Trigger::Saved { path, id, revision } => {
            ensure!(card_path(&path), "expected a saved Writing card");
            editor::checked_revision(id, &editor::source_text(&path)?, Some(revision))?;
        }
        Trigger::Watch(_) => {}
    }
    ensure!(
        !h.cfg.contains_key("html_index"),
        "use a manual build for a shared html_index"
    );
    let files = editor::card_paths(&cards)?;
    let source = h.source_hash()?;
    let (current, outputs) = snapshot(&h, &source)?;
    if current {
        return Ok(0);
    }
    h.hook_outputs = Some(outputs);
    let (cards, errors) = h.parse_cards(files, |path| {
        editor::source_text(path).map(|s| editor::normalized(&s))
    })?;
    ensure!(
        source == h.source_hash()? && fs::read(config)? == initial,
        "writing inputs changed, retry"
    );
    let status = build::build(&h, &cards, errors, true, &source)?;
    ensure!(h.source_hash()? == source, "writing inputs changed, retry");
    Ok(status)
}

// Check every destination before touching even the first one. A manual build
// establishes ownership for outputs predating the digest in the stamp.
pub(super) fn snapshot(h: &Harness, source: &str) -> Result<(bool, Outputs)> {
    let mut baseline = Outputs::new();
    let mut limits = BTreeMap::new();
    let paper = editor::configured_path(h, "paper_dir", "paper")?;
    let html = editor::configured_path(h, "html_out", "html")?;
    let stamps = editor::scoped(&paper, Path::new(".build-stamps"))?;
    let mut outputs = BTreeMap::<String, PathBuf>::new();
    outputs.insert(
        "read".into(),
        editor::scoped(&html, Path::new("read.html"))?,
    );
    outputs.insert(
        "html".into(),
        editor::scoped(&html, Path::new("index.html"))?,
    );
    let config = h.cfg.get("build").and_then(toml::Value::as_table);
    for (name, sections) in build::targets(config)? {
        let path = editor::scoped(&paper, Path::new(name))?;
        let file = path
            .file_name()
            .context("missing output name")?
            .to_string_lossy();
        ensure!(
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("tex"))
                && !file.eq_ignore_ascii_case("main.tex"),
            "invalid TeX output"
        );
        let key = format!("tex:{file}");
        limits.insert(key.clone(), sections);
        ensure!(
            outputs.insert(key, path).is_none(),
            "duplicate TeX output name"
        );
    }
    let mut current = true;
    for (key, path) in outputs {
        let stamp = editor::scoped(&stamps, Path::new(&format!("{}.json", hash(&key))))?;
        let data = stamp.try_exists()?.then(|| fs::read(&stamp)).transpose()?;
        // Typesetting may take several passes. Detect an external change to
        // an output's ownership record even when its content stayed the same.
        baseline.insert(stamp, data.as_ref().map(hash));
        if !path.try_exists()? {
            baseline.insert(path, None);
            current = false;
            continue;
        }
        let stamp: Value = serde_json::from_slice(
            data.as_deref().context("untracked output, review before manual build")?,
        )?;
        ensure!(
            stamp["output"] == key && stamp["digest"] == hash(fs::read(&path)?),
            "output edited or missing digest, review before manual build: {}",
            path.display()
        );
        current &= stamp["source"] == source
            && stamp["sections"] == serde_json::json!(limits.get(&key).copied().flatten());
        baseline.insert(
            path,
            Some(
                stamp["digest"]
                    .as_str()
                    .context("invalid digest")?
                    .to_owned(),
            ),
        );
    }
    Ok((current, baseline))
}

pub(super) type Outputs = BTreeMap<PathBuf, Option<String>>;

pub(super) fn publish(
    h: &Harness,
    baseline: &Outputs,
    path: &Path,
    bytes: &[u8],
    source: &str,
) -> Result<()> {
    use std::io::Write;
    let relative = path.strip_prefix(&h.root)?;
    let path = editor::scoped(&h.root, relative)?;
    let expected = baseline.get(&path).context("unexpected hook target")?;
    let directory = path.parent().context("missing output directory")?;
    fs::create_dir_all(directory)?;
    let mut stage = tempfile::NamedTempFile::new_in(directory)?;
    stage.write_all(bytes)?;
    ensure!(h.source_hash()? == source, "writing inputs changed, retry");
    editor::scoped(&h.root, relative)?;
    if let Some(digest) = expected {
        stage
            .as_file()
            .set_permissions(fs::metadata(&path)?.permissions())?;
        ensure!(
            &hash(fs::read(&path)?) == digest,
            "output changed during build"
        );
        stage.persist(path)?;
    } else {
        stage.persist_noclobber(path)?;
    }
    Ok(())
}

/// Observe only a trusted deck. A native event is a wake-up hint, never a
/// choice of files or commands. A periodic scan also covers missed events.
pub(super) fn watch(root: Option<&Path>, once: bool) -> Result<i32> {
    use notify::{Event, EventKind, RecursiveMode, Watcher};
    use std::{
        sync::mpsc::{sync_channel, RecvTimeoutError},
        time::Duration,
    };
    let root = editor::editor_root(root)?;
    let config = editor::scoped(&root, Path::new("harness.toml"))?;
    let initial = fs::read(&config)?;
    if once {
        return refresh(&root, Trigger::Watch(&initial));
    }
    let h = Harness::load(Some(&root))?;
    let cards = editor::configured_path(&h, "cards_dir", "cards")?;
    let mut inputs = sources(&h)?;
    inputs.push(config.clone());
    let (tx, rx) = sync_channel(1);
    let watcher = notify::RecommendedWatcher::new(
        move |event: notify::Result<Event>| {
            let relevant = match event {
                Ok(event) => {
                    !matches!(event.kind, EventKind::Access(_))
                        && (event.need_rescan()
                            || event
                                .paths
                                .iter()
                                .any(|path| inputs.contains(path) || path.starts_with(&cards)))
                }
                Err(_) => true,
            };
            if relevant {
                let _ = tx.try_send(());
            }
        },
        notify::Config::default().with_follow_symlinks(false),
    )
    .and_then(|mut watcher| {
        watcher.watch(&root, RecursiveMode::Recursive)?;
        Ok(watcher)
    });
    if let Err(error) = &watcher {
        eprintln!("watch: {error}, polling manuscript inputs");
    }
    let mut timeout = Duration::ZERO;
    let mut reported = None;
    let mut polled = None;
    let mut last_check = std::time::Instant::now();
    loop {
        if watcher.is_ok() {
            match rx.recv_timeout(timeout) {
                Ok(()) => {
                    timeout = Duration::from_millis(350);
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => anyhow::bail!("writing watcher stopped"),
                Err(RecvTimeoutError::Timeout) => {}
            }
            timeout = Duration::from_secs(30);
        } else {
            // Some macOS sandboxes cannot create FSEvent streams. Poll only
            // checked manuscript inputs, without following workspace links.
            std::thread::sleep(timeout);
            timeout = Duration::from_secs(1);
        }
        editor::scoped(&root, Path::new("harness.toml"))?;
        ensure!(
            fs::read(&config)? == initial,
            "harness.toml changed, review it before restarting watch"
        );
        if watcher.is_err() {
            let mut files =
                editor::card_paths(&editor::configured_path(&h, "cards_dir", "cards")?)?;
            files.extend(sources(&h)?);
            let state: Vec<_> = files
                .into_iter()
                .map(|path| {
                    let modified = fs::symlink_metadata(&path)
                        .ok()
                        .map(|m| (m.modified().ok(), m.len()));
                    (path, modified)
                })
                .collect();
            if polled.as_ref() == Some(&state) && last_check.elapsed() < Duration::from_secs(30) {
                continue;
            }
            polled = Some(state);
            last_check = std::time::Instant::now();
        }
        let error = refresh(&root, Trigger::Watch(&initial))
            .err()
            .map(|e| format!("{e:#}"));
        if error != reported {
            if let Some(message) = &error {
                eprintln!("watch: {message}");
            }
            reported = error;
        }
    }
}
