use crate::{JobRecoveryContext, Mode, Workspace};
use std::fs;
use std::io;
use std::path::Path;

/// Describes the isolation actually supplied by the selected backend and runner.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct IsolationCapabilities {
    /// The working tree is separate from the registered Git tree and metadata.
    pub separate_working_tree: bool,
    /// Commands cannot read or write arbitrary host files outside their grants.
    pub filesystem_isolation: bool,
    /// The runner enforces read-only command access in read-only mode.
    pub read_only_enforcement: bool,
    /// The runner blocks access to host credentials.
    pub credential_isolation: bool,
    /// The runner restricts network access.
    pub network_isolation: bool,
    /// The runner contains and can confirm termination of the entire process tree.
    pub process_tree_isolation: bool,
    /// The runner can signal the initial process group.
    pub process_group_termination: bool,
}

impl IsolationCapabilities {
    pub fn supports_isolated_execution(self) -> bool {
        self.separate_working_tree
            && self.filesystem_isolation
            && self.read_only_enforcement
            && self.credential_isolation
            && self.network_isolation
            && self.process_tree_isolation
    }
}

/// Whether a failed workspace transition left resources that require reconciliation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackendError {
    Clean,
    RecoveryRequired,
}

/// Prepares workspaces and supplies the working tree for each job.
///
/// The core owns fixed inputs and the destination paths. A backend can copy the input or
/// use it as a read-only lower layer. Each job has a distinct working path, with room
/// for backend-owned resources beside it. Saving must create a detached output that
/// survives discarding the working tree and its backend resources.
/// Cleanup must be idempotent, including after a failed materialization.
pub trait WorkspaceBackend: Send + Sync + 'static {
    /// Stable identifier for recognizing this backend's persisted workspace resources.
    fn name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }

    fn separate_working_tree(&self) -> bool;

    /// Whether interrupted copies can be retained independently of live slots.
    fn preserves_interruptions(&self) -> bool {
        false
    }

    fn open(&self, _workspace: &Workspace) -> Result<(), BackendError> {
        Ok(())
    }

    fn close(&self, _workspace: &Workspace) -> Result<(), BackendError> {
        Ok(())
    }

    /// Idempotently reconcile workspace resources after all quarantined jobs are cleaned up.
    fn recover(&self, _workspace: &Workspace) -> Result<(), BackendError> {
        Err(BackendError::RecoveryRequired)
    }

    /// Idempotently remove the working tree and this job's backend resources after its processes stop.
    /// Preserve the pinned input, saved output, and published logs.
    fn recover_job(&self, _context: &JobRecoveryContext<'_>) -> Result<(), BackendError> {
        Err(BackendError::RecoveryRequired)
    }

    fn materialize(&self, input: &Path, working_tree: &Path, mode: Mode) -> io::Result<()>;

    fn save(&self, working_tree: &Path, output: &Path) -> io::Result<()>;

    fn discard(&self, working_tree: &Path) -> io::Result<()>;
}

/// Copies fixed inputs into a fresh working directory and preserves writable outputs there.
#[derive(Clone, Copy, Debug, Default)]
pub struct CopyBackend;

impl WorkspaceBackend for CopyBackend {
    fn name(&self) -> &'static str {
        "copy"
    }

    fn separate_working_tree(&self) -> bool {
        true
    }

    fn recover(&self, _workspace: &Workspace) -> Result<(), BackendError> {
        Ok(())
    }

    fn preserves_interruptions(&self) -> bool {
        cfg!(target_os = "linux")
    }

    fn recover_job(&self, context: &JobRecoveryContext<'_>) -> Result<(), BackendError> {
        if self.preserves_interruptions() && context.job.state == crate::JobState::Interrupted {
            if let Some(directory) = context.working_tree.parent() {
                // Comparison and storage failures leave the copy for inspection.
                let _ = crate::interrupted::retain(directory);
            }
            return Ok(());
        }
        self.discard(context.working_tree)
            .map_err(|_| BackendError::RecoveryRequired)
    }

    fn materialize(&self, input: &Path, working_tree: &Path, _mode: Mode) -> io::Result<()> {
        copy_tree(input, working_tree)
    }

    fn save(&self, working_tree: &Path, output: &Path) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        return crate::macos::save_working_tree(working_tree, output);
        #[cfg(windows)]
        return crate::windows::retry_cleanup(|| fs::rename(working_tree, output));
        #[cfg(not(any(target_os = "macos", windows)))]
        fs::rename(working_tree, output)
    }

    fn discard(&self, working_tree: &Path) -> io::Result<()> {
        let remove = || match fs::remove_dir_all(working_tree) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
        #[cfg(windows)]
        return crate::windows::retry_cleanup(remove);
        #[cfg(not(windows))]
        remove()
    }
}

#[cfg(all(test, windows))]
#[test]
fn copy_backend_retries_a_locked_working_file() {
    use std::{os::windows::fs::OpenOptionsExt, thread, time::Duration};

    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("work");
    fs::create_dir(&work).unwrap();
    let locked = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(work.join("locked"))
        .unwrap();
    assert!(fs::remove_dir_all(&work).is_err());

    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        drop(locked);
    });
    let result = CopyBackend.discard(&work);
    release.join().unwrap();
    result.unwrap();
    assert!(!work.exists());
}

#[cfg(all(test, windows))]
#[test]
fn copy_backend_publishes_after_a_directory_handle_closes() {
    use std::{os::windows::fs::OpenOptionsExt, thread, time::Duration};

    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x02000000;
    const FILE_SHARE_READ_WRITE: u32 = 3;
    let temp = tempfile::tempdir().unwrap();
    let work = temp.path().join("work");
    let output = temp.path().join("output");
    fs::create_dir(&work).unwrap();
    fs::write(work.join("artifact"), b"saved output").unwrap();
    let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(&work)
        .unwrap();
    assert!(fs::rename(&work, &output).is_err());

    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        drop(handle);
    });
    let result = CopyBackend.save(&work, &output);
    release.join().unwrap();
    result.unwrap();
    assert_eq!(fs::read(output.join("artifact")).unwrap(), b"saved output");
}

fn copy_tree(source: &Path, destination: &Path) -> io::Result<()> {
    fs::create_dir(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        if crate::build_copies::generated(Path::new(&entry.file_name())) {
            continue;
        }
        let target = destination.join(entry.file_name());
        match entry.file_type()? {
            kind if kind.is_symlink() => {
                crate::git::Link::read(&entry.path(), kind)?.create(&target)?;
            }
            kind if kind.is_dir() => copy_tree(&entry.path(), &target)?,
            kind if kind.is_file() => {
                fs::copy(entry.path(), target)?;
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unsupported input type",
                ))
            }
        }
    }
    Ok(())
}
