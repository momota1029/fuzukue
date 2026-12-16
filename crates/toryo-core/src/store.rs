use crate::git::{Fingerprint, Identity};
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

mod native;

pub(crate) struct Store {
    native: native::NativeLog,
    pub(crate) root: PathBuf,
    lock: File,
}

impl Drop for Store {
    fn drop(&mut self) {
        // A concurrent subprocess launch can inherit the open file until exec.
        let _ = self.lock.unlock();
    }
}

impl Store {
    pub(crate) fn open(root: &Path) -> Result<(Self, State), Error> {
        fs::create_dir_all(root)?;
        let root = root.canonicalize()?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("core.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(Error::AlreadyInUse),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }

        fs::create_dir_all(root.join("jobs"))?;
        let mut state = match File::open(root.join("state.json")) {
            Ok(file) => serde_json::from_reader(BufReader::new(file))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => State::default(),
            Err(error) => return Err(error.into()),
        };
        #[cfg(target_os = "macos")]
        state.restore_directory_reviews();
        let native = native::NativeLog::open(&root, &mut state)?;
        Ok((Self { root, lock, native }, state))
    }

    pub(crate) fn save(&self, state: &State) -> Result<(), Error> {
        write_json(&self.root.join("state.json"), state)?;
        // The replacement is already visible. Keep memory in step with it if the
        // platform cannot flush the directory entry.
        // Keep the log if the replacement was not durably linked. Cursors
        // make replay safe even if truncation is delayed until the next save.
        if sync_directory(&self.root).is_ok() {
            if let Err(error) = self.native.checkpointed() {
                eprintln!("Toryo: could not truncate checkpointed native events: {error}");
            }
        }
        Ok(())
    }

    pub(crate) fn new_job(&self) -> io::Result<tempfile::TempDir> {
        tempfile::Builder::new()
            .prefix("job-")
            .tempdir_in(self.root.join("jobs"))
    }

    pub(crate) fn job(&self, entry: &JobEntry) -> PathBuf {
        self.root.join("jobs").join(&entry.directory)
    }

    #[cfg(not(windows))]
    pub(crate) fn observe(&self) -> io::Result<tempfile::TempDir> {
        tempfile::tempdir_in(&self.root)
    }
}

/// Replace a JSON record only after its full contents have been flushed.
pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let parent = path.parent().ok_or(Error::Unavailable)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    {
        let mut writer = BufWriter::with_capacity(64 * 1024, &mut temporary);
        serde_json::to_writer(&mut writer, value)?;
        writer.flush()?;
    }
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub(crate) fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return File::open(path)?.sync_all();
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
    }
}

pub(crate) fn sync_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    let file = File::open(path)?;
    #[cfg(windows)]
    let file = OpenOptions::new().write(true).open(path)?;
    file.sync_all()
}

pub(crate) fn sync_tree(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a directory",
        ));
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            sync_tree(&entry.path())?;
        } else if kind.is_file() {
            sync_file(&entry.path())?;
        } else if !kind.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported output type",
            ));
        }
    }
    sync_directory(path)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct State {
    sequence: u64,
    #[serde(default)]
    pub(crate) queue: BTreeMap<String, QueueItem>,
    #[serde(default)]
    pub(crate) integrations: BTreeMap<String, crate::integration::Integration>,
    #[serde(default)]
    pub(crate) pushes: BTreeMap<ActorId, BTreeMap<RequestId, crate::push::PushRecord>>,
    pub(crate) workspaces: BTreeMap<WorkspaceId, WorkspaceEntry>,
    pub(crate) versions: BTreeMap<SnapshotId, Observed>,
    pub(crate) jobs: BTreeMap<JobId, JobEntry>,
    pub(crate) requests: BTreeMap<ActorId, BTreeMap<RequestId, RequestEntry>>,
}

impl State {
    // Before review_required, revocation cleared approvals but left the
    // owner's request journal intact. Do not mistake that for a fresh folder.
    #[cfg(target_os = "macos")]
    fn restore_directory_reviews(&mut self) {
        for (owner, requests) in &self.requests {
            for request in requests.values() {
                let (id, mode) = match &request.operation {
                    Operation::ApproveWeakIsolation(id) => (id, None),
                    Operation::ApproveExecutionPolicy(policy) => (&policy.workspace, Some(policy.mode)),
                    _ => continue,
                };
                if let Some(entry) = self.workspaces.get_mut(id) {
                    if &entry.owner == owner && entry.per_request
                        && !entry.approvals.iter().any(|p| mode == Some(p.mode))
                    {
                        entry.review_required = true;
                    }
                }
            }
        }
    }

    pub(crate) fn record_job_progress(&mut self) {
        for entry in self.jobs.values_mut() {
            if let Some(agent) = &mut entry.agent {
                agent.record_state(&entry.job);
            }
            let step = (entry.job.state, entry.job.slot.clone());
            if entry.progress.last() != Some(&step) {
                entry.progress.push(step);
            }
        }
    }

    pub(crate) fn next_sequence(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    pub(crate) fn allocate(&mut self, prefix: &str) -> String {
        format!("{prefix}-{:016x}", self.next_sequence())
    }

    pub(crate) fn workspace(
        &self,
        actor: &ActorId,
        id: &WorkspaceId,
    ) -> Result<&WorkspaceEntry, Error> {
        let entry = self.workspaces.get(id).ok_or(Error::NotFound)?;
        if &entry.owner != actor {
            return Err(Error::Forbidden);
        }
        Ok(entry)
    }

    pub(crate) fn job(&self, actor: &ActorId, id: &JobId) -> Result<&JobEntry, Error> {
        let entry = self.jobs.get(id).ok_or(Error::NotFound)?;
        if &entry.job.actor != actor {
            return Err(Error::Forbidden);
        }
        Ok(entry)
    }

    pub(crate) fn accept(
        &mut self,
        actor: &ActorId,
        request: &RequestId,
        operation: Operation,
        accepted: Accepted,
        state: RequestState,
        expires_at: Time,
    ) -> Receipt<Accepted> {
        let receipt = Receipt {
            id: request.clone(),
            accepted,
            expires_at,
        };
        let record = RequestRecord {
            receipt: receipt.clone(),
            state,
        };
        self.requests
            .entry(actor.clone())
            .or_default()
            .insert(
                request.clone(),
                RequestEntry {
                    operation,
                    record,
                    document_rename_file: None,
                },
            );
        receipt
    }

    pub(crate) fn request(
        &self,
        actor: &ActorId,
        request: &RequestId,
        now: Time,
    ) -> Result<&RequestEntry, Error> {
        let entry = self
            .requests
            .get(actor)
            .and_then(|requests| requests.get(request))
            .ok_or(Error::NotFound)?;
        if entry.record.receipt.expires_at.0 <= now.0 {
            return Err(Error::RequestExpired);
        }
        Ok(entry)
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    pub(crate) fn request_entry_mut(
        &mut self,
        actor: &ActorId,
        request: &RequestId,
    ) -> &mut RequestEntry {
        self.requests
            .get_mut(actor)
            .and_then(|requests| requests.get_mut(request))
            .expect("the request has already been recorded")
    }

    pub(crate) fn replay(
        &self,
        actor: &ActorId,
        request: &RequestId,
        operation: &Operation,
        now: Time,
    ) -> Result<Option<Receipt<Accepted>>, Error> {
        if actor.0.is_empty() || request.0.is_empty() {
            return Err(Error::InvalidInput);
        }
        let entry = match self.request(actor, request, now) {
            Ok(entry) => entry,
            Err(Error::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        if &entry.operation != operation {
            return Err(Error::RequestConflict);
        }
        Ok(Some(entry.record.receipt.clone()))
    }

    pub(crate) fn finish_transition(
        &mut self,
        id: &WorkspaceId,
        target: WorkspaceState,
        result: RequestState,
    ) {
        for requests in self.requests.values_mut() {
            for entry in requests.values_mut() {
                if entry.record.state != RequestState::Pending {
                    continue;
                }
                let matching = match &entry.operation {
                    Operation::Open(ws) => target == WorkspaceState::Open && ws == id,
                    Operation::Close(ws) => target == WorkspaceState::Closed && ws == id,
                    _ => false,
                };
                if matching {
                    entry.record.state = result.clone();
                }
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct WorkspaceEntry {
    pub(crate) workspace: Workspace,
    pub(crate) owner: ActorId,
    pub(crate) identity: Identity,
    #[serde(default)]
    pub(crate) per_request: bool,
    #[serde(default)]
    pub(crate) opened_with: Option<String>,
    #[serde(default)]
    pub(crate) approvals: Vec<ExecutionPolicy>,
    /// An offline owner revocation or network change requires explicit review.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) review_required: bool,
    #[serde(default)]
    pub(crate) pending_interruptions: Vec<JobId>,
    pub(crate) slots: Vec<Slot>,
}

impl WorkspaceEntry {
    pub(crate) fn retire_idle_slots(&mut self) {
        let mut excess = self.slots.len().saturating_sub(self.workspace.settings.slots.get() as usize);
        self.slots.retain(|slot| {
            if excess > 0 && slot.state == SlotState::Idle {
                excess -= 1;
                return false;
            }
            true
        });
    }
}


#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Observed {
    pub(crate) version: Version,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fingerprint: Option<Fingerprint>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct JobEntry {
    pub(crate) job: Job,
    pub(crate) command: Command,
    #[serde(default)]
    pub(crate) skills: SkillSnapshot,
    #[serde(default)]
    pub(crate) mcp: McpSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<crate::agent::AgentEntry>,
    pub(crate) directory: String,
    #[serde(default)]
    pub(crate) input_policy: u32,
    pub(crate) runner: Option<String>,
    #[serde(default)]
    pub(crate) boot_id: Option<String>,
    #[serde(default)]
    pub(crate) policy: Option<ExecutionPolicy>,
    pub(crate) result: Option<JobResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) work_activity_expires_at: Option<Time>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) work_activity_output_purged: bool,
    #[serde(default, skip_serializing_if = "crate::worker_reports::Journal::is_empty")]
    pub(crate) worker_reports: crate::worker_reports::Journal,
    /// Committed status and assigned slot in cursor order, including the terminal state.
    #[serde(default)]
    pub(crate) progress: Vec<(JobState, Option<SlotRef>)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct RequestEntry {
    pub(crate) operation: Operation,
    pub(crate) record: RequestRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) document_rename_file: Option<(u64, u64)>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Operation {
    Register(#[serde(with = "crate::paths")] PathBuf, RunSettings),
    // Read old request journals without turning their blanket approvals into policy grants.
    ApproveWeakIsolation(WorkspaceId),
    ApproveExecutionPolicy(ExecutionPolicy),
    SetWorkspaceNetworkAccess(WorkspaceId, NetworkAccess),
    Open(WorkspaceId),
    Close(WorkspaceId),
    Delete(WorkspaceId, DeleteConfirmation),
    Submit(WorkspaceId, SnapshotId, Command),
    SubmitWithSkills(WorkspaceId, SnapshotId, Command, SkillSnapshot),
    SubmitWithConfiguration(WorkspaceId, SnapshotId, Command, SkillSnapshot, McpSnapshot),
    SubmitAgent(AgentRequest),
    SubmitAgentModel(AgentRequest, AgentModel, SkillSnapshot),
    Develop(AgentRequest, TestSpec),
    DevelopWithSkills(AgentRequest, TestSpec, SkillSnapshot),
    Repair(String, CommitId),
    SubmitAgentWithSkills(AgentRequest, SkillSnapshot),
    AgentInput(JobId, AgentInput),
    AgentPermissions(JobId, AgentPermissions),
    Cancel(JobId),
    RenameDocument {
        workspace: WorkspaceId,
        source: String,
        destination: String,
        expected_revision: String,
    },
}

#[cfg(test)]
mod compatibility_tests {
    use super::*;

    #[test]
    fn saved_job_without_skill_and_mcp_fields_loads_with_empty_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let id: JobId = "job-old".into();
        let workspace: WorkspaceId = "workspace".into();
        let entry = JobEntry {
            job: Job {
                id: id.clone(),
                ws: workspace.clone(),
                actor: "owner".into(),
                input: Version {
                    id: "snapshot".into(),
                    ws: workspace,
                    document_limits: None,
                    source: Source::Registered,
                    base_commit: None,
                    excluded_inputs: Vec::new(),
                    expires_at: Time(100),
                },
                placement: Placement::Auto,
                slot: None,
                state: JobState::Succeeded,
            },
            command: Command {
                argv: vec!["true".into()],
                cwd: PathBuf::new(),
                mode: Mode::ReadOnly,
                placement: Placement::Auto,
                timeout: 1000,
            },
            skills: SkillSnapshot::default(),
            mcp: McpSnapshot::default(),
            agent: None,
            directory: "job-old".into(),
            input_policy: 0,
            runner: None,
            boot_id: None,
            policy: None,
            result: None,
            work_activity_expires_at: None,
            work_activity_output_purged: false,
            worker_reports: Default::default(),
            progress: Vec::new(),
        };
        let mut state = State::default();
        state.jobs.insert(id.clone(), entry);
        let mut saved = serde_json::to_value(state).unwrap();
        let old = saved["jobs"][&id.0].as_object_mut().unwrap();
        assert!(old.remove("skills").is_some());
        assert!(old.remove("mcp").is_some());
        assert!(old.remove("boot_id").is_some());
        fs::write(
            dir.path().join("state.json"),
            serde_json::to_vec(&saved).unwrap(),
        )
        .unwrap();
        let (_store, loaded) = Store::open(dir.path()).unwrap();
        let job = &loaded.jobs[&id];
        assert_eq!(job.skills, SkillSnapshot::default());
        assert_eq!(job.mcp, McpSnapshot::default());
        assert_eq!(job.job.id, id);
    }
}
