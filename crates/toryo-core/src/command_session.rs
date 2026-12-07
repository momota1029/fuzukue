use crate::store::JobEntry;
use crate::{
    now, ActorId, ArtifactId, ByteRange, Command, CommitId, Error, ExecutionPolicy, Job, JobId,
    JobResult,
    Mode, Receipt, RequestId, RunSettings, SnapshotId, ToryoCore, Version, Workspace,
    WorkspaceExecution, WorkspaceId,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::sync::watch;

/// A position in the committed progress of one job. The first position is 1.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct EventCursor(pub u64);

/// The job at a committed point in its lifecycle.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct JobProgress {
    pub cursor: EventCursor,
    pub job: Job,
}

impl JobProgress {
    fn at(entry: &JobEntry, index: usize) -> Self {
        let (state, slot) = &entry.progress[index];
        let job = Job {
            state: *state,
            slot: slot.clone(),
            ..entry.job.clone()
        };
        Self {
            cursor: EventCursor(index as u64 + 1),
            job,
        }
    }
}

/// Async command calls for one authenticated actor on a Tokio runtime.
///
/// The server establishes the actor's identity before creating a session.
/// Dropping a session, a pending response, or a subscription does not cancel a job.
#[derive(Clone)]
pub struct CommandSession {
    core: ToryoCore,
    actor: ActorId,
}

impl CommandSession {
    pub fn new(core: ToryoCore, actor: ActorId) -> Self {
        Self { core, actor }
    }

    /// Register a workspace the actor can use to submit commands.
    pub async fn register_workspace(
        &self,
        request: RequestId,
        root: PathBuf,
        settings: RunSettings,
    ) -> Result<Receipt<Workspace>, Error> {
        self.call(move |core, actor| core.register_workspace(actor, &request, root, settings))
            .await
    }

    /// Read a workspace owned by the current actor.
    pub async fn get_workspace(&self, workspace: WorkspaceId) -> Result<Workspace, Error> {
        self.call(move |core, actor| core.get_workspace(actor, &workspace)).await
    }

    /// Open a registered workspace for execution.
    pub async fn open_workspace(
        &self,
        request: RequestId,
        workspace: WorkspaceId,
    ) -> Result<Receipt<Workspace>, Error> {
        self.call(move |core, actor| core.open_workspace(actor, &request, &workspace))
            .await
    }

    /// Close the workspace, stopping active jobs and holding queued jobs for reopening.
    pub async fn close_workspace(
        &self,
        request: RequestId,
        workspace: WorkspaceId,
    ) -> Result<Receipt<Workspace>, Error> {
        self.call(move |core, actor| core.close_workspace(actor, &request, &workspace))
            .await
    }

    /// Inspect the execution policy and its approval status for this mode.
    pub async fn workspace_execution(
        &self,
        workspace: WorkspaceId,
        mode: Mode,
    ) -> Result<WorkspaceExecution, Error> {
        self.call(move |core, actor| core.workspace_execution(actor, &workspace, mode))
            .await
    }

    /// Approve the exact policy reviewed by the owner of a closed workspace.
    pub async fn approve_weak_isolation(
        &self,
        request: RequestId,
        workspace: WorkspaceId,
        reviewed: ExecutionPolicy,
    ) -> Result<Receipt<Workspace>, Error> {
        self.call(move |core, actor| {
            core.approve_weak_isolation(actor, &request, &workspace, &reviewed)
        })
        .await
    }

    /// Observe the workspace before submitting a command against that version.
    pub async fn observe_workspace(&self, workspace: WorkspaceId) -> Result<Version, Error> {
        self.call(move |core, actor| core.observe_workspace(actor, &workspace))
            .await
    }

    /// Observe a Git commit before submitting a command against its tree.
    pub async fn observe_commit(
        &self,
        workspace: WorkspaceId,
        commit: CommitId,
    ) -> Result<Version, Error> {
        self.call(move |core, actor| core.observe_commit(actor, &workspace, &commit))
            .await
    }

    /// Return the durable acceptance receipt without waiting for execution.
    pub async fn submit(
        &self,
        request: RequestId,
        workspace: WorkspaceId,
        snapshot: SnapshotId,
        command: Command,
    ) -> Result<Receipt<Job>, Error> {
        self.call(move |core, actor| {
            core.submit_command(actor, &request, &workspace, &snapshot, command)
        })
        .await
    }

    /// Return the current job and its cursor, including after old progress expires.
    pub async fn status(&self, job: JobId) -> Result<JobProgress, Error> {
        self.call(move |core, actor| {
            let runtime = core.inner.lock()?;
            let entry = runtime.state.job(actor, &job)?;
            Ok(JobProgress::at(entry, entry.progress.len() - 1))
        })
        .await
    }

    /// Replay retained progress strictly after the cursor, then wait for new progress.
    /// Pass `None` to begin with the oldest position still available.
    pub fn events(&self, job: JobId, after: Option<EventCursor>) -> ProgressSubscription {
        ProgressSubscription {
            session: self.clone(),
            changes: self.core.inner.async_changed.subscribe(),
            job,
            after,
            full_replay: false,
            done: false,
        }
    }

    /// Wait for the core's committed terminal result.
    pub async fn result(&self, job: JobId) -> Result<JobResult, Error> {
        let mut changes = self.core.inner.async_changed.subscribe();
        loop {
            changes.borrow_and_update();
            let job = job.clone();
            match self
                .call(move |core, actor| core.get_job_result(actor, &job))
                .await
            {
                Err(Error::Pending) => changes.changed().await.map_err(|_| Error::Unavailable)?,
                result => return result,
            }
        }
    }

    /// Read the prefix of a committed log, with a bounded response size.
    pub async fn read_log(&self, artifact: ArtifactId, bytes: u64) -> Result<Vec<u8>, Error> {
        self.call(move |core, actor| {
            core.get_artifact(
                actor,
                &artifact,
                Some(ByteRange {
                    start: 0,
                    end: bytes.min(8192),
                }),
            )
            .map(|log| log.bytes)
        })
        .await
    }

    /// Read up to 64 KiB of a saved output file, starting at the given byte offset.
    pub async fn read_saved_file(
        &self,
        snapshot: SnapshotId,
        path: PathBuf,
        offset: u64,
        bytes: u64,
    ) -> Result<Vec<u8>, Error> {
        let range = ByteRange {
            start: offset,
            end: offset.saturating_add(bytes.min(64 * 1024)),
        };
        self.call(move |core, actor| core.read_saved_file_bytes(actor, &snapshot, &path, Some(range)))
            .await
    }

    /// Ask the core to cancel the job using a separate idempotency key.
    pub async fn cancel(&self, request: RequestId, job: JobId) -> Result<Receipt<Job>, Error> {
        self.call(move |core, actor| core.cancel_job(actor, &request, &job))
            .await
    }

    pub(crate) fn changes(&self) -> watch::Receiver<()> {
        self.core.inner.async_changed.subscribe()
    }

    pub(crate) async fn call<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&ToryoCore, &ActorId) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let Self { core, actor } = self.clone();
        tokio::task::spawn_blocking(move || operation(&core, &actor))
            .await
            .map_err(|_| Error::Unavailable)?
    }
}

/// A resumable subscription to one job's committed lifecycle transitions.
pub struct ProgressSubscription {
    session: CommandSession,
    changes: watch::Receiver<()>,
    job: JobId,
    after: Option<EventCursor>,
    full_replay: bool,
    done: bool,
}

impl ProgressSubscription {
    pub(crate) fn require_full_replay(mut self, required: bool) -> Self {
        self.full_replay = required;
        self
    }

    /// Return the next transition, or `None` once the terminal cursor is reached.
    pub async fn next(&mut self) -> Result<Option<JobProgress>, Error> {
        while !self.done {
            // Mark before reading. A commit during or after the read wakes a pending wait.
            self.changes.borrow_and_update();
            let job = self.job.clone();
            let after = self.after;
            let full_replay = self.full_replay;
            match self
                .session
                .call(move |core, actor| next_progress(core, actor, &job, after, full_replay))
                .await
            {
                Ok(Some(progress)) => {
                    self.after = Some(progress.cursor);
                    self.done = progress.job.state.is_terminal();
                    return Ok(Some(progress));
                }
                Err(Error::Pending) => {
                    self.changes
                        .changed()
                        .await
                        .map_err(|_| Error::Unavailable)?;
                }
                Ok(None) => self.done = true,
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }
}

fn next_progress(
    core: &ToryoCore,
    actor: &ActorId,
    job: &JobId,
    after: Option<EventCursor>,
    full_replay: bool,
) -> Result<Option<JobProgress>, Error> {
    let runtime = core.inner.lock()?;
    let entry = runtime.state.job(actor, job)?;
    let len = entry.progress.len();
    let expired = entry
        .result
        .as_ref()
        .is_some_and(|result| result.expires_at.0 <= now().0);
    let next = match after {
        Some(EventCursor(cursor)) if cursor == 0 || cursor > len as u64 => {
            return Err(Error::InvalidCursor);
        }
        Some(EventCursor(cursor)) if expired && cursor < len as u64 => {
            return Err(Error::CursorExpired);
        }
        Some(EventCursor(cursor)) => cursor as usize,
        None if expired && full_replay => return Err(Error::CursorExpired),
        None if expired => len - 1,
        None => 0,
    };
    if next < len {
        Ok(Some(JobProgress::at(entry, next)))
    } else if entry.job.state.is_terminal() {
        Ok(None)
    } else {
        Err(Error::Pending)
    }
}
