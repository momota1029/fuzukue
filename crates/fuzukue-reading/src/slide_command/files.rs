use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{ensure, Context, Result};
use fuzukue_reading::deck::{self, BeamerBundle, Deck};
use tempfile::NamedTempFile;

// Check each directory before descending. Checking just the last path component
// would allow a link in a nested figure path or the output directory.
fn directory(path: &Path) -> Result<PathBuf> {
    ensure!(!path.as_os_str().is_empty(), "missing directory");
    let mut dir = PathBuf::new();
    for part in path.components() {
        dir.push(part);
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        let meta = fs::symlink_metadata(&dir)
            .with_context(|| format!("inspect directory {}", dir.display()))?;
        ensure!(
            meta.is_dir() && !link(&meta),
            "expected directory without links: {}",
            dir.display()
        );
    }
    Ok(dir.canonicalize()?)
}

fn link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes junctions and other reparse points.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !link(&meta),
        "expected regular file without links"
    );
    ensure!(meta.len() <= limit as u64, "input exceeds {limit} bytes");
    let file = File::open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // Do not read a replacement swapped in between inspection and open.
        let opened = file.metadata()?;
        ensure!(
            (opened.dev(), opened.ino()) == (meta.dev(), meta.ino()),
            "input changed during open"
        );
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "input exceeds {limit} bytes");
    Ok(bytes)
}

pub(super) fn text(path: &Path, limit: usize) -> Result<String> {
    let bytes = read(path, limit).with_context(|| format!("read {}", path.display()))?;
    String::from_utf8(bytes).with_context(|| format!("expected UTF-8 in {}", path.display()))
}

pub(super) fn import_images(tex: &str, dir: &Path) -> Result<Deck> {
    let root = directory(dir)?;
    deck::from_beamer_with_resolver(tex, |name| {
        let relative = Path::new(name);
        ensure!(
            relative
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
            "expected relative image name"
        );
        let path = root.join(relative);
        let parent = directory(path.parent().context("missing image directory")?)?;
        ensure!(parent.starts_with(&root), "image outside --images");
        read(&path, deck::MAX_IMAGE)
            .map(Some)
            .with_context(|| format!("read image {name:?}"))
    })
}

fn parent(path: &Path) -> Result<PathBuf> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty());
    directory(dir.unwrap_or(Path::new(".")))
}

fn create(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(path.parent().context("missing output directory")?)?;
    tmp.write_all(bytes)?;
    tmp.persist_noclobber(path)
        .with_context(|| format!("create new file {}", path.display()))?;
    Ok(())
}

pub(super) fn write(out: &Path, bytes: &[u8]) -> Result<()> {
    let path = parent(out)?.join(out.file_name().context("missing output name")?);
    create(&path, bytes)
}

pub(super) fn bundle(out: &Path, bundle: BeamerBundle) -> Result<()> {
    let dir = parent(out)?;
    let leaf = out.file_name().context("missing output name")?;
    let mut files = Vec::new();
    for (name, bytes) in bundle.assets {
        ensure!(
            Path::new(&name).file_name() == Some(name.as_ref()),
            "expected a sidecar file name"
        );
        files.push((dir.join(name), bytes));
    }
    files.push((dir.join(leaf), bundle.tex.into_bytes()));

    // Check the entire set (including dangling links) before writing anything.
    // Publish the TeX last and roll back newly created siblings on errors.
    for (path, _) in &files {
        ensure!(
            matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound),
            "cannot create new file {}",
            path.display()
        );
    }
    for (index, (path, bytes)) in files.iter().enumerate() {
        if let Err(error) = create(path, bytes) {
            for (created, _) in &files[..index] {
                if let Err(err) = fs::remove_file(created) {
                    eprintln!("warning: could not remove {}: {err}", created.display());
                }
            }
            return Err(error);
        }
    }
    Ok(())
}
