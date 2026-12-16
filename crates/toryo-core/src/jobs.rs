use crate::git;
use crate::paths::relative;
use crate::store::{
    sync_directory, sync_file, sync_tree, write_json, JobEntry, Observed, Operation, State,
    WorkspaceEntry,
};
use crate::*;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::thread;

impl ToryoCore {
    /// Observe the current eligible Git files so submission can detect stale input.
    pub fn observe_workspace(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
    ) -> Result<Version, Error> {
        self.observe_workspace_with_limits(actor, workspace).map(|(version, _)| version)
    }

    /// Return advisory sizes alongside the version without storing a report in every job.
    pub fn observe_workspace_with_limits(
        &self, actor: &ActorId, workspace: &WorkspaceId,
    ) -> Result<(Version, crate::DocumentPreflight), Error> {
        self.observe_directory(actor, workspace, None)
    }

    pub(crate) fn observe_directory(
        &self, actor: &ActorId, workspace: &WorkspaceId, directory: Option<&DirectoryJobPolicy>,
    ) -> Result<(Version, crate::DocumentPreflight), Error> {
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.workspace(actor, workspace)?;
        if let Some(scope) = directory {
            if !matches!(entry.workspace.state, WorkspaceState::Closed | WorkspaceState::Open) {
                return Err(Error::WorkspaceBusy);
            }
            self.inner.validate_directory_job(entry, Mode::Writable, scope)?;
        }
        #[cfg(not(windows))]
        let capture = {
            let staging = self.inner.store.observe()?;
            capture(entry, staging.path())?
        };
        #[cfg(windows)]
        let capture = observe(entry)?;
        let mut state = runtime.state.clone();
        let version = Version {
            id: SnapshotId(state.allocate("snapshot")),
            ws: workspace.clone(),
            document_limits: None,
            source: Source::Registered,
            base_commit: capture.fingerprint.base.clone(),
            excluded_inputs: capture.excluded_inputs,
            expires_at: expires(self.inner.retention.versions),
        };
        state.versions.insert(
            version.id.clone(),
            Observed {
                version: version.clone(),
                fingerprint: Some(capture.fingerprint),
            },
        );
        self.inner.commit(&mut runtime, state)?;
        Ok((version, capture.document_limits))
    }

    /// Observe a committed Git tree without reading the workspace files.
    pub fn observe_commit(
        &self,
        actor: &ActorId,
        workspace: &WorkspaceId,
        commit: &CommitId,
    ) -> Result<Version, Error> {
        if !matches!(commit.0.len(), 40 | 64)
            || !commit.0.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(Error::InvalidInput);
        }
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.workspace(actor, workspace)?;
        if entry.identity.plain_directory {
            return Err(Error::InvalidRoot);
        }
        git::verify(&entry.workspace.root, &entry.identity)?;
        let typed = git::command(&entry.workspace.root)
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_NO_LAZY_FETCH", "1")
            .args(["cat-file", "-t", &commit.0])
            .output()?;
        if !typed.status.success() || !matches!(typed.stdout.as_slice(), b"commit\n" | b"commit\r\n") {
            return Err(Error::NotFound);
        }
        let mut state = runtime.state.clone();
        let version = Version {
            id: SnapshotId(state.allocate("snapshot")),
            ws: workspace.clone(),
            document_limits: None,
            source: Source::GitCommit,
            base_commit: Some(commit.clone()),
            excluded_inputs: queue::commit_inputs(entry, commit)?.exclusions(),
            expires_at: expires(self.inner.retention.versions),
        };
        state.versions.insert(
            version.id.clone(),
            Observed { version: version.clone(), fingerprint: None },
        );
        self.inner.commit(&mut runtime, state)?;
        Ok(version)
    }

    /// Verify the observed input, durably pin it, and accept a command for execution.
    pub fn submit_command(
        &self,
        actor: &ActorId,
        request: &RequestId,
        workspace: &WorkspaceId,
        snapshot: &SnapshotId,
        command: Command,
    ) -> Result<Receipt<Job>, Error> {
        self.submit_command_with_skills(
            actor,
            request,
            workspace,
            snapshot,
            command,
            SkillSnapshot::default(),
        )
    }

    /// Accept a command with a job-local, content-verified skill selection.
    pub fn submit_command_with_skills(
        &self,
        actor: &ActorId,
        request: &RequestId,
        workspace: &WorkspaceId,
        snapshot: &SnapshotId,
        command: Command,
        skills: SkillSnapshot,
    ) -> Result<Receipt<Job>, Error> {
        self.submit_command_with_configuration(
            actor,
            request,
            workspace,
            snapshot,
            command,
            skills,
            McpSnapshot::default(),
        )
    }

    /// Accept a command with explicitly selected skills and MCP servers.
    pub fn submit_command_with_configuration(
        &self,
        actor: &ActorId,
        request: &RequestId,
        workspace: &WorkspaceId,
        snapshot: &SnapshotId,
        command: Command,
        skills: SkillSnapshot,
        mcp: McpSnapshot,
    ) -> Result<Receipt<Job>, Error> {
        let operation = if !mcp.servers().is_empty() {
            Operation::SubmitWithConfiguration(
                workspace.clone(),
                snapshot.clone(),
                command.clone(),
                skills.clone(),
                mcp.clone(),
            )
        } else if skills.skills().is_empty() {
            Operation::Submit(workspace.clone(), snapshot.clone(), command.clone())
        } else {
            Operation::SubmitWithSkills(
                workspace.clone(),
                snapshot.clone(),
                command.clone(),
                skills.clone(),
            )
        };
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.workspace(actor, workspace)?;
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return Ok(receipt.job());
        }
        if runtime.shutting_down {
            return Err(Error::Unavailable);
        }
        match entry.workspace.state {
            WorkspaceState::Open => {}
            WorkspaceState::RecoveryRequired => return Err(Error::RecoveryRequired),
            _ => return Err(Error::WorkspaceClosed),
        }
        let policy = self.inner.command_policy(entry, command.mode, &command.placement)
            .ok_or_else(|| self.inner.sandbox_unavailable())?;
        if command.argv.first().is_none_or(String::is_empty)
            || command.argv.iter().any(|arg| arg.contains('\0'))
            || command.timeout == 0
        {
            return Err(Error::InvalidInput);
        }
        if !relative(&command.cwd) {
            return Err(Error::OutsideWorkspace);
        }
        if let Placement::Slot(reference) = &command.placement {
            let slot = find_slot(entry, reference).ok_or(Error::StaleSlot)?;
            if slot.state != SlotState::Idle
                || runtime.state.jobs.values().any(|job| {
                    job.job.state == JobState::Queued
                        && job.job.ws == *workspace
                        && job.job.placement == command.placement
                })
            {
                return Err(Error::SlotBusy);
            }
        }

        let (staging, directory, version) =
            self.inner
                .pin_input(&runtime.state, entry, snapshot, &command.cwd)?;
        if command.placement == Placement::ReleaseBuild
            && (command.mode != Mode::Writable || version.source != Source::GitCommit)
        {
            return Err(Error::Forbidden);
        }
        let mut state = runtime.state.clone();
        let job = Job {
            id: JobId(state.allocate("job")),
            ws: workspace.clone(),
            actor: actor.clone(),
            input: version,
            placement: command.placement.clone(),
            slot: None,
            state: JobState::Queued,
        };
        state.jobs.insert(
            job.id.clone(),
            JobEntry {
                job: job.clone(),
                command,
                skills,
                mcp,
                agent: None,
                directory,
                input_policy: git::INPUT_POLICY,
                runner: None,
                boot_id: None,
                policy: Some(policy),
                result: None,
                work_activity_expires_at: None,
                work_activity_output_purged: false,
                worker_reports: Default::default(),
                progress: Vec::new(),
            },
        );
        let receipt = state.accept(
            actor,
            request,
            operation,
            Accepted::Submit(job),
            RequestState::Completed,
            expires(self.inner.retention.requests),
        );
        self.inner.commit(&mut runtime, state)?;
        let _ = staging.keep();
        self.inner.schedule_dispatch();
        Ok(receipt.job())
    }

    /// Read the managed Git ref of a successfully published writable agent result.
    pub fn agent_git_result(&self, actor: &ActorId, job: &JobId) -> Result<GitResult, Error> {
        let rt = self.inner.lock()?;
        let entry = rt.state.job(actor, job)?;
        self.inner.store.published(entry)
    }

    /// Load the skill snapshot belonging to an authenticated actor's job.
    pub fn get_job_skills(&self, actor: &ActorId, job: &JobId) -> Result<SkillSnapshot, Error> {
        let runtime = self.inner.lock()?;
        Ok(runtime.state.job(actor, job)?.skills.clone())
    }

    /// Load the MCP selection belonging to an authenticated actor's job.
    pub fn get_job_mcp(&self, actor: &ActorId, job: &JobId) -> Result<McpSnapshot, Error> {
        let runtime = self.inner.lock()?;
        Ok(runtime.state.job(actor, job)?.mcp.clone())
    }

    /// Return the current status of a job owned by the authenticated actor.
    pub fn get_job(&self, actor: &ActorId, job: &JobId) -> Result<Job, Error> {
        let runtime = self.inner.lock()?;
        Ok(runtime.state.job(actor, job)?.job.clone())
    }

    /// Retrieve a terminal result after its output and log references are committed.
    pub fn get_job_result(&self, actor: &ActorId, job: &JobId) -> Result<JobResult, Error> {
        let runtime = self.inner.lock()?;
        let entry = runtime.state.job(actor, job)?;
        let result = entry.result.as_ref().ok_or(Error::Pending)?;
        if result.expires_at.0 <= now().0 {
            return Err(Error::ResultExpired);
        }
        let mut result = result.clone();
        result.worker_reports = entry.worker_reports();
        if let Some(execution) = &mut result.execution {
            // Older stored reports combined containment and termination in one control.
            execution.record_process_tree_result(result.end);
        }
        Ok(result)
    }

    /// Read all or part of a saved log belonging to the authenticated actor.
    ///
    /// The ID must name a log published in a committed job result. The reference
    /// in the response describes the whole log, even when reading only a range.
    pub fn get_artifact(
        &self,
        actor: &ActorId,
        artifact: &ArtifactId,
        range: Option<ByteRange>,
    ) -> Result<ArtifactRead, Error> {
        let runtime = self.inner.lock()?;
        let (job, reference) = runtime
            .state
            .jobs
            .iter()
            .find_map(|(job, entry)| {
                let result = entry.result.as_ref()?;
                let reference = result.artifacts.iter().find(|item| &item.id == artifact)?;
                Some((job, reference))
            })
            .ok_or(Error::NotFound)?;
        let entry = runtime.state.job(actor, job)?;
        if reference.expires_at.0 <= now().0 {
            return Err(Error::ResultExpired);
        }
        let reference = reference.clone();
        let directory = self.inner.store.job(entry);
        drop(runtime);

        let range = range.unwrap_or(ByteRange {
            start: 0,
            end: reference.size,
        });
        if range.start > range.end || range.end > reference.size {
            return Err(Error::InvalidRange);
        }
        let file = git::open_regular(&directory, Path::new(log_name(reference.kind)))?
            .ok_or(Error::Unavailable)?;
        if file.metadata()?.len() != reference.size {
            return Err(Error::Unavailable);
        }
        let bytes = read_bytes(file, range)?;
        Ok(ArtifactRead {
            reference,
            range,
            bytes,
        })
    }

    /// Read a regular file from a retained job output owned by the authenticated actor.
    ///
    /// Use the snapshot ID in the job result and a path relative to that snapshot.
    pub fn read_saved_file(
        &self,
        actor: &ActorId,
        snapshot: &SnapshotId,
        path: &Path,
    ) -> Result<Vec<u8>, Error> {
        self.read_saved_file_bytes(actor, snapshot, path, None)
    }

    pub(crate) fn read_saved_file_bytes(
        &self,
        actor: &ActorId,
        snapshot: &SnapshotId,
        path: &Path,
        range: Option<ByteRange>,
    ) -> Result<Vec<u8>, Error> {
        let runtime = self.inner.lock()?;
        let (job, version) = runtime
            .state
            .jobs
            .iter()
            .find_map(|(job, entry)| match &entry.result.as_ref()?.output {
                SavedOutput::Snapshot { version, .. } if &version.id == snapshot => {
                    Some((job, version))
                }
                _ => None,
            })
            .ok_or(Error::NotFound)?;
        let entry = runtime.state.job(actor, job)?;
        if version.expires_at.0 <= now().0 {
            return Err(Error::VersionExpired);
        }
        if path.as_os_str().is_empty() || !relative(path) {
            return Err(Error::OutsideWorkspace);
        }
        let directory = self.inner.store.job(entry);
        drop(runtime);

        let file = git::open_regular(&directory, &Path::new("output").join(path))?
            .ok_or(Error::NotFound)?;
        let length = file.metadata()?.len();
        let range = range.unwrap_or(ByteRange { start: 0, end: length });
        let end = range.end.min(length);
        if range.start > end {
            return Err(Error::InvalidRange);
        }
        read_bytes(file, ByteRange { start: range.start, end })
    }

    /// Cancel a queued job immediately or request termination of a running job.
    pub fn cancel_job(
        &self,
        actor: &ActorId,
        request: &RequestId,
        job: &JobId,
    ) -> Result<Receipt<Job>, Error> {
        let mut runtime = self.inner.lock()?;
        let entry = runtime.state.job(actor, job)?;
        let operation = Operation::Cancel(job.clone());
        if let Some(receipt) = runtime.state.replay(actor, request, &operation, now())? {
            return Ok(receipt.job());
        }

        let status = entry.job.state;
        let mut state = runtime.state.clone();
        let entry = state.jobs.get_mut(job).expect("job exists");
        match status {
            JobState::Queued => terminal(
                entry,
                JobEnd::Cancelled,
                SavedOutput::None,
                Vec::new(),
                expires(self.inner.retention.results),
            ),
            JobState::Running => entry.job.state = JobState::Cancelling,
            _ => {}
        }
        let accepted = Accepted::Cancel(entry.job.clone());
        let receipt = state.accept(
            actor,
            request,
            operation,
            accepted,
            RequestState::Completed,
            expires(self.inner.retention.requests),
        );
        self.inner.commit(&mut runtime, state)?;
        if status == JobState::Queued {
            runtime.agent_mcp.remove(job);
        }
        if let Some(stop) = runtime.active.get(job) {
            stop.request(StopReason::Cancel);
        }
        self.inner.dispatch(&mut runtime);
        Ok(receipt.job())
    }
}

fn read_bytes(mut file: File, range: ByteRange) -> Result<Vec<u8>, Error> {
    let length = range.end - range.start;
    let size = usize::try_from(length).map_err(|_| Error::Unavailable)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| Error::Unavailable)?;
    bytes.resize(size, 0);
    file.seek(SeekFrom::Start(range.start))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn capture_workspace(entry: &WorkspaceEntry, destination: &Path) -> Result<git::Capture, Error> {
    let workspace = &entry.workspace;
    if entry.identity.plain_directory {
        git::capture_directory(&workspace.root, &workspace.settings, Some(destination))
    } else {
        git::capture(&workspace.root, &workspace.settings, destination)
    }
}

#[cfg(windows)]
fn fingerprint_workspace(entry: &WorkspaceEntry) -> Result<git::Capture, Error> {
    let workspace = &entry.workspace;
    if entry.identity.plain_directory {
        git::capture_directory(&workspace.root, &workspace.settings, None)
    } else {
        git::fingerprint(&workspace.root, &workspace.settings)
    }
}

// Observation retains only the fingerprint, so Windows need not create a copy.
#[cfg(windows)]
fn observe(entry: &WorkspaceEntry) -> Result<git::Capture, Error> {
    let workspace = &entry.workspace;
    for _ in 0..3 {
        git::verify(&workspace.root, &entry.identity)?;
        let first = fingerprint_workspace(entry);
        let second = fingerprint_workspace(entry);
        git::verify(&workspace.root, &entry.identity)?;
        match (first, second) {
            (Ok(first), Ok(second)) if first == second => return Ok(second),
            (Ok(_), Ok(_))
            | (Err(Error::StaleVersion), Ok(_) | Err(Error::StaleVersion))
            | (Ok(_), Err(Error::StaleVersion)) => continue,
            (Err(error), _) | (_, Err(error)) => return Err(error),
        }
    }
    Err(Error::Unavailable)
}

fn capture(entry: &WorkspaceEntry, destination: &Path) -> Result<git::Capture, Error> {
    let workspace = &entry.workspace;
    #[cfg(not(windows))]
    let verification = tempfile::tempdir_in(destination.parent().ok_or(Error::Unavailable)?)?;
    #[cfg(not(windows))]
    let probe = verification.path().join("probe");
    for attempt in 0..3 {
        if attempt > 0 {
            fs::remove_dir_all(destination)?;
            fs::create_dir(destination)?;
            #[cfg(not(windows))]
            fs::remove_dir_all(&probe)?;
        }
        #[cfg(not(windows))]
        fs::create_dir(&probe)?;
        git::verify(&workspace.root, &entry.identity)?;
        #[cfg(not(windows))]
        let first = capture_workspace(entry, &probe);
        #[cfg(windows)]
        let first = fingerprint_workspace(entry);
        let second = capture_workspace(entry, destination);
        git::verify(&workspace.root, &entry.identity)?;
        match (first, second) {
            (Ok(first), Ok(second)) if first == second => return Ok(second),
            (Ok(_), Ok(_))
            | (Err(Error::StaleVersion), Ok(_) | Err(Error::StaleVersion))
            | (Ok(_), Err(Error::StaleVersion)) => continue,
            (Err(error), _) | (_, Err(error)) => return Err(error),
        }
    }
    Err(Error::Unavailable)
}

fn find_slot<'a>(entry: &'a WorkspaceEntry, reference: &SlotRef) -> Option<&'a Slot> {
    entry.slots.iter().find(|slot| &slot.reference == reference)
}

enum Next {
    Run(JobId, SlotRef, ExecutionPolicy),
    Changed(JobId),
}

impl Inner {
    pub(crate) fn start_copy_maintenance(inner: &Arc<Self>) -> Result<(), Error> {
        let weak = Arc::downgrade(inner);
        inner.sweep_copies();
        thread::Builder::new().name("toryo-copy-maintenance".into()).spawn(move || loop {
            thread::park_timeout(build_copies::BuildCopies::interval());
            let Some(inner) = weak.upgrade() else { break };
            inner.sweep_copies();
            inner.schedule_dispatch();
        })?;
        Ok(())
    }

    fn sweep_copies(&self) {
        self.build_copies.sweep();
        if let Err(error) = self.purge_work_activity(now()) {
            eprintln!("toryo work activity retention: {error}");
        }
        if self.backend.preserves_interruptions() {
            let entries = self.lock().map(|runtime| interrupted::abandoned(&runtime.state, &self.store));
            if let Ok(entries) = entries {
                interrupted::expire(entries, &self.build_copies);
            }
        }
    }

    pub(crate) fn start_dispatcher(wakeups: mpsc::Receiver<Arc<Self>>) -> Result<(), Error> {
        thread::Builder::new()
            .name("toryo-dispatch".into())
            .spawn(move || {
                while let Ok(inner) = wakeups.recv() {
                    let Ok(mut runtime) = inner.lock() else { break };
                    inner.dispatch(&mut runtime);
                }
            })?;
        Ok(())
    }

    pub(crate) fn schedule_dispatch(self: &Arc<Self>) {
        // A pending wake covers every committed job and keeps the core alive
        // until the dispatch pass. The idle dispatcher holds only the receiver.
        let _ = self.dispatch_wake.try_send(Arc::clone(self));
    }

    pub(crate) fn pin_input(
        &self,
        state: &State,
        entry: &WorkspaceEntry,
        snapshot: &SnapshotId,
        cwd: &Path,
    ) -> Result<(tempfile::TempDir, String, Version), Error> {
        let observed = state
            .versions
            .get(snapshot)
            .filter(|observed| observed.version.ws == entry.workspace.id)
            .ok_or(Error::StaleVersion)?;
        if observed.version.expires_at.0 <= now().0 {
            return Err(Error::VersionExpired);
        }
        let staging = self.store.new_job()?;
        let input = staging.path().join("input");
        if observed.version.source == Source::GitCommit {
            let commit = observed.version.base_commit.as_ref().ok_or(Error::StaleVersion)?;
            if queue::materialize(entry, commit, &input)? != observed.version.excluded_inputs {
                return Err(Error::StaleVersion);
            }
        } else {
            fs::create_dir(&input)?;
            let fingerprint = observed.fingerprint.as_ref().ok_or(Error::StaleVersion)?;
            let pinned = capture(entry, &input)?;
            if &pinned.fingerprint != fingerprint
                || pinned.excluded_inputs != observed.version.excluded_inputs
            {
                return Err(Error::StaleVersion);
            }
        }
        // Even an internal link is not a directory grant. Check each component
        // in the private pin before any runner uses the working directory.
        let mut directory = PathBuf::new();
        for part in cwd.iter() {
            directory.push(part);
            if let Some(skipped) = observed
                .version
                .excluded_inputs
                .iter()
                .find(|e| e.path == directory)
            {
                return Err(git::refused(&directory, skipped.kind));
            }
            match fs::symlink_metadata(input.join(&directory)) {
                Ok(info) if info.is_dir() => {}
                Ok(info) if info.is_symlink() => {
                    return Err(git::refused(&directory, InputKind::Symlink))
                }
                _ => return Err(git::refused(&directory, InputKind::Other)),
            }
        }
        self.finish_pin(staging, observed.version.clone())
    }

    pub(crate) fn finish_pin(&self, staging: tempfile::TempDir, version: Version)
        -> Result<(tempfile::TempDir, String, Version), Error>
    {
        sync_tree(&staging.path().join("input"))?;
        sync_directory(staging.path())?;
        sync_directory(&self.store.root.join("jobs"))?;
        let directory = staging
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(Error::Unavailable)?
            .to_owned();
        Ok((staging, directory, version))
    }

    fn command_policy(&self, workspace: &WorkspaceEntry, mode: Mode, placement: &Placement) -> Option<ExecutionPolicy> {
        let execution = self.workspace_execution(workspace, mode);
        if !execution.allows() {
            return None;
        }
        let mut policy = execution.policy;
        if *placement == Placement::ConfiguredBuild || cfg!(windows) && *placement == Placement::ReleaseBuild {
            let runner = execution.windows_test_runner?;
            if mode != Mode::Writable || runner.runner != WindowsTestRunner::Unelevated {
                return None;
            }
            policy.runner = "windows-codex-unelevated-build".into();
            policy.allow_network = runner.allow_network;
            policy.allow_local_connections = runner.allow_local_connections;
            policy.capabilities.filesystem_isolation = false;
            policy.capabilities.read_only_enforcement = false;
            policy.capabilities.credential_isolation = false;
            policy.capabilities.network_isolation = false;
            policy.controls = vec![ControlReport {
                control: "Configured Windows build runner".into(),
                status: ControlStatus::Planned,
                reason: "The owner selected the unelevated Codex sandbox with the installed Windows build tools.".into(),
            }];
        }
        Some(policy)
    }

    fn next(&self, state: &State) -> Option<Next> {
        let shared_claimed = state.jobs.values().filter(|entry| {
            entry.job.placement.is_shared_build()
                && (matches!(entry.job.state, JobState::Running | JobState::Cancelling)
                    || state
                        .workspaces
                        .get(&entry.job.ws)
                        .zip(entry.job.slot.as_ref())
                        .and_then(|(workspace, reference)| find_slot(workspace, reference))
                        .is_some_and(|slot| slot.state == SlotState::Quarantined))
        }).count();
        let build_capacity = self.build_copies.capacity();
        for entry in state
            .jobs
            .values()
            .filter(|entry| entry.job.state == JobState::Queued)
        {
            let job = &entry.job;
            let Some(workspace) = state.workspaces.get(&job.ws) else {
                continue;
            };
            if workspace.workspace.state != WorkspaceState::Open {
                continue;
            }
            let mode = entry
                .agent
                .as_ref()
                .map_or(entry.command.mode, agent::AgentEntry::mode);
            let policy = if let Some(agent) = &entry.agent {
                if let Some(scope) = &agent.directory_job {
                    if !agent.directory_ready {
                        continue;
                    }
                    if self.validate_directory_job(workspace, mode, scope).is_err() {
                        return Some(Next::Changed(job.id.clone()));
                    }
                }
                self.workspace_execution(workspace, mode).policy
            } else {
                let Some(policy) = self.command_policy(workspace, mode, &job.placement) else {
                    return Some(Next::Changed(job.id.clone()));
                };
                if entry.policy.as_ref() != Some(&policy) {
                    return Some(Next::Changed(job.id.clone()));
                }
                policy
            };
            if !self.store.job(entry).join("input").is_dir() {
                return Some(Next::Changed(job.id.clone()));
            }
            let slot = match &job.placement {
                Placement::Slot(reference) => match find_slot(workspace, reference) {
                    Some(slot) if slot.state == SlotState::Idle => Some(slot),
                    Some(_) => None,
                    None => return Some(Next::Changed(job.id.clone())),
                },
                placement if placement.is_shared_build() && shared_claimed >= build_capacity => {
                    self.build_copies.record_dispatch_wait(&self.store.job(entry));
                    continue;
                }
                _ => workspace
                    .slots
                    .iter()
                    .find(|slot| slot.state == SlotState::Idle),
            };
            if let Some(slot) = slot {
                if entry.input_policy != git::INPUT_POLICY {
                    let input = self.store.job(entry).join("input");
                    if git::verify_pinned_inputs(&input, &input, &workspace.workspace.settings)
                        .is_err()
                    {
                        return Some(Next::Changed(job.id.clone()));
                    }
                }
                return Some(Next::Run(
                    job.id.clone(),
                    slot.reference.clone(),
                    policy,
                ));
            }
        }
        None
    }

    pub(crate) fn dispatch(self: &Arc<Self>, runtime: &mut Runtime) {
        if runtime.shutting_down {
            return;
        }
        while !runtime.storage_fault {
            let Some(next) = self.next(&runtime.state) else {
                return;
            };
            let mut state = runtime.state.clone();
            match next {
                Next::Changed(id) => {
                    terminal(
                        state.jobs.get_mut(&id).expect("queued job"),
                        JobEnd::ConditionsChanged,
                        SavedOutput::None,
                        Vec::new(),
                        expires(self.retention.results),
                    );
                    if self.commit_or_fault(runtime, state) {
                        runtime.agent_mcp.remove(&id);
                    }
                }
                Next::Run(id, slot, policy) => {
                    let entry = state.jobs.get_mut(&id).expect("queued job");
                    entry.job.state = JobState::Running;
                    entry.job.slot = Some(slot);
                    entry.boot_id = self.boot_id.clone();
                    if let Some(agent) = &entry.agent {
                        entry.runner = Some(match agent.request.adapter {
                            AgentAdapter::Codex => "codex-app-server",
                            AgentAdapter::Claude => "claude-code",
                        }.into());
                    } else {
                        entry.runner = Some(self.runner.name().to_owned());
                        entry.policy = Some(policy);
                    }
                    let work = entry.clone();
                    assigned_slot(&mut state, &work.job).state = SlotState::Leased;
                    if !self.commit_or_fault(runtime, state) {
                        return;
                    }
                    let stop = StopToken::default();
                    runtime.active.insert(id.clone(), stop.clone());
                    let mut investigation = interrupted::Investigation::pending(
                        &runtime.state,
                        &self.store,
                        &work.job.ws,
                    );
                    if matches!(work.job.input.source, Source::IntegrationTrial(_)) {
                        investigation = None;
                    }
                    if let (Some(note), Some(agent)) = (investigation.as_mut(), &work.agent) {
                        let adapter = agent.request.adapter;
                        if let Some(thread) = note.conversation.thread_id.take() {
                            // Only one active job may use a recovered conversation.
                            let key = (adapter, thread);
                            let matching_model = adapter == AgentAdapter::Codex
                                || note.conversation.selection.as_ref() == Some(&agent.model_selection());
                            if note.conversation.adapter == Some(adapter)
                                && matching_model
                                && !runtime.resuming_conversations.values().any(|active| *active == key)
                            {
                                note.conversation.thread_id = Some(key.1.clone());
                                runtime.resuming_conversations.insert(id.clone(), key);
                            }
                        }
                    }
                    let inner = Arc::clone(self);
                    if thread::Builder::new()
                        .name(id.0.clone())
                        .spawn(move || inner.execute(work, stop, investigation))
                        .is_err()
                    {
                        runtime.active.remove(&id);
                        runtime.agent_mcp.remove(&id);
                        runtime.resuming_conversations.remove(&id);
                        let mut state = runtime.state.clone();
                        let job = state.jobs[&id].job.clone();
                        terminal(
                            state.jobs.get_mut(&id).expect("running job"),
                            JobEnd::StartFailed,
                            SavedOutput::None,
                            Vec::new(),
                            expires(self.retention.results),
                        );
                        release_slot(&mut state, &job, false);
                        self.commit_or_fault(runtime, state);
                    }
                }
            }
        }
    }

    fn execute(
        self: Arc<Self>,
        entry: JobEntry,
        stop: StopToken,
        investigation: Option<interrupted::Investigation>,
    ) {
        let note = investigation.as_ref().map(|item| item.text.as_str());
        let directory = self.store.job(&entry);
        let input = directory.join("input");
        let work = directory.join("work");
        let output = directory.join("output");
        let mode = if entry.agent.is_some() {
            Mode::Writable
        } else {
            entry.command.mode
        };
        let mut native_writable = false;
        let stdout = directory.join(log_name(ArtifactKind::Stdout));
        let stderr = directory.join(log_name(ArtifactKind::Stderr));
        let outcome = if stop.reason().is_some() {
            RunOutcome::Stopped { started: false }
        } else if self.backend.materialize(&input, &work, mode).is_err() {
            RunOutcome::StartFailed
        } else if let Some(agent) = &entry.agent {
            let run = agent::AgentRun {
                inner: &self,
                entry: &entry,
                stop: &stop,
                investigation: note,
                conversation: investigation.as_ref().map(|item| &item.conversation),
            };
            let (outcome, writable) = match agent.request.adapter {
                AgentAdapter::Codex => self.codex.run(&run, &work, &stdout, &stderr),
                AgentAdapter::Claude => self.claude.run(&run, &work, &stdout, &stderr),
            };
            native_writable = writable;
            outcome
        } else if let Some(policy) = &entry.policy {
            let cwd = work.join(&entry.command.cwd);
            let mut command = entry.command.clone();
            if entry.job.placement.is_shared_build() {
                command.argv = build_copies::latex_argv(&command.argv);
            }
            let context = RunContext {
                job: &entry.job.id,
                input: &entry.job.input,
                command: &command,
                skills: &entry.skills,
                mcp: &entry.mcp,
                allow_network: policy.allow_network,
                allow_local_connections: policy.allow_local_connections,
                working_tree: &work,
                cwd: &cwd,
                scratch: &directory.join("scratch"),
                interruption: investigation
                    .as_ref()
                    .map(|item| (item.text.as_str(), item.paths.as_slice())),
                stdout: &stdout,
                stderr: &stderr,
                stop: &stop,
            };
            if entry.job.placement.is_shared_build() {
                self.run_shared(&entry.job.ws, context)
            } else if mode == Mode::Writable {
                self.run_worker(&entry.job.ws, context)
            } else {
                self.runner.run(context)
            }
        } else {
            RunOutcome::StartFailed
        };

        let (stop_reason, native_end) = {
            let Ok(mut runtime) = self.lock() else { return };
            let mut state = runtime.state.clone();
            assigned_slot(&mut state, &entry.job).state = SlotState::Cleaning;
            let native_end = state.jobs[&entry.job.id]
                .agent
                .as_ref()
                .and_then(agent::AgentEntry::end);
            if !self.commit_or_fault(&mut runtime, state) {
                return;
            }
            (stop.reason(), native_end)
        };
        let interrupted_copy = self.backend.preserves_interruptions()
            && (stop_reason == Some(StopReason::Close)
                || (stop_reason.is_none() && native_end == Some(JobEnd::Interrupted)));

        let started = match outcome {
            RunOutcome::StartFailed | RunOutcome::SandboxUnavailable { .. } => false,
            RunOutcome::Stopped { started } | RunOutcome::Unknown { started } => started,
            RunOutcome::Exit(_) | RunOutcome::TimedOut => true,
        };
        let unknown = matches!(outcome, RunOutcome::Unknown { .. });
        let writable = started
            && if entry.agent.is_some() {
                native_writable
            } else {
                entry.command.mode == Mode::Writable
            };
        let mut output_saved = false;
        let mut quarantine = unknown;
        if interrupted_copy && !unknown {
            if self.build_copies.detach_outputs(&work).is_ok() {
                let _ = interrupted::retain(&directory);
            }
        } else if !unknown {
            if writable {
                let saved = (|| {
                    if self.backend.name() == CopyBackend.name() {
                        self.build_copies
                            .detach_outputs(&work)
                            .map_err(|error| ("detach generated output", error))?;
                    }
                    self.backend
                        .save(&work, &output)
                        .map_err(|error| ("save output tree", error))?;
                    sync_tree(&output).map_err(|error| ("flush output tree", error))?;
                    sync_directory(&directory).map_err(|error| ("flush job directory", error))
                })();
                if let Err((operation, error)) = &saved {
                    let message = format!("Toryo {} could not {operation}: {error}", entry.job.id.0);
                    eprintln!("{message}");
                    if let Ok(mut log) = File::options().append(true).open(&stderr) {
                        use std::io::Write;
                        let _ = writeln!(log, "{message}");
                    }
                }
                output_saved = saved.is_ok();
                quarantine = !output_saved;
            }
            if !quarantine {
                quarantine = self.backend.discard(&work).is_err() || !work_removed(&work);
            }
        }

        let expires_at = expires(self.retention.results);
        let collect_logs = started && !unknown;
        let artifacts = if collect_logs || (interrupted_copy && !unknown) {
            collect_artifacts(&directory, &entry.job.id, expires_at)
        } else {
            Vec::new()
        };
        let logs_failed = collect_logs && artifacts.len() != LOG_KINDS.len();
        let Ok(mut runtime) = self.lock() else { return };
        // A close request received after the CopyBackend job entered cleaning
        // does not change the output already being published.
        let stop_reason = match stop.reason() {
            Some(StopReason::Close) if self.backend.preserves_interruptions() => stop_reason,
            reason => reason,
        };
        let mut end = match (outcome, stop_reason) {
            _ if interrupted_copy => JobEnd::Interrupted,
            (RunOutcome::Unknown { .. }, _) => JobEnd::Unknown,
            (RunOutcome::SandboxUnavailable { os_error }, _) if !quarantine => {
                JobEnd::SandboxUnavailable { os_error }
            }
            (_, Some(StopReason::Cancel)) => JobEnd::Cancelled,
            (_, Some(StopReason::Close)) => JobEnd::Interrupted,
            (_, _) if quarantine || logs_failed => JobEnd::SaveFailed,
            (RunOutcome::Exit(code), _) => native_end.unwrap_or(JobEnd::Exit(code)),
            (RunOutcome::TimedOut, _) => JobEnd::TimedOut,
            (
                RunOutcome::StartFailed
                | RunOutcome::Stopped { .. }
                | RunOutcome::SandboxUnavailable { .. },
                _,
            ) => JobEnd::StartFailed,
        };

        let mut git = None;
        let mut changed = None;
        if end == JobEnd::Exit(0) && output_saved && entry.agent.is_some()
            && !runtime.state.workspaces[&entry.job.ws].identity.plain_directory
        {
            let current = &runtime.state.jobs[&entry.job.id];
            match git_result::publish(&runtime.state.workspaces[&entry.job.ws], current, &directory)
            {
                Ok((result, has_changes)) => {
                    git = Some(result);
                    changed = Some(has_changes);
                }
                Err(_) => end = JobEnd::SaveFailed,
            }
        }
        let completion = Completion {
            git,
            changed,
            end,
            output_saved,
            writable: writable && !interrupted_copy,
            artifacts,
            expires_at,
            work_activity_expires_at: Some(expires(crate::work_activity::RETENTION)),
            quarantine,
            execution_applied: started,
            interrupted_copy,
        };
        // Seal the result after storage and cleanup so a restart can distinguish it
        // from an execution that may still have been running.
        if completion.store(&directory).is_err() {
            runtime.storage_fault = true;
            self.notify_changed();
            return;
        }
        let mut state = runtime.state.clone();
        completion.apply(&mut state, &entry.job);
        if end == JobEnd::Exit(0) {
            if let Some(investigation) = investigation {
                state
                    .workspaces
                    .get_mut(&entry.job.ws)
                    .expect("workspace exists")
                    .pending_interruptions
                    .retain(|job| !investigation.jobs.contains(job));
            }
        }
        if quarantine {
            state.finish_transition(
                &entry.job.ws,
                WorkspaceState::Closed,
                RequestState::Failed(Error::RecoveryRequired),
            );
        }
        runtime.active.remove(&entry.job.id);
        runtime.agent_mcp.remove(&entry.job.id);
        runtime.resuming_conversations.remove(&entry.job.id);
        if self.commit_or_fault(&mut runtime, state) {
            self.dispatch(&mut runtime);
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Completion {
    #[serde(default)]
    git: Option<GitResult>,
    #[serde(default)]
    changed: Option<bool>,
    end: JobEnd,
    output_saved: bool,
    writable: bool,
    artifacts: Vec<ArtifactRef>,
    expires_at: Time,
    #[serde(default)]
    work_activity_expires_at: Option<Time>,
    quarantine: bool,
    #[serde(default)]
    execution_applied: bool,
    #[serde(default)]
    interrupted_copy: bool,
}

impl Store {
    pub(crate) fn published(&self, entry: &JobEntry) -> Result<GitResult, Error> {
        let result = entry.result.as_ref().ok_or(Error::Pending)?;
        if entry.agent.is_none() || result.end != JobEnd::Exit(0)
            || !matches!(result.output, SavedOutput::Snapshot { .. }) {
            return Err(Error::NotFound);
        }
        let file = File::open(self.job(entry).join("completion.json"))?;
        let completion: Completion = serde_json::from_reader(file)?;
        completion.git.ok_or(Error::NotFound)
    }
}

impl Completion {
    fn store(&self, directory: &Path) -> Result<(), Error> {
        write_json(&directory.join("completion.json"), self)?;
        sync_directory(directory)?;
        Ok(())
    }

    fn load(directory: &Path) -> Option<Self> {
        let file = File::open(directory.join("completion.json")).ok()?;
        let completion: Self = serde_json::from_reader(file).ok()?;
        stored_files(directory, completion.output_saved, &completion.artifacts)
            .then_some(completion)
    }

    fn apply(self, state: &mut State, job: &Job) {
        let output = if self.output_saved {
            SavedOutput::Snapshot {
                version: Version {
                    id: SnapshotId(format!("snapshot-{}", job.id.0)),
                    ws: job.ws.clone(),
                    document_limits: None,
                    source: Source::JobOutput(job.id.clone()),
                    base_commit: job.input.base_commit.clone(),
                    excluded_inputs: job.input.excluded_inputs.clone(),
                    expires_at: self.expires_at,
                },
                complete: matches!(self.end, JobEnd::Exit(_)),
            }
        } else if self.writable {
            SavedOutput::Unavailable
        } else {
            SavedOutput::None
        };
        let order = state.next_sequence();
        let entry = state.jobs.get_mut(&job.id).expect("known job");
        if let Some(agent) = &mut entry.agent {
            agent.completion_order = order;
        }
        terminal(entry, self.end, output, self.artifacts, self.expires_at);
        // Recover the original deadline if the completion was sealed before a restart.
        entry.work_activity_expires_at = Some(self.work_activity_expires_at.unwrap_or(self.expires_at));
        entry.result.as_mut().expect("terminal result").changed = self.changed;
        if self.execution_applied {
            entry.result.as_mut().expect("terminal result").execution =
                entry.policy.clone().map(|mut policy| {
                    for report in &mut policy.controls {
                        if report.status == ControlStatus::Planned {
                            report.status = ControlStatus::Applied;
                        }
                    }
                    let process_end = if self.interrupted_copy && self.quarantine {
                        JobEnd::Unknown
                    } else {
                        self.end
                    };
                    policy.record_process_tree_result(process_end);
                    policy
                });
        }
        release_slot(state, job, self.quarantine);
        if self.interrupted_copy {
            let workspace = state.workspaces.get_mut(&job.ws).expect("workspace exists");
            interrupted::record(workspace, &job.id);
        }
    }
}

pub(crate) fn retained(job: &JobEntry, directory: &Path) -> bool {
    job.result.as_ref().is_some_and(|result| {
        result.output != SavedOutput::Unavailable
            && stored_files(
                directory,
                matches!(result.output, SavedOutput::Snapshot { .. }),
                &result.artifacts,
            )
    })
}

fn stored_files(directory: &Path, output_saved: bool, artifacts: &[ArtifactRef]) -> bool {
    (!output_saved
        || fs::symlink_metadata(directory.join("output")).is_ok_and(|metadata| metadata.is_dir()))
        && artifacts.iter().all(|artifact| {
            fs::symlink_metadata(directory.join(log_name(artifact.kind)))
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() == artifact.size)
        })
}

fn log_name(kind: ArtifactKind) -> &'static str {
    match kind {
        ArtifactKind::Stdout => "stdout",
        ArtifactKind::Stderr => "stderr",
    }
}

const LOG_KINDS: [ArtifactKind; 2] = [ArtifactKind::Stdout, ArtifactKind::Stderr];

fn collect_artifacts(directory: &Path, id: &JobId, expires_at: Time) -> Vec<ArtifactRef> {
    let artifacts = LOG_KINDS
        .into_iter()
        .filter_map(|kind| {
            let name = log_name(kind);
            let mut file = git::open_regular(directory, Path::new(name)).ok()??;
            let (size, sha256) = git::hash_file(&mut file).ok()?;
            sync_file(&directory.join(name)).ok()?;
            Some(ArtifactRef {
                id: ArtifactId(format!("{}-{name}", id.0)),
                kind,
                size,
                sha256,
                expires_at,
            })
        })
        .collect();
    if sync_directory(directory).is_err() {
        return Vec::new();
    }
    artifacts
}

fn terminal(
    entry: &mut JobEntry,
    end: JobEnd,
    output: SavedOutput,
    artifacts: Vec<ArtifactRef>,
    expires_at: Time,
) {
    if let Some(agent) = &mut entry.agent {
        agent.finish(end);
    }
    entry.worker_reports.finish(end, entry.job.state);
    entry.job.state = match end {
        JobEnd::Exit(0) => JobState::Succeeded,
        JobEnd::Cancelled => JobState::Cancelled,
        JobEnd::Interrupted => JobState::Interrupted,
        JobEnd::Unknown => JobState::Unknown,
        _ => JobState::Failed,
    };
    entry.work_activity_expires_at = Some(expires(crate::work_activity::RETENTION));
    entry.result = Some(JobResult {
        job: entry.job.id.clone(),
        excluded_inputs: entry.job.input.excluded_inputs.clone(),
        end,
        output,
        artifacts,
        changed: None,
        execution: None,
        worker_reports: Default::default(),
        expires_at,
    });
}

fn assigned_slot<'a>(state: &'a mut State, job: &Job) -> &'a mut Slot {
    state
        .workspaces
        .get_mut(&job.ws)
        .expect("workspace exists")
        .slots
        .iter_mut()
        .find(|slot| Some(&slot.reference) == job.slot.as_ref())
        .expect("assigned slot exists")
}

fn release_slot(state: &mut State, job: &Job, quarantine: bool) {
    let slot = assigned_slot(state, job);
    if quarantine {
        slot.state = SlotState::Quarantined;
        state
            .workspaces
            .get_mut(&job.ws)
            .expect("workspace exists")
            .workspace
            .state = WorkspaceState::RecoveryRequired;
    } else {
        recycle_slot(slot);
        state.workspaces.get_mut(&job.ws).expect("workspace exists").retire_idle_slots();
    }
}

fn recycle_slot(slot: &mut Slot) {
    slot.reference.generation += 1;
    slot.state = SlotState::Idle;
}

fn work_removed(work: &Path) -> bool {
    matches!(fs::symlink_metadata(work), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}

pub(crate) fn recover(
    state: &mut State,
    store: &store::Store,
    backend: &dyn WorkspaceBackend,
    runner: &dyn Runner,
    retention: Retention,
    boot_id: Option<&str>,
) -> bool {
    let mut changed = false;
    let expires_at = expires(retention.results);
    let unresolved: Vec<_> = state
        .jobs
        .values()
        .filter(|entry| matches!(entry.job.state, JobState::Running | JobState::Cancelling))
        .map(|entry| entry.job.clone())
        .collect();
    for job in unresolved {
        let entry = &state.jobs[&job.id];
        let directory = store.job(entry);
        let copy = CopyBackend.preserves_interruptions()
            && state.workspaces[&job.ws].opened_with.as_deref() == Some(CopyBackend.name());
        let mut completion = Completion::load(&directory).unwrap_or_else(|| Completion {
            git: None,
            changed: None,
            end: if copy {
                JobEnd::Interrupted
            } else {
                JobEnd::Unknown
            },
            output_saved: false,
            writable: !copy && entry.command.mode == Mode::Writable,
            artifacts: Vec::new(),
            expires_at,
            work_activity_expires_at: Some(expires(crate::work_activity::RETENTION)),
            quarantine: true,
            execution_applied: false,
            interrupted_copy: copy,
        });
        if !completion.interrupted_copy {
            completion.quarantine |= !work_removed(&directory.join("work"));
        }
        completion.apply(state, &job);
        changed = true;
    }

    for entry in state.workspaces.values_mut() {
        if entry.workspace.state == WorkspaceState::Closed {
            continue;
        }
        let jobs_recovered = |slot: &Slot| {
            state
                .jobs
                .values()
                .find(|job| {
                    job.job.ws == entry.workspace.id
                        && job.job.slot.as_ref() == Some(&slot.reference)
                })
                .is_some_and(|job| {
                    if backend.preserves_interruptions() && job.job.state == JobState::Interrupted {
                        interrupted::new_boot(job.boot_id.as_deref(), boot_id)
                            && reconcile_interrupted(&entry.workspace, job, store, backend)
                    } else {
                        recover_job(&entry.workspace, job, store, backend, runner)
                    }
                })
        };
        if entry.opened_with.as_deref() == Some(backend.name())
            && entry
                .slots
                .iter()
                .filter(|slot| slot.state == SlotState::Quarantined)
                .all(jobs_recovered)
            && backend.recover(&entry.workspace).is_ok()
        {
            for slot in &mut entry.slots {
                if slot.state == SlotState::Quarantined {
                    recycle_slot(slot);
                }
            }
            entry.retire_idle_slots();
            entry.workspace.state = WorkspaceState::Closed;
            entry.opened_with = None;
            changed = true;
        } else if entry.workspace.state != WorkspaceState::RecoveryRequired {
            entry.workspace.state = WorkspaceState::RecoveryRequired;
            changed = true;
        }
    }
    for requests in state.requests.values_mut() {
        for entry in requests
            .values_mut()
            .filter(|entry| entry.record.state == RequestState::Pending)
        {
            let workspace = match &entry.operation {
                Operation::Open(workspace) | Operation::Close(workspace) => {
                    &state.workspaces[workspace].workspace
                }
                _ => continue,
            };
            entry.record.state = if workspace.state == WorkspaceState::RecoveryRequired {
                RequestState::Failed(Error::RecoveryRequired)
            } else if matches!(entry.operation, Operation::Close(_)) {
                RequestState::Completed
            } else {
                RequestState::Failed(Error::Unavailable)
            };
            changed = true;
        }
    }
    changed
}

fn recover_job(
    workspace: &Workspace,
    entry: &JobEntry,
    store: &store::Store,
    backend: &dyn WorkspaceBackend,
    runner: &dyn Runner,
) -> bool {
    let directory = store.job(entry);
    let work = directory.join("work");
    let scratch = directory.join("scratch");
    let context = recovery_context(workspace, entry, &work, &scratch);
    // A sealed result can establish termination even when backend cleanup failed.
    if entry.job.state == JobState::Unknown
        && (entry.runner.as_deref() != Some(runner.name()) || runner.recover_job(&context).is_err())
    {
        return false;
    }
    backend.recover_job(&context).is_ok()
        && work_removed(context.working_tree)
        && sync_directory(&directory).is_ok()
}

fn recovery_context<'a>(
    workspace: &'a Workspace,
    entry: &'a JobEntry,
    work: &'a Path,
    scratch: &'a Path,
) -> JobRecoveryContext<'a> {
    JobRecoveryContext {
        workspace,
        job: &entry.job,
        command: &entry.command,
        working_tree: work,
        scratch,
    }
}

fn reconcile_interrupted(
    workspace: &Workspace,
    entry: &JobEntry,
    store: &store::Store,
    backend: &dyn WorkspaceBackend,
) -> bool {
    let directory = store.job(entry);
    let work = directory.join("work");
    let scratch = directory.join("scratch");
    backend
        .recover_job(&recovery_context(workspace, entry, &work, &scratch))
        .is_ok()
}

impl Inner {
    /// An owner open request acknowledges uncertain termination for interrupted copies.
    pub(crate) fn acknowledge_interruption(
        &self,
        state: &mut State,
        id: &WorkspaceId,
    ) -> Result<(), Error> {
        let entry = &state.workspaces[id];
        if !self.backend.preserves_interruptions()
            || entry.opened_with.as_deref() != Some(self.backend.name())
        {
            return Err(Error::RecoveryRequired);
        }
        let mut jobs = Vec::new();
        for slot in entry
            .slots
            .iter()
            .filter(|slot| slot.state == SlotState::Quarantined)
        {
            let job = state
                .jobs
                .values()
                .find(|job| {
                    &job.job.ws == id
                        && job.job.slot.as_ref() == Some(&slot.reference)
                        && job.job.state == JobState::Interrupted
                })
                .ok_or(Error::RecoveryRequired)?;
            jobs.push(job);
        }
        if jobs.is_empty()
            || !jobs.into_iter().all(|job| {
                reconcile_interrupted(&entry.workspace, job, &self.store, self.backend.as_ref())
            })
            || self.backend.recover(&entry.workspace).is_err()
        {
            return Err(Error::RecoveryRequired);
        }
        let entry = state.workspaces.get_mut(id).expect("workspace exists");
        for slot in &mut entry.slots {
            if slot.state == SlotState::Quarantined {
                recycle_slot(slot);
            }
        }
        entry.retire_idle_slots();
        Ok(())
    }
}
