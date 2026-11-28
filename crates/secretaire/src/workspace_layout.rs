//! On-disk paths for workspace-owned records. Attachment IDs on the wire are
//! independent of the workspace layout.

use crate::l10n::{cli_format, cli_text};
pub(crate) mod migration;
pub(crate) use migration::cli;

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

pub(crate) const FORMAT_MARKER: &str = "fuzukue-workspace-layout-v1";
pub(crate) const PRIVATE: &str = ".fuzukue";
pub(crate) const VERSION: &str = ".fuzukue/layout-version";
pub(crate) const VERSION_CONTENT: &str = "1\n";
pub(crate) const IGNORE_RULES: &str =
    "# Fuzukue workspace records\n.fuzukue/\n.labo/\n/threads/\n/inbox/\n/outbox/\n/target/recipe-logs/\n";
const JOURNAL: &str = ".fuzukue/layout-migration.json";
const LEGACY_THREADS: &str = "threads";
const PRIVATE_THREADS: &str = ".fuzukue/threads";
const LEGACY_UPLOADS: &str = "inbox";
const PRIVATE_UPLOADS: &str = ".fuzukue/inbox";
const LEGACY_OUTBOX: &str = "outbox";
const PRIVATE_OUTBOX: &str = ".fuzukue/outbox";
const LEGACY_LOGS: &str = "target/recipe-logs";
const PRIVATE_LOGS: &str = ".fuzukue/recipe-logs";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Layout {
    Legacy,
    Private,
}

impl Layout {
    pub(crate) fn read(root: &Path) -> Result<Self> {
        if !directory(root, Path::new(PRIVATE), false)?.exists() {
            return Ok(Self::Legacy);
        }
        let path = root.join(VERSION);
        let Some(meta) = metadata(&path)? else { return Ok(Self::Legacy) };
        ensure!(meta.is_file(), cli_format("layout-marker-invalid", &[("path", path.display().to_string())]));
        if fs::read(&path)? == VERSION_CONTENT.as_bytes() {
            Ok(Self::Private)
        } else {
            anyhow::bail!(cli_format("layout-version-unsupported", &[("path", path.display().to_string())]))
        }
    }

    fn set(self, root: &Path) -> Result<()> {
        match self {
            Self::Private => {
                directory(root, Path::new(PRIVATE), true)?;
                crate::durable::write(&root.join(VERSION), |file| {
                    Ok(file.write_all(VERSION_CONTENT.as_bytes())?)
                })
            }
            Self::Legacy => {
                if Self::read(root)? == Self::Private {
                    fs::remove_file(root.join(VERSION))?;
                    crate::durable::sync_dir(&root.join(PRIVATE))?;
                }
                Ok(())
            }
        }
    }

    pub(crate) fn thread_root(self) -> &'static str {
        match self {
            Self::Legacy => LEGACY_THREADS,
            Self::Private => PRIVATE_THREADS,
        }
    }

    pub(crate) fn thread_roots(self) -> [&'static str; 2] {
        match self {
            Self::Legacy => [LEGACY_THREADS, PRIVATE_THREADS],
            Self::Private => [PRIVATE_THREADS, LEGACY_THREADS],
        }
    }

    pub(crate) fn uploads(self) -> &'static str {
        match self {
            Self::Legacy => LEGACY_UPLOADS,
            Self::Private => PRIVATE_UPLOADS,
        }
    }

    pub(crate) fn recipe_logs(self) -> &'static str {
        match self {
            Self::Legacy => LEGACY_LOGS,
            Self::Private => PRIVATE_LOGS,
        }
    }

    pub(crate) fn outbox(self) -> &'static str {
        match self {
            Self::Legacy => LEGACY_OUTBOX,
            Self::Private => PRIVATE_OUTBOX,
        }
    }
}

pub(crate) fn metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    match path.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

/// Check every path component before opening or creating descendants.
pub(crate) fn directory(root: &Path, relative: &Path, create: bool) -> Result<PathBuf> {
    let mut path = root.to_owned();
    for part in relative.components() {
        let Component::Normal(name) = part else { anyhow::bail!(cli_text("layout-record-path")) };
        path.push(name);
        if create && metadata(&path)?.is_none() {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = fs::DirBuilder::new();
            if name == PRIVATE {
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => crate::durable::sync_dir(path.parent().unwrap())?,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        if let Some(meta) = metadata(&path)? {
            ensure!(meta.is_dir(), cli_format("layout-expected-directory", &[("path", path.display().to_string())]));
        }
    }
    Ok(path)
}

pub(crate) fn thread_directory(
    root: &Path, relative: &str, create: bool,
) -> Result<PathBuf> {
    directory(root, Path::new(relative), create)
}

pub(crate) fn private_records(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str() == PRIVATE)
        || path.starts_with(LEGACY_THREADS)
}

/// A live server holds a shared lease. Offline maintenance holds it exclusively.
pub(crate) fn server_lease(root: &Path) -> Result<Lease> {
    let lease = Lease::acquire(root, rustix::fs::FlockOperation::NonBlockingLockShared)
        .context(cli_text("layout-maintenance-running"))?;
    Layout::read(root)?;
    require_idle(root)?;
    crate::memos::require_idle(root)?;
    Ok(lease)
}

pub(crate) struct Lease(File);

impl Lease {
    pub(crate) fn acquire(root: &Path, operation: rustix::fs::FlockOperation) -> Result<Self> {
        let file = File::open(root)?;
        rustix::fs::flock(&file, operation)?;
        Ok(Self(file))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // A concurrent fork can briefly retain the file description before
        // exec closes the descriptor. Release the lock without relying on close.
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

pub(crate) fn requires_private_reader(root: &Path) -> Result<bool> {
    if Layout::read(root)? == Layout::Private || metadata(&root.join(JOURNAL))?.is_some() {
        return Ok(true);
    }
    for relative in [PRIVATE_THREADS, PRIVATE_UPLOADS, PRIVATE_OUTBOX, PRIVATE_LOGS] {
        let path = directory(root, Path::new(relative), false)?;
        if path.is_dir() && fs::read_dir(path)?.next().is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn require_idle(root: &Path) -> Result<()> {
    ensure!(metadata(&root.join(JOURNAL))?.is_none(),
        cli_format("layout-maintenance-interrupted", &[("path", format!("{root:?}"))]));
    Ok(())
}

pub(crate) fn initialize(root: &Path) -> Result<()> {
    update_gitignore(root)?;
    Layout::Private.set(root)
}

pub(crate) fn update_gitignore(root: &Path) -> Result<()> {
    // The unanchored rule also covers private comment drafts inside decks.
    let rules = IGNORE_RULES.as_bytes();
    let path = root.join(".gitignore");
    let existing = metadata(&path)?;
    let mut bytes = if let Some(meta) = &existing {
        ensure!(meta.is_file(), cli_format("layout-gitignore-regular", &[("path", path.display().to_string())]));
        fs::read(&path)?
    } else {
        Vec::new()
    };
    if bytes.ends_with(rules) {
        return Ok(());
    }
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    bytes.extend_from_slice(rules);
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(&bytes)?;
    if let Some(meta) = existing {
        temp.as_file().set_permissions(meta.permissions())?;
    }
    crate::durable::persist(temp, path)?;
    Ok(())
}
