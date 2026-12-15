use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};

use super::super::check::passages::local_workspace;
use super::super::{hash, read, Root, ID};
use super::figures::FigureRoots;

pub(super) fn local(root: &Path, base: &Path, name: &str) -> Result<PathBuf> {
    walk_local(root, base, name, checked)
}

pub(super) fn walk_local(
    root: &Path,
    base: &Path,
    name: &str,
    mut visit: impl FnMut(&Path) -> Result<()>,
) -> Result<PathBuf> {
    ensure!(
        !name.is_empty() && !name.contains([':', '\\']),
        "READER-PATH: invalid path {name}"
    );
    let mut path = base.to_owned();
    for part in Path::new(name).components() {
        match part {
            Component::Normal(part) => path.push(part),
            Component::CurDir => continue,
            Component::ParentDir if path != root => {
                path.pop();
            }
            _ => bail!("READER-PATH: path leaves harness: {name}"),
        }
        visit(&path)?;
    }
    Ok(path)
}

pub(super) fn checked(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => ensure!(
            !meta.file_type().is_symlink() && (meta.is_dir() || meta.is_file()),
            "READER-PATH: symlink or special file: {}",
            path.display()
        ),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("inspect {}", path.display())),
    }
    Ok(())
}

pub(super) fn tree(path: &Path, depth: usize) -> Result<()> {
    checked(path)?;
    if path.exists() {
        for entry in walkdir::WalkDir::new(path).max_depth(depth) {
            checked(entry?.path())?;
        }
    }
    Ok(())
}

pub(super) fn preflight(root: &Root, config: &toml::Table, figures: Option<&FigureRoots<'_>>) -> Result<()> {
    let path = |name: &str| local(&root.path, &root.path, name);
    let workspace = local_workspace(root);
    let workspace_path = |name: &str| local(workspace, &root.path, name);
    if let Some(reader) = config.get("reader") {
        for field in ["claim_readings", "paragraph_ledger", "translation"] {
            if let Some(name) = reader.get(field).and_then(toml::Value::as_str) {
                path(name)?;
            }
        }
    }
    if let Some(namespaces) = config
        .get("writing_harnesses")
        .and_then(toml::Value::as_table)
    {
        for name in namespaces.values().filter_map(toml::Value::as_str) {
            let directory = workspace_path(name)?;
            let config = local(workspace, &directory, "harness.toml")?;
            let config: toml::Table = if config.is_file() {
                toml::from_str(&read(&config)?)?
            } else {
                toml::Table::new()
            };
            let cards = config
                .get("cards_dir")
                .and_then(toml::Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or("cards");
            tree(&local(workspace, &directory, cards)?, 2)?;
        }
    }
    path("runs")?;
    for (id, card) in &root.cards {
        ensure!(ID.is_match(id), "READER-PATH: invalid card ID {id}");
        path(&format!("runs/{id}.json"))?;
        for evidence in card.refs("evidence") {
            ensure!(
                ID.is_match(evidence),
                "READER-PATH: invalid evidence ID {evidence}"
            );
            path(&format!("runs/{evidence}.json"))?;
        }
        for field in ["code_root", "file", "image"] {
            if let Some(name) = card.get(field).as_str().filter(|name| !name.is_empty()) {
                if field == "image" {
                    if let Some(figures) = figures {
                        figures.resolve(name)?;
                    } else {
                        path(name)?;
                    }
                } else {
                    workspace_path(name)?;
                }
            }
        }
        let code = card.get("code");
        let source_path = |source: Option<&str>| -> Result<Option<PathBuf>> {
            source
                .and_then(|id| root.card(id))
                .and_then(|card| card.get("code_root").as_str())
                .filter(|directory| !directory.is_empty())
                .map(workspace_path)
                .transpose()
        };
        if let Some(file) = code["file"].as_str() {
            if let Some(directory) = source_path(code["src"].as_str())? {
                local(workspace, &directory, file)?;
            }
        }
        if let Some(directory) = source_path(card.get("src").as_str())? {
            for file in card.refs("files") {
                local(workspace, &directory, file)?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Edition {
    Full,
    RouteOnly,
}

impl Edition {
    fn manifest(self) -> &'static str {
        match self {
            Self::Full => ".method-reader.json",
            Self::RouteOnly => ".method-route-reader.json",
        }
    }

    pub(super) fn asset_dir(self) -> &'static str {
        match self {
            Self::Full => "assets/translation",
            Self::RouteOnly => "assets/route",
        }
    }
}

pub(super) fn out_path(
    root: &Path,
    route: &str,
    explicit: Option<&str>,
    edition: Edition,
) -> Result<PathBuf> {
    let destination = if let Some(explicit) = explicit {
        ensure!(!explicit.is_empty(), "READER-OUT: empty destination");
        let absolute = std::env::current_dir()?.canonicalize()?.join(explicit);
        let mut destination = PathBuf::new();
        for part in absolute.components() {
            ensure!(
                !matches!(part, Component::ParentDir),
                "READER-OUT: parent traversal: {explicit}"
            );
            destination.push(part);
            checked(&destination)?;
        }
        destination
    } else {
        let suffix = match edition {
            Edition::Full => "reader",
            Edition::RouteOnly => "route-only",
        };
        local(root, root, &format!("out/{route}-{suffix}"))?
    };
    if edition == Edition::RouteOnly {
        let output_root = root.join("out");
        ensure!(
            destination.starts_with(&output_root) && destination != output_root,
            "READER-OUT: route-only destination must be under the harness out directory"
        );
        for ancestor in destination
            .ancestors()
            .skip(1)
            .take_while(|path| path.starts_with(&output_root))
        {
            for kind in [Edition::Full, Edition::RouteOnly] {
                ensure!(
                    fs::symlink_metadata(ancestor.join(kind.manifest()))
                        .is_err_and(|error| error.kind() == ErrorKind::NotFound),
                    "READER-OUT: destination is inside a managed edition"
                );
            }
        }
    }
    Ok(destination)
}

pub(super) fn publish(
    out: &Path,
    artifacts: &BTreeMap<String, Vec<u8>>,
    edition: Edition,
) -> Result<()> {
    let parent = out
        .parent()
        .context("READER-OUT: missing parent directory")?;
    checked(out)?;
    fs::create_dir_all(parent)?;
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    let _lock = {
        use rustix::fs::{flock, open, FlockOperation, Mode, OFlags};
        let fd = open(
            parent,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW,
            Mode::empty(),
        )?;
        flock(&fd, FlockOperation::LockExclusive)?;
        fd
    };
    checked(out)?;
    let exists = out.exists();
    if exists {
        verify_previous(out, edition)?;
    }
    let stage = tempfile::Builder::new()
        .prefix(".method-reader-")
        .tempdir_in(parent)?;
    let mut manifest = BTreeMap::new();
    for (name, bytes) in artifacts {
        let file = stage.path().join(name);
        fs::create_dir_all(file.parent().context("artifact parent")?)?;
        fs::write(file, bytes)?;
        manifest.insert(name, hash(bytes));
    }
    fs::write(
        stage.path().join(edition.manifest()),
        serde_json::to_vec(&manifest)?,
    )?;
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    {
        use rustix::fs::{renameat_with, RenameFlags};
        let flag = if exists {
            RenameFlags::EXCHANGE
        } else {
            RenameFlags::NOREPLACE
        };
        renameat_with(
            &_lock,
            stage.path().file_name().context("staging directory name")?,
            &_lock,
            out.file_name().context("output directory name")?,
            flag,
        )
        .with_context(|| format!("READER-OUT: publish {}", out.display()))?;
        // After an exchange the previous edition is at the temporary path.
    }
    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    {
        ensure!(
            !exists,
            "READER-OUT: atomic replacement unavailable on this platform; use a fresh directory"
        );
        fs::rename(stage.path(), out)?;
    }
    Ok(())
}

fn verify_previous(out: &Path, edition: Edition) -> Result<()> {
    let mut entries =
        fs::read_dir(out).with_context(|| format!("READER-OUT: {}", out.display()))?;
    if entries.next().transpose()?.is_none() {
        ensure!(
            edition == Edition::Full,
            "READER-OUT: use a fresh directory for an unmanaged edition"
        );
        return Ok(());
    }
    let file = local(out, out, edition.manifest())?;
    let manifest: BTreeMap<String, String> = serde_json::from_str(
        &read(&file).context("READER-OUT: use a fresh directory for an unmanaged edition")?,
    )?;
    let mut seen = 0;
    for entry in walkdir::WalkDir::new(out).min_depth(1) {
        let entry = entry?;
        let name = super::super::super::portable_path(entry.path().strip_prefix(out)?);
        if entry.file_type().is_dir() {
            ensure!(
                ["assets", edition.asset_dir()].contains(&name.as_str()),
                "READER-OUT: unmanaged directory {name}"
            );
            continue;
        }
        ensure!(
            entry.file_type().is_file(),
            "READER-OUT: unsafe entry {name}"
        );
        if name != edition.manifest() {
            let managed = matches!(name.as_str(), "index.html" | "code.html")
                || (edition == Edition::Full && name == "faithful.html")
                || name
                    .strip_prefix(edition.asset_dir())
                    .and_then(|name| name.strip_prefix('/'))
                    .is_some_and(|name| !name.contains('/'));
            ensure!(
                managed
                    && manifest.get(&name).is_some_and(|digest| {
                        fs::read(entry.path()).is_ok_and(|bytes| hash(bytes) == *digest)
                    }),
                "READER-OUT: unmanaged or edited file {name}"
            );
            seen += 1;
        }
    }
    ensure!(
        seen == manifest.len(),
        "READER-OUT: previous edition is incomplete"
    );
    Ok(())
}
