//! Evidence from interrupted CopyBackend jobs, kept outside future work trees.

use crate::store::{sync_directory, sync_tree, State, Store, WorkspaceEntry};
use crate::{git, JobId, JobState, WorkspaceId};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

const RETAINED: &str = "interrupted";
#[cfg(unix)]
pub(crate) const ENV: &str = "TORYO_INTERRUPTION";

pub(crate) fn boot_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let id = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        let id = id.trim();
        (!id.is_empty()).then(|| id.to_owned())
    }
    #[cfg(not(target_os = "linux"))]
    None
}

pub(crate) fn new_boot(previous: Option<&str>, current: Option<&str>) -> bool {
    previous.zip(current).is_some_and(|(a, b)| a != b)
}

fn sequence(job: &JobId) -> &str {
    // Commands and agents share the same zero-padded allocation sequence.
    job.0
        .split_once('-')
        .map_or(&job.0, |(_, sequence)| sequence)
}

pub(crate) fn record(workspace: &mut WorkspaceEntry, job: &JobId) {
    if !workspace.pending_interruptions.contains(job) {
        workspace.pending_interruptions.push(job.clone());
    }
}

/// Keep an uncomparable copy in place. A failed or repeated recovery can
/// rediscover the copy even if the job state has not been committed yet.
pub(crate) fn retain(directory: &Path) -> io::Result<()> {
    let retained = directory.join(RETAINED);
    match fs::symlink_metadata(&retained) {
        Ok(metadata) if metadata.is_dir() => return sync_directory(directory),
        Ok(_) => return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid retained copy")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut work = directory.join("work");
    // A crash may occur between the ordinary save (rename) and sealing a result.
    if missing(&work) {
        work = directory.join("output");
    }
    if missing(&work) {
        return Ok(());
    }
    let input = directory.join("input");
    if !fs::symlink_metadata(&work)?.is_dir() || !fs::symlink_metadata(&input)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected copy and input directories",
        ));
    }
    if same_tree(&input, &work)? {
        fs::remove_dir_all(work)?;
    } else {
        sync_tree(&work)?;
        fs::rename(work, retained)?;
    }
    sync_directory(directory)
}

fn missing(path: &Path) -> bool {
    matches!(fs::symlink_metadata(path), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

fn same_tree(input: &Path, work: &Path) -> io::Result<bool> {
    let mut count = 0;
    for entry in fs::read_dir(work)? {
        let entry = entry?;
        if crate::build_copies::generated(Path::new(&entry.file_name())) {
            continue;
        }
        count += 1;
        let source = input.join(entry.file_name());
        let original = match fs::symlink_metadata(&source) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        let copy = fs::symlink_metadata(entry.path())?;
        if original.file_type() != copy.file_type() {
            return Ok(false);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if original.permissions().mode() != copy.permissions().mode() {
                return Ok(false);
            }
        }
        let equal = if copy.is_dir() {
            same_tree(&source, &entry.path())?
        } else if copy.is_symlink() {
            fs::read_link(source)?.as_os_str() == fs::read_link(entry.path())?.as_os_str()
        } else if copy.is_file() {
            original.len() == copy.len()
                && git::hash_file(&mut File::open(source)?)?
                    == git::hash_file(&mut File::open(entry.path())?)?
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported copy entry",
            ));
        };
        if !equal {
            return Ok(false);
        }
    }
    for entry in fs::read_dir(input)? {
        if crate::build_copies::generated(Path::new(&entry?.file_name())) {
            continue;
        }
        if count == 0 {
            return Ok(false);
        }
        count -= 1;
    }
    Ok(count == 0)
}

fn copies(state: &State, store: &Store, workspace: &WorkspaceId) -> Vec<(JobId, PathBuf)> {
    let mut copies: Vec<_> = state
        .jobs
        .values()
        .filter_map(|entry| {
            if &entry.job.ws != workspace || entry.job.state != JobState::Interrupted {
                return None;
            }
            let path = store.job(entry).join(RETAINED);
            (fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir())
                && fs::read_dir(&path).is_ok())
                .then(|| (entry.job.id.clone(), path))
        })
        .collect();
    copies.sort_unstable_by(|(a, _), (b, _)| sequence(a).cmp(sequence(b)));
    copies
}

pub(crate) fn abandoned(state: &State, store: &Store) -> Vec<PathBuf> {
    state.jobs.values().filter(|entry| entry.job.state == JobState::Interrupted)
        .map(|entry| store.job(entry)).collect()
}

pub(crate) fn expire(directories: Vec<PathBuf>, pool: &crate::build_copies::BuildCopies) {
    for directory in directories {
        let Some(retained) = [RETAINED, "work", "output"].into_iter()
            .map(|name| directory.join(name))
            .find(|path| !missing(path)) else { continue };
        if !crate::build_copies::expired(&retained, pool.ttl_ms()) {
            continue;
        }
        let input = directory.join("input");
        if fs::symlink_metadata(&input).is_ok_and(|info| info.is_dir())
            && fs::symlink_metadata(&retained).is_ok_and(|info| info.is_dir())
            && same_tree(&input, &retained).unwrap_or(false)
        {
            if let Err(error) = pool.retire_from(&retained) {
                crate::build_copies::warn_once(&directory, &format!("Could not remove interrupted copy: {error}"));
            }
        } else {
            crate::build_copies::warn_once(&directory, "Expired interrupted copy kept because it contains uncommitted changes or cannot be verified.");
        }
    }
}

fn readable(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::read_dir(path).is_ok(),
        Ok(metadata) if metadata.is_file() => File::open(path).is_ok(),
        _ => false,
    }
}

pub(crate) struct Conversation {
    pub(crate) source: JobId,
    pub(crate) thread_id: Option<String>,
    pub(crate) selection: Option<crate::AgentModel>,
    pub(crate) adapter: Option<crate::AgentAdapter>,
}

pub(crate) struct Investigation {
    pub(crate) jobs: Vec<JobId>,
    pub(crate) conversation: Conversation,
    pub(crate) text: String,
    pub(crate) paths: Vec<PathBuf>,
}

impl Investigation {
    pub(crate) fn pending(state: &State, store: &Store, workspace: &WorkspaceId) -> Option<Self> {
        let jobs = state.workspaces[workspace].pending_interruptions.clone();
        if jobs.is_empty() {
            return None;
        }
        let mut paths = Vec::new();
        let mut text = concat!(
            "Before starting your task, investigate the interrupted Toryo jobs below. ",
            "Logs may be incomplete and external effects may already have happened. ",
            "Use earlier work as evidence. Do not repeat the interrupted task ",
            "or act on its pending requests.\n",
        )
        .to_owned();
        for job in &jobs {
            text.push_str(&format!("Toryo job {} was interrupted.\n", job.0));
            if let Some(entry) = state.jobs.get(job) {
                let directory = store.job(entry);
                for (name, label) in [
                    ("work", "Interrupted copy needing review"),
                    ("output", "Interrupted output needing review"),
                    ("stdout", "stdout record"),
                    ("stderr", "stderr record"),
                ] {
                    let path = directory.join(name);
                    if readable(&path) {
                        text.push_str(&format!("{label} at {}\n", path.display()));
                        paths.push(path);
                    }
                }
            }
        }
        if let Some((id, path)) = copies(state, store, workspace).pop() {
            text.push_str(&format!(
                "Retained changed copy from {} at {}\n",
                id.0,
                path.display()
            ));
            paths.push(path);
        }
        if paths.is_empty() {
            text.push_str("There is no readable working copy or log for this interruption.\n");
        }
        let source = jobs
            .iter()
            .max_by_key(|id| {
                let agent = state.jobs.get(*id).is_some_and(|entry| entry.agent.is_some());
                (agent, sequence(id))
            })
            .expect("pending interruptions");
        let agent = state.jobs.get(source).and_then(|entry| entry.agent.as_ref());
        let conversation = Conversation {
            source: source.clone(),
            thread_id: agent.and_then(|agent| match agent.request.adapter {
                crate::AgentAdapter::Codex => agent.codex_thread_id.clone(),
                crate::AgentAdapter::Claude => agent.claude_session_id.clone(),
            }),
            selection: agent.map(crate::agent::AgentEntry::model_selection),
            adapter: agent.map(|agent| agent.request.adapter),
        };
        Some(Self {
            jobs,
            conversation,
            text,
            paths,
        })
    }
}
