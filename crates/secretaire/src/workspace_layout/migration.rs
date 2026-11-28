//! Offline, checksum-verified movement of workspace records.

use crate::l10n::{cli_format, cli_text};
#[cfg(test)]
mod tests;

use super::*;
use anyhow::bail;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::io::{self, Read};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Direction {
    Apply,
    Rollback,
}

impl Direction {
    fn layouts(self) -> (Layout, Layout) {
        match self {
            Self::Apply => (Layout::Legacy, Layout::Private),
            Self::Rollback => (Layout::Private, Layout::Legacy),
        }
    }

    fn roots(self) -> [(&'static str, &'static str); 3] {
        let (from, to) = self.layouts();
        [
            (from.thread_root(), to.thread_root()),
            (from.uploads(), to.uploads()),
            (from.outbox(), to.outbox()),
        ]
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    source: PathBuf,
    destination: PathBuf,
    digest: String,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    direction: Direction,
    archive: PathBuf,
    sha256: Option<String>,
    entries: Vec<Entry>,
}

pub(crate) fn cli(args: impl Iterator<Item = OsString>) -> Result<()> {
    let args: Vec<_> = args.collect();
    if matches!(args.as_slice(), [help] if help == "--help" || help == "-h") {
        println!("{}", cli_text("layout-usage"));
        return Ok(());
    }
    let [action, root, rest @ ..] = args.as_slice() else {
        bail!(cli_text("layout-usage"));
    };
    let root = Path::new(root).canonicalize()?;
    ensure!(root.is_dir(), cli_text("layout-workspace-directory"));
    match (action.to_str(), rest) {
        (Some("plan"), []) => preview(&root, Direction::Apply),
        (Some("plan"), [direction]) if direction == "rollback" => preview(&root, Direction::Rollback),
        (Some("apply"), [backup]) => migrate(&root, Path::new(backup), Direction::Apply, |_| Ok(())),
        (Some("rollback"), [backup]) => migrate(&root, Path::new(backup), Direction::Rollback, |_| Ok(())),
        (Some("backup"), [backup]) => backup_records(&root, Path::new(backup)),
        (Some(action @ ("memo-plan" | "memo-apply" | "memo-rollback" | "memo-backup")), args) =>
            crate::memos::migration(action, &root, args),
        _ => bail!(cli_text("layout-invalid-command")),
    }
}

pub(crate) fn lease(root: &Path) -> Result<Lease> {
    Lease::acquire(root, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .context(cli_text("layout-stop-server"))
}

pub(crate) fn archive_path(root: &Path, path: &Path) -> Result<PathBuf> {
    let parent = path.parent().filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new(".")).canonicalize()?;
    ensure!(!parent.starts_with(root), cli_text("layout-backup-outside-workspace"));
    Ok(parent.join(path.file_name().context(cli_text("layout-backup-filename"))?))
}

fn tracked(root: &Path) -> Result<()> {
    // Include nested per-deck private directories. The index itself is read-only.
    let output = Command::new("git").current_dir(root)
        .env_remove("GIT_DIR").env_remove("GIT_WORK_TREE").env_remove("GIT_INDEX_FILE")
        .args(["ls-files", "-z", "--", "threads", "inbox", "outbox", "target/recipe-logs",
            "memos", ":(glob)**/.fuzukue/**", ":(glob)**/.labo/**"])
        .output()?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        ensure!(error.contains("not a git repository"), "git ls-files: {error}");
        return Ok(());
    }
    for path in output.stdout.split(|byte| *byte == 0).filter(|path| !path.is_empty()) {
        println!("{}", cli_format("layout-tracked", &[("path", format!("{:?}", String::from_utf8_lossy(path)))]));
    }
    Ok(())
}

fn collect(root: &Path, direction: Direction) -> Result<Vec<Entry>> {
    let (from, to) = direction.layouts();
    let mut paths = Vec::new();
    for (source, target) in direction.roots() {
        let dir = directory(root, Path::new(source), false)?;
        if dir.is_dir() {
            for child in fs::read_dir(dir)? {
                let name = child?.file_name();
                paths.push((Path::new(source).join(&name), Path::new(target).join(name)));
            }
        }
    }
    let source = PathBuf::from(from.recipe_logs());
    let target = PathBuf::from(to.recipe_logs());
    if directory(root, &source, false)?.is_dir() {
        paths.push((source, target));
    }
    paths.sort();
    paths.into_iter().map(|(source, destination)| {
        directory(root, destination.parent().unwrap(), false)?;
        ensure!(metadata(&root.join(&destination))?.is_none(),
            cli_format("layout-destination-exists", &[("destination", destination.display().to_string()), ("source", source.display().to_string())]));
        let digest = tree_hash(&root.join(&source))?;
        Ok(Entry { source, destination, digest })
    }).collect()
}

fn journal(root: &Path) -> Result<Option<Journal>> {
    let path = root.join(JOURNAL);
    let Some(meta) = metadata(&path)? else { return Ok(None) };
    ensure!(meta.is_file(), cli_text("layout-invalid-journal"));
    let journal: Journal = serde_json::from_reader(File::open(path)?)?;
    let (from, to) = journal.direction.layouts();
    for entry in &journal.entries {
        let valid = journal.direction.roots()
            .into_iter().any(|(src, dst)| {
                entry.source.parent() == Some(Path::new(src))
                    && entry.destination.parent() == Some(Path::new(dst))
                    && entry.source.file_name() == entry.destination.file_name()
            }) || entry.source == Path::new(from.recipe_logs())
                && entry.destination == Path::new(to.recipe_logs());
        ensure!(valid, cli_text("layout-invalid-journal-entry"));
    }
    Ok(Some(journal))
}

fn preview(root: &Path, direction: Direction) -> Result<()> {
    Layout::read(root)?;
    tracked(root)?;
    let entries = if let Some(journal) = journal(root)? {
        println!("{}", cli_format("layout-pending", &[("operation", format!("{:?}", journal.direction)), ("path", format!("{:?}", journal.archive))]));
        journal.entries
    } else {
        println!("{}", cli_format("layout-preview", &[("operation", format!("{direction:?}")), ("path", format!("{root:?}"))]));
        collect(root, direction)?
    };
    for entry in entries {
        println!("{:?} -> {:?}  {}", entry.source, entry.destination, entry.digest);
    }
    Ok(())
}

fn migrate(root: &Path, path: &Path, direction: Direction, mut after_move: impl FnMut(usize) -> Result<()>) -> Result<()> {
    let _lock = lease(root)?;
    let layout = Layout::read(root)?;
    crate::memos::require_idle(root)?;
    let archive = archive_path(root, path)?;
    tracked(root)?;
    let mut journal = match journal(root)? {
        Some(journal) => {
            ensure!(journal.direction == direction && journal.archive == archive,
                cli_format("layout-resume-pending", &[("operation", format!("{:?}", journal.direction)), ("path", format!("{:?}", journal.archive))]));
            journal
        }
        None => {
            let entries = collect(root, direction)?;
            if layout == direction.layouts().1 && entries.is_empty() {
                return Ok(());
            }
            ensure!(metadata(&archive)?.is_none(), cli_format("layout-backup-existing", &[("path", archive.display().to_string())]));
            directory(root, Path::new(PRIVATE), true)?;
            let journal = Journal { direction, archive: archive.clone(), sha256: None, entries };
            crate::durable::json(&root.join(JOURNAL), &journal)?;
            journal
        }
    };
    let digest = if metadata(&archive)?.is_some() {
        let digest = file_hash(&archive)?;
        ensure!(journal.sha256.as_ref() == Some(&digest), cli_text("layout-backup-checksum"));
        digest
    } else {
        // No records may move until a complete, verified archive has been published.
        let mut paths = Vec::new();
        for entry in &journal.entries {
            check(root, &entry.source, &entry.digest)?;
            ensure!(metadata(&root.join(&entry.destination))?.is_none(), cli_text("layout-missing-backup"));
            paths.push(entry.source.clone());
        }
        add_gitignore(root, &mut paths)?;
        let (temp, digest) = prepare_archive(root, &paths, &archive)?;
        for entry in &journal.entries {
            check(root, &entry.source, &entry.digest)?;
        }
        journal.sha256 = Some(digest.clone());
        crate::durable::json(&root.join(JOURNAL), &journal)?;
        publish_archive(temp, &archive)?;
        digest
    };
    println!("{}", cli_format("layout-backup-verified", &[("path", archive.display().to_string()), ("digest", digest.clone())]));
    update_gitignore(root)?;
    for (index, entry) in journal.entries.iter().enumerate() {
        let source = root.join(&entry.source);
        let destination = root.join(&entry.destination);
        directory(root, entry.source.parent().unwrap(), false)?;
        directory(root, entry.destination.parent().unwrap(), false)?;
        if metadata(&source)?.is_some() {
            check(root, &entry.source, &entry.digest)?;
            directory(root, entry.destination.parent().unwrap(), true)?;
            println!("{:?} -> {:?}", entry.source, entry.destination);
            renameat_with(CWD, &source, CWD, &destination, RenameFlags::NOREPLACE)
                .with_context(|| format!("move {} to {}", source.display(), destination.display()))?;
        }
        check(root, &entry.destination, &entry.digest)?;
        crate::durable::sync_dir(destination.parent().unwrap())?;
        crate::durable::sync_dir(source.parent().unwrap())?;
        after_move(index)?;
    }
    direction.layouts().1.set(root)?;
    fs::remove_file(root.join(JOURNAL))?;
    crate::durable::sync_dir(&root.join(PRIVATE))?;
    Ok(())
}

fn add_gitignore(root: &Path, paths: &mut Vec<PathBuf>) -> Result<()> {
    if metadata(&root.join(".gitignore"))?.is_some() {
        paths.push(".gitignore".into());
    }
    Ok(())
}

fn backup_records(root: &Path, path: &Path) -> Result<()> {
    let _lock = lease(root)?;
    Layout::read(root)?;
    require_idle(root)?;
    crate::memos::require_idle(root)?;
    let archive = archive_path(root, path)?;
    ensure!(metadata(&archive)?.is_none(), cli_format("layout-backup-existing", &[("path", archive.display().to_string())]));
    let mut paths = Vec::new();
    for name in [PRIVATE, ".labo", LEGACY_THREADS, LEGACY_UPLOADS, LEGACY_OUTBOX, LEGACY_LOGS] {
        if directory(root, Path::new(name), false)?.is_dir() {
            paths.push(name.into());
        }
    }
    // Comment drafts and other deck-scoped data use their own private dirs.
    let mut traversal = walkdir::WalkDir::new(root).follow_links(false).into_iter();
    while let Some(entry) = traversal.next() {
        let entry = entry?;
        if entry.depth() == 0 {
            continue;
        }
        let relative = entry.path().strip_prefix(root)?;
        let name = entry.file_name().to_str();
        if entry.depth() > 1 && matches!(name, Some(".fuzukue" | ".labo")) {
            ensure!(entry.file_type().is_dir(), cli_format("layout-private-data-path", &[("path", entry.path().display().to_string())]));
            paths.push(relative.to_owned());
            traversal.skip_current_dir();
        } else if entry.file_type().is_dir() && matches!(name,
            Some(".git" | ".fuzukue" | ".labo" | "threads" | "inbox" | "outbox" | "target" | ".lake" | "node_modules" | ".venv" | "build"))
        {
            traversal.skip_current_dir();
        }
    }
    add_gitignore(root, &mut paths)?;
    let (file, digest) = prepare_archive(root, &paths, &archive)?;
    publish_archive(file, &archive)?;
    println!("{}", cli_format("layout-backup-verified", &[("path", archive.display().to_string()), ("digest", digest.clone())]));
    Ok(())
}

pub(crate) fn prepare_archive(root: &Path, paths: &[PathBuf], archive: &Path) -> Result<(tempfile::NamedTempFile, String)> {
    let parent = archive.parent().unwrap();
    let staging = tempfile::tempdir_in(parent)?;
    for relative in paths {
        let source = root.join(relative);
        let target = staging.path().join(relative);
        fs::create_dir_all(target.parent().unwrap())?;
        copy_verified(&source, &target)?;
    }
    let temp = tempfile::NamedTempFile::new_in(parent)?;
    tar(staging.path(), temp.path(), &["--format=posix", "--create"], &["."])?;
    tar(staging.path(), temp.path(), &["--compare"], &[])?;
    temp.as_file().sync_all()?;
    let digest = file_hash(temp.path())?;
    Ok((temp, digest))
}

fn tar(root: &Path, archive: &Path, args: &[&str], paths: &[&str]) -> Result<()> {
    let output = Command::new("tar").env_remove("TAR_OPTIONS")
        .args(args).arg("--file").arg(archive).arg("--directory").arg(root)
        .args(paths).output().context(cli_text("layout-gnu-tar"))?;
    ensure!(output.status.success(), "tar {}: {}", args.join(" "), String::from_utf8_lossy(&output.stderr));
    Ok(())
}

pub(crate) fn publish_archive(file: tempfile::NamedTempFile, destination: &Path) -> Result<()> {
    file.persist_noclobber(destination)?;
    crate::durable::sync_dir(destination.parent().unwrap())?;
    Ok(())
}

fn check(root: &Path, path: &Path, digest: &str) -> Result<()> {
    ensure!(tree_hash(&root.join(path))? == digest, cli_format("layout-record-changed", &[("path", root.join(path).display().to_string())]));
    Ok(())
}

pub(crate) fn file_hash(path: &Path) -> Result<String> {
    ensure!(fs::symlink_metadata(path)?.is_file(), cli_format("layout-expected-file", &[("path", path.display().to_string())]));
    let mut file = File::open(path)?;
    let mut sha = Sha256::new();
    io::copy(&mut file, &mut sha)?;
    Ok(format!("{:x}", sha.finalize()))
}

pub(crate) fn tree_hash(path: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    hash_tree(path, &mut sha).with_context(|| format!("verify {}", path.display()))?;
    Ok(format!("{:x}", sha.finalize()))
}

fn hash_tree(path: &Path, sha: &mut Sha256) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let meta = fs::symlink_metadata(path)?;
    sha.update(meta.permissions().mode().to_le_bytes());
    if meta.is_file() {
        sha.update(b"F");
        sha.update(meta.len().to_le_bytes());
        let file = File::open(path)?;
        let mut reader = file.take(meta.len());
        ensure!(io::copy(&mut reader, sha)? == meta.len()
            && reader.into_inner().metadata()?.len() == meta.len(), cli_text("layout-file-length-changed"));
    } else {
        ensure!(meta.is_dir(), cli_format("layout-unsupported-entry", &[("path", path.display().to_string())]));
        sha.update(b"D");
        let mut entries = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        sha.update((entries.len() as u64).to_le_bytes());
        for entry in entries {
            let name = entry.file_name();
            let name = name.as_encoded_bytes();
            sha.update((name.len() as u64).to_le_bytes());
            sha.update(name);
            hash_tree(&entry.path(), sha)?;
        }
    }
    Ok(())
}

pub(crate) fn copy_verified(source: &Path, target: &Path) -> Result<()> {
    let digest = tree_hash(source)?;
    copy(source, target)?;
    ensure!(tree_hash(target)? == digest && tree_hash(source)? == digest,
        cli_format("layout-backup-file-checksum", &[("path", source.display().to_string())]));
    Ok(())
}

fn copy(source: &Path, target: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(source)?;
    if meta.is_file() {
        fs::copy(source, target)?;
        let file = File::open(target)?;
        if let Ok(time) = meta.modified() {
            file.set_modified(time)?;
        }
        file.sync_all()?;
    } else {
        ensure!(meta.is_dir(), cli_format("layout-expected-directory", &[("path", source.display().to_string())]));
        fs::create_dir(target)?;
        for child in fs::read_dir(source)? {
            let child = child?;
            copy(&child.path(), &target.join(child.file_name()))?;
        }
        fs::set_permissions(target, meta.permissions())?;
        let dir = File::open(target)?;
        if let Ok(time) = meta.modified() {
            dir.set_modified(time)?;
        }
        dir.sync_all()?;
    }
    Ok(())
}
