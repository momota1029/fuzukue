use super::read_error;
use crate::{git, store, ActorId, Error, JobEnd, JobId, SavedOutput, ToryoCore, WorkspaceState};
use fuzukue_server_protocol::{DocumentGeneration, PublishedDocuments};
use rustix::fs::{self as at, AtFlags, Mode, OFlags};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io,
    path::Path,
};

const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Journal {
    generation: DocumentGeneration,
    nonce: String,
    published: Option<PublishedDocuments>,
}

impl ToryoCore {
    /// Publish the declared new files from a successful job into its owning workspace.
    /// A repeat returns the same receipt, even after the live files have changed.
    pub fn publish_documents(
        &self,
        actor: &ActorId,
        job: &JobId,
        generation: DocumentGeneration,
    ) -> Result<PublishedDocuments, Error> {
        if !generation.is_valid() {
            return Err(Error::InvalidInput);
        }
        let _lock = self
            .inner
            .document_write_lock
            .lock()
            .map_err(|_| Error::Unavailable)?;
        let (workspace, directory, saved_output) = {
            let runtime = self.inner.lock()?;
            let entry = runtime.state.job(actor, job)?;
            let result = entry.result.as_ref().ok_or(Error::Pending)?;
            let workspace = runtime.state.workspace(actor, &entry.job.ws)?;
            if entry.agent.is_none() || result.end != JobEnd::Exit(0) {
                return Err(Error::InvalidInput);
            }
            (
                workspace.workspace.clone(),
                self.inner.store.job(entry),
                matches!(result.output, SavedOutput::Snapshot { complete: true, .. }),
            )
        };
        let path = directory.join("document-publication.json");
        let mut journal = match fs::read(&path) {
            Ok(bytes) => {
                let journal: Journal =
                    serde_json::from_slice(&bytes).map_err(|_| Error::Unavailable)?;
                if journal.generation != generation {
                    return Err(Error::RequestConflict);
                }
                if let Some(published) = journal.published {
                    return Ok(published);
                }
                journal
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let journal = Journal {
                    generation,
                    nonce: format!("{:032x}", rand::random::<u128>()),
                    published: None,
                };
                persist(&path, &journal)?;
                journal
            }
            Err(error) => return Err(read_error(error)),
        };

        if journal
            .generation
            .paths
            .iter()
            .any(|path| git::excluded_input(&workspace.settings, Path::new(path)))
        {
            return Err(Error::InvalidInput);
        }
        if workspace.state != WorkspaceState::Open {
            return Err(Error::WorkspaceClosed);
        }
        let root = self.document_root(actor, &workspace.id)?;
        let receipt = publish(
            &root,
            &directory,
            &path,
            &mut journal,
            workspace.id.0,
            saved_output,
        )?;
        Ok(receipt)
    }
}

fn persist(path: &Path, journal: &Journal) -> Result<(), Error> {
    store::write_json(path, journal)?;
    store::sync_directory(path.parent().ok_or(Error::Unavailable)?)?;
    Ok(())
}

fn publish(
    workspace: &Path,
    job_directory: &Path,
    journal_path: &Path,
    journal: &mut Journal,
    root_id: String,
    saved_output: bool,
) -> Result<PublishedDocuments, Error> {
    let mut paths = Vec::new();
    if saved_output {
        let root =
            at::open(workspace, directory_flags(), Mode::empty()).map_err(io::Error::from)?;
        for (index, path) in journal.generation.paths.iter().enumerate() {
            let stage = stage_name(&journal.nonce, index);
            match publish_file(&root, job_directory, path, &stage) {
                Ok(true) => paths.push(path.clone()),
                Ok(false) => {}
                Err(Error::Unavailable) => return Err(Error::Unavailable),
                Err(_) => {}
            }
        }
    }
    let published = PublishedDocuments { root_id, paths };
    journal.published = Some(published.clone());
    persist(journal_path, journal)?;

    if saved_output {
        cleanup(workspace, journal);
    }
    Ok(published)
}

fn stage_name(nonce: &str, index: usize) -> String {
    format!(".fuzukue-create-{nonce}-{index}")
}

fn directory_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

fn open_parent(root: &impl std::os::fd::AsFd, parent: &Path, create: bool) -> io::Result<File> {
    let mut directory = at::openat(root, ".", directory_flags(), Mode::empty())?;
    for part in parent.iter() {
        let child = match at::openat(&directory, part, directory_flags(), Mode::empty()) {
            Err(rustix::io::Errno::NOENT) if create => {
                match at::mkdirat(&directory, part, Mode::from_bits_truncate(0o777)) {
                    Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
                at::fsync(&directory)?;
                at::openat(&directory, part, directory_flags(), Mode::empty())?
            }
            result => result?,
        };
        directory = child;
    }
    Ok(File::from(directory))
}

fn publish_file(
    root: &impl std::os::fd::AsFd,
    job: &Path,
    path: &str,
    stage: &str,
) -> Result<bool, Error> {
    let relative = Path::new(path);
    if !crate::paths::relative(relative) {
        return Ok(false);
    }
    if git::open_regular(&job.join("input"), relative)?.is_some() {
        return Ok(false);
    }
    let Some(mut source) = git::open_regular(&job.join("output"), relative)? else {
        return Ok(false);
    };
    if source.metadata()?.len() > MAX_FILE_BYTES {
        return Ok(false);
    }

    let parent = open_parent(root, relative.parent().ok_or(Error::InvalidInput)?, true)
        .map_err(path_error)?;
    let name = relative.file_name().ok_or(Error::InvalidInput)?;
    let temporary = format!("{stage}.tmp");
    match at::statat(&parent, stage, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(staged) if at::FileType::from_raw_mode(staged.st_mode).is_file() => {}
        Ok(_) => return Err(Error::OutsideWorkspace),
        Err(rustix::io::Errno::NOENT) => {
            match at::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW) {
                Ok(_) => return Ok(false),
                Err(rustix::io::Errno::NOENT) => {}
                Err(error) => return Err(path_error(error.into())),
            }
            // An interruption during the copy leaves only the scratch file.
            match at::unlinkat(&parent, &temporary, AtFlags::empty()) {
                Ok(()) | Err(rustix::io::Errno::NOENT) => {}
                Err(error) => return Err(path_error(error.into())),
            }
            let mut staged = File::from(
                at::openat(
                    &parent,
                    &temporary,
                    OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
                    Mode::from_bits_truncate(0o644),
                )
                .map_err(|error| path_error(error.into()))?,
            );
            io::copy(&mut source, &mut staged)?;
            staged.sync_all()?;
            at::renameat(&parent, &temporary, &parent, stage).map_err(io::Error::from)?;
            parent.sync_all()?;
        }
        Err(error) => return Err(path_error(error.into())),
    }

    match at::linkat(&parent, stage, &parent, name, AtFlags::empty()) {
        Ok(()) => parent.sync_all()?,
        Err(rustix::io::Errno::EXIST) => {
            // An earlier attempt can have linked the staged inode before recording its receipt.
            // An independently created file, even with identical bytes, remains a conflict.
            let staged =
                at::statat(&parent, stage, AtFlags::SYMLINK_NOFOLLOW).map_err(io::Error::from)?;
            let live =
                at::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(io::Error::from)?;
            if (staged.st_dev, staged.st_ino) != (live.st_dev, live.st_ino) {
                return Ok(false);
            }
        }
        Err(error) => return Err(path_error(error.into())),
    }
    Ok(true)
}

fn path_error(error: io::Error) -> Error {
    match error.raw_os_error() {
        Some(libc::ELOOP | libc::ENOTDIR) => Error::OutsideWorkspace,
        Some(libc::EOPNOTSUPP | libc::EXDEV | libc::EROFS) => Error::DocumentWriteUnavailable,
        _ => read_error(error),
    }
}

fn cleanup(workspace: &Path, journal: &Journal) {
    let Ok(root) = at::open(workspace, directory_flags(), Mode::empty()) else {
        return;
    };
    for (index, path) in journal.generation.paths.iter().enumerate() {
        let Some(parent) = Path::new(path).parent() else {
            continue;
        };
        let Ok(parent) = open_parent(&root, parent, false) else {
            continue;
        };
        let stage = stage_name(&journal.nonce, index);
        let _ = at::unlinkat(&parent, &stage, AtFlags::empty());
        let _ = at::unlinkat(&parent, format!("{stage}.tmp"), AtFlags::empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_creation_recovers_a_linked_file_and_omits_conflicts() -> anyhow::Result<()> {
        let fixture = tempfile::tempdir()?;
        let workspace = fixture.path().join("workspace");
        let job = fixture.path().join("job");
        fs::create_dir(&workspace)?;
        fs::create_dir_all(job.join("input"))?;
        fs::create_dir_all(job.join("output").join("chapters"))?;
        fs::create_dir_all(job.join("output").join("linked"))?;
        fs::write(job.join("input/edited.md"), "original")?;
        fs::write(job.join("output/edited.md"), "edited")?;
        fs::write(job.join("output/main.md"), "main")?;
        fs::write(job.join("output/conflict.md"), "matching bytes")?;
        fs::write(workspace.join("conflict.md"), "matching bytes")?;
        fs::write(job.join("output/chapters/intro.md"), "intro")?;
        fs::write(job.join("output/linked/escaped.md"), "escaped")?;
        std::os::unix::fs::symlink(fixture.path(), workspace.join("linked"))?;

        let paths = [
            "main.md",
            "chapters/intro.md",
            "conflict.md",
            "missing.md",
            "edited.md",
            "linked/escaped.md",
        ];
        let mut journal = Journal {
            generation: DocumentGeneration {
                paths: paths.into_iter().map(str::to_owned).collect(),
                main_path: Some("main.md".into()),
                main_explicit: true,
            },
            nonce: format!("{:032x}", rand::random::<u128>()),
            published: None,
        };
        let journal_path = job.join("document-publication.json");
        persist(&journal_path, &journal)?;
        let root = File::open(&workspace)?;
        assert!(publish_file(
            &root,
            &job,
            "main.md",
            &stage_name(&journal.nonce, 0)
        )?);

        // Restart after linking main.md and before the completion receipt.
        journal = serde_json::from_slice(&fs::read(&journal_path)?)?;
        let receipt = publish(
            &workspace,
            &job,
            &journal_path,
            &mut journal,
            "root".into(),
            true,
        )?;
        assert_eq!(receipt.paths, ["main.md", "chapters/intro.md"]);
        assert_eq!(
            fs::read_to_string(workspace.join("chapters/intro.md"))?,
            "intro"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("conflict.md"))?,
            "matching bytes"
        );
        assert!(!fixture.path().join("escaped.md").exists());
        assert!(!workspace.join("edited.md").exists());
        assert!(!workspace.join(stage_name(&journal.nonce, 0)).exists());

        fs::remove_file(workspace.join("main.md"))?;
        let saved: Journal = serde_json::from_slice(&fs::read(journal_path)?)?;
        assert_eq!(saved.published, Some(receipt));
        assert!(!workspace.join("main.md").exists());
        Ok(())
    }
}
