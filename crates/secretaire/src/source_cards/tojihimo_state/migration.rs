use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context};
use sha2::{Digest, Sha256};
use tojihimo::publication::sync_directory;

use super::{ensure_directory, open_lock, Failure, Issue, MapLock};
use crate::workspace_layout;

pub(super) const LEGACY_DIR: &str = ".tojihimo";
pub(super) const STATE_DIR: &str = ".fuzukue/tojihimo";

const LEGACY_IGNORE: &str = ".tojihimo-legacy.gitignore";
const IGNORE_RULES: &[u8] = b"*.lock\n.tojihimo-*.tmp\n.tojihimo-legacy.gitignore\n";

pub(super) fn prepare(repository: &Path) -> Result<PathBuf, Failure> {
    let prepare_directories = || -> anyhow::Result<PathBuf> {
        let private = workspace_layout::directory(repository, Path::new(workspace_layout::PRIVATE), true)?;
        workspace_layout::ensure_private_gitignore(&private)?;
        workspace_layout::upgrade_gitignore(repository)?;
        let directory = repository.join(STATE_DIR);
        ensure_directory(&directory)?;
        ensure_state_gitignore(&directory)?;
        Ok(directory)
    };
    let directory = prepare_directories().map_err(storage_failure)?;
    let legacy = repository.join(LEGACY_DIR);
    if workspace_layout::metadata(&legacy).map_err(storage_failure)?.is_some() {
        migrate(&legacy, &directory)?;
    }
    Ok(directory)
}

fn ensure_state_gitignore(directory: &Path) -> anyhow::Result<()> {
    let path = directory.join(".gitignore");
    let original = workspace_layout::metadata(&path)?.map(|metadata| {
        ensure!(metadata.is_file(), "expected a regular ignore file at {}", path.display());
        Ok::<_, anyhow::Error>((metadata, fs::read(&path)?))
    }).transpose()?;
    let mut bytes = original.as_ref().map_or_else(Vec::new, |(_, contents)| contents.clone());
    if !bytes.ends_with(IGNORE_RULES) {
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(IGNORE_RULES);
        workspace_layout::write_gitignore(&path, &bytes, original)?;
    }
    Ok(())
}

fn migrate(legacy: &Path, directory: &Path) -> Result<(), Failure> {
    // Serialize migrations from different manuscript roots in this worktree.
    let lock = open_lock(&directory.join(".migration.lock")).map_err(storage_failure)?;
    lock.lock().map_err(storage_failure)?;
    let Some(metadata) = workspace_layout::metadata(legacy).map_err(storage_failure)? else {
        return Ok(());
    };
    if !metadata.is_dir() {
        return Err(storage_failure(format_args!("expected a directory at {}", legacy.display())));
    }

    let mut files = Vec::new();
    let mut old_dirs = Vec::new();
    collect(legacy, directory, &mut files, &mut old_dirs).map_err(storage_failure)?;
    // A running legacy editor may still hold a per-map lock.
    let _legacy_locks = files.iter().filter(|(source, _)|
        source.file_name().unwrap().as_encoded_bytes().ends_with(b".map.lock"))
        .map(|(source, _)| MapLock::acquire(source))
        .collect::<Result<Vec<_>, _>>()?;

    move_files(&files, &old_dirs).map_err(storage_failure)
}

fn collect(
    legacy: &Path,
    directory: &Path,
    files: &mut Vec<(PathBuf, PathBuf)>,
    old_dirs: &mut Vec<PathBuf>,
) -> anyhow::Result<()> {
    for entry in fs::read_dir(legacy)? {
        let entry = entry?;
        let source = entry.path();
        let name = entry.file_name();
        let kind = entry.file_type()?;
        if kind.is_dir() && name != ".gitignore" {
            let destination = directory.join(name);
            ensure_directory(&destination)
                .with_context(|| format!("cannot migrate {} to {}", source.display(), destination.display()))?;
            collect(&source, &destination, files, old_dirs)?;
        } else {
            ensure!(kind.is_file(), "expected a regular state file at {}", source.display());
            // Legacy rules can hide canonical files. Archive the rules as data.
            let destination = if name == ".gitignore" {
                directory.join(LEGACY_IGNORE)
            } else {
                directory.join(name)
            };
            files.push((source, destination));
        }
    }
    old_dirs.push(legacy.to_owned());
    Ok(())
}

fn move_files(files: &[(PathBuf, PathBuf)], old_dirs: &[PathBuf]) -> anyhow::Result<()> {
    // Check the entire tree before publishing any file so a conflict does not
    // combine the map from one copy with the patch from the other.
    let mut destinations = HashSet::new();
    for (source, destination) in files {
        ensure!(destinations.insert(destination), "duplicate migration destination {}", destination.display());
        if workspace_layout::metadata(destination)?.is_some() {
            check_duplicate(source, destination)?;
        }
    }

    // Publish and sync every destination before removing any legacy data.
    // After an interruption, a previously published file compares as a duplicate.
    for (source, destination) in files {
        match fs::hard_link(source, destination) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => check_duplicate(source, destination)?,
            Err(error) if error.kind() == ErrorKind::CrossesDevices => copy_new(source, destination)?,
            Err(error) => return Err(error).with_context(|| format!(
                "cannot migrate {} to {}", source.display(), destination.display())),
        }
        File::open(destination)?.sync_all()?;
        sync_directory(destination.parent().unwrap())?;
    }
    for (source, _) in files {
        fs::remove_file(source)?;
    }
    for directory in old_dirs {
        fs::remove_dir(directory)?;
        sync_directory(directory.parent().unwrap())?;
    }
    Ok(())
}

fn copy_new(source: &Path, destination: &Path) -> anyhow::Result<()> {
    let mut file = File::open(source)?;
    let mut temp = tempfile::Builder::new().prefix(".tojihimo-migrate-").suffix(".tmp")
        .tempfile_in(destination.parent().unwrap())?;
    io::copy(&mut file, temp.as_file_mut())?;
    temp.as_file().set_permissions(file.metadata()?.permissions())?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(destination) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => check_duplicate(source, destination),
        Err(error) => Err(error.error.into()),
    }
}

fn check_duplicate(source: &Path, destination: &Path) -> anyhow::Result<()> {
    let from = source.symlink_metadata()?;
    let to = destination.symlink_metadata()?;
    if from.is_file() && to.is_file() && from.len() == to.len()
        && (from.dev() == to.dev() && from.ino() == to.ino() || digest(source)? == digest(destination)?)
    {
        return Ok(());
    }
    anyhow::bail!(
        "manuscript state migration conflict between {} and {}",
        source.display(), destination.display()
    )
}

fn digest(path: &Path) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().into())
}

fn storage_failure(error: impl std::fmt::Display) -> Failure {
    Failure::new(Issue::Storage, error)
}

#[cfg(test)]
mod tests;
