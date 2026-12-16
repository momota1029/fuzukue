//! Toryo server core for workspace and command management.
//!
//! Commands use pinned Git working-tree inputs. Linux requires a working sandbox.
//! Weak isolation requires owner review, with a job-scoped exception for local
//! offline Mac directory jobs authorized by the server.

mod agent;
mod attachments;
pub use attachments::AgentAttachment;
mod backend;
pub mod bibtex;
mod build_copies;
#[cfg(any(windows, test))]
mod codex_build_permissions;
pub mod build_cache;
pub mod codex_family;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod client;
mod command_session;
mod documents;
pub use documents::preflight::{preflight_documents, DocumentLimit, DocumentPreflight};
mod git;
mod git_result;
mod interrupted;
mod integration;
mod promotion;
mod push;
pub use integration::{ConflictResolution, IntegrationConfig, IntegrationReport, IntegrationState, ResultBundle};
pub use push::{PushCommand, PushOutcome};
mod jobs;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub mod local;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", all(test, unix)))]
mod offline_cargo;
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
#[path = "macos/cleanup.rs"]
mod macos_cleanup;
mod mcp;
mod paths;
mod policy;
mod queue;
mod merge_agent;
pub use queue::{QueueItem, QueueStatus, Trial};
mod runner;
mod skills;
mod shared_build;
#[cfg(any(unix, windows))]
mod build_mcp;
mod worker_reports;
pub use worker_reports::{MilestoneReport, OutcomeEvidence, WorkerOutcome, WorkerOutcomeKind, WorkerReports};
pub use shared_build::{BuildReport, BuildTiming, TestSpec, WindowsTestCapabilities, WindowsTestRunner};
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod startup_probe;
mod store;
pub mod synctex;
mod types;
pub mod update_channel;
#[cfg(windows)]
mod windows;
mod workspaces;
pub mod work_activity;

#[cfg(test)]
mod observation_tests;

#[cfg(test)]
mod dispatcher_ownership_tests {
    use super::*;
    use std::fs::{OpenOptions, TryLockError};
    use std::thread;
    use std::time::Instant;

    #[test]
    fn dev_probe_and_shutdown_wait_for_pushes_and_integrations_without_worker_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let core = ToryoCore::with_components(
            dir.path(), Arc::new(CopyBackend), Arc::new(ProcessRunner), Retention::default(),
        ).unwrap();
        let probe = dir.path().join("toryo-server.probe");
        std::fs::write(&probe, format!("poll:{:032x}", 1)).unwrap();
        let blocked = || {
            core.report_dev_idle(&probe);
            assert!(!probe.with_extension("clear").exists());
            assert!(!core.shutdown_if_idle().unwrap());
        };
        core.inner.lock().unwrap().active_pushes.insert(("owner".into(), "push".into()));
        blocked();
        {
            let mut runtime = core.inner.lock().unwrap();
            runtime.active_pushes.clear();
            runtime.integrating.insert(("workspace".into(), "main".into()), StopToken::default());
        }
        blocked();
        core.inner.lock().unwrap().integrating.clear();
        core.report_dev_idle(&probe);
        assert!(probe.with_extension("clear").exists());
        assert!(core.shutdown_if_idle().unwrap());
    }

    #[test]
    fn queued_dispatch_wake_owns_store_until_processed_after_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let core = ToryoCore::with_components(
            dir.path(),
            Arc::new(CopyBackend),
            Arc::new(ProcessRunner),
            Retention::default(),
        ).unwrap();
        core.shutdown().unwrap();

        // Hold a wake in a controlled receiver so its ownership is deterministic.
        let (send, receive) = mpsc::sync_channel(1);
        send.send(Arc::clone(&core.inner)).unwrap();
        let weak = Arc::downgrade(&core.inner);
        drop(core);
        drop(send);
        let lock = OpenOptions::new().read(true).write(true)
            .open(dir.path().join("core.lock")).unwrap();
        assert!(weak.upgrade().is_some());
        assert!(matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));

        // Processing the wake releases its last owner and therefore the store.
        Inner::start_dispatcher(receive).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => {
                    assert!(Instant::now() < deadline, "dispatcher retained the store");
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("could not lock the store: {error}"),
            }
        }
        assert!(weak.upgrade().is_none());
        lock.unlock().unwrap();
    }
}

pub use agent::*;
pub use backend::{BackendError, CopyBackend, IsolationCapabilities, WorkspaceBackend};
pub use command_session::{CommandSession, EventCursor, JobProgress, ProgressSubscription};
#[cfg(target_os = "linux")]
pub use linux::LinuxSandboxRunner;
#[cfg(target_os = "macos")]
pub use macos::MacosSeatbeltRunner;
pub use mcp::{McpServer, McpSnapshot};
pub use runner::{
    JobRecoveryContext, ProcessRunner, RunContext, RunOutcome, Runner, StopReason, StopToken,
};
pub use skills::{PinnedSkill, SkillSnapshot};
pub use types::*;
#[cfg(windows)]
pub use windows::WindowsAppContainerRunner;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use store::{State, Store};
use tokio::sync::watch;

/// How long accepted requests, observations and results can be retrieved.
#[derive(Clone, Copy, Debug)]
pub struct Retention {
    pub requests: Duration,
    pub versions: Duration,
    pub results: Duration,
}

impl Default for Retention {
    fn default() -> Self {
        let week = Duration::from_secs(7 * 24 * 60 * 60);
        Self {
            requests: week,
            versions: week,
            results: week,
        }
    }
}

/// A handle to the single core owning a management directory.
#[derive(Clone)]
pub struct ToryoCore {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    build_copies: build_copies::BuildCopies,
    #[cfg(any(unix, windows))]
    document_write_lock: Mutex<()>,
    document_snapshots: Mutex<documents::SnapshotCache>,
    runtime: Mutex<Runtime>,
    changed: Condvar,
    async_changed: watch::Sender<()>,
    dispatch_wake: mpsc::SyncSender<Arc<Inner>>,
    backend: Arc<dyn WorkspaceBackend>,
    runner: Arc<dyn Runner>,
    #[cfg(windows)]
    windows_tests: Option<windows::WindowsTests>,
    codex: CodexAdapter,
    claude: ClaudeAdapter,
    retention: Retention,
    boot_id: Option<String>,
}

struct Runtime {
    state: State,
    active: BTreeMap<JobId, StopToken>,
    integrating: BTreeMap<(WorkspaceId, String), StopToken>,
    integration_patch_misses: BTreeMap<JobId, CommitId>,
    active_pushes: std::collections::BTreeSet<(ActorId, RequestId)>,
    agent_mcp: BTreeMap<JobId, AgentMcpConnection>,
    agent_models: AgentModels,
    resuming_conversations: BTreeMap<JobId, (AgentAdapter, String)>,
    storage_fault: bool,
    shutting_down: bool,
}

impl ToryoCore {
    /// Start the portable backend with the platform's default runner.
    #[cfg(windows)]
    pub fn open(management: impl AsRef<Path>) -> Result<Self, Error> {
        Self::open_with_windows_test_runner(management, WindowsTestRunner::default())
    }

    /// Choose the runner for configured shared tests. Native command jobs use AppContainer.
    #[cfg(windows)]
    pub fn open_with_windows_test_runner(
        management: impl AsRef<Path>,
        test_runner: WindowsTestRunner,
    ) -> Result<Self, Error> {
        Self::with_runtime(
            management,
            Arc::new(CopyBackend),
            Arc::new(WindowsAppContainerRunner),
            Retention::default(),
            CodexAdapter::default(),
            ClaudeAdapter::default(),
            Some(windows::WindowsTests::new(test_runner)),
        )
    }

    /// Start the portable backend with the platform's default runner.
    #[cfg(not(windows))]
    pub fn open(management: impl AsRef<Path>) -> Result<Self, Error> {
        Self::with_components(
            management, Arc::new(CopyBackend), Self::native_runner(), Retention::default(),
        )
    }

    #[cfg(not(windows))]
    fn native_runner() -> Arc<dyn Runner> {
        #[cfg(target_os = "linux")]
        return Arc::new(LinuxSandboxRunner::default());
        #[cfg(target_os = "macos")]
        return Arc::new(MacosSeatbeltRunner::default());
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        return Arc::new(ProcessRunner);
    }

    /// Open the native runner for owner setup without resuming queued jobs.
    #[cfg(unix)]
    pub fn open_for_setup(management: impl AsRef<Path>) -> Result<Self, Error> {
        Self::with_runtime(
            management, Arc::new(CopyBackend), Self::native_runner(), Retention::default(),
            CodexAdapter::default(), ClaudeAdapter::default(), false,
        )
    }

    /// Install a workspace backend and runner supplied by the caller.
    /// The caller trusts these components to uphold their advertised guarantees.
    pub fn with_components(
        management: impl AsRef<Path>,
        backend: Arc<dyn WorkspaceBackend>,
        runner: Arc<dyn Runner>,
        retention: Retention,
    ) -> Result<Self, Error> {
        Self::with_codex_adapter(
            management,
            backend,
            runner,
            retention,
            CodexAdapter::default(),
        )
    }

    /// Supply the native Codex harness executable from trusted host configuration.
    pub fn with_codex_adapter(
        management: impl AsRef<Path>,
        backend: Arc<dyn WorkspaceBackend>,
        runner: Arc<dyn Runner>,
        retention: Retention,
        codex: CodexAdapter,
    ) -> Result<Self, Error> {
        Self::with_agent_adapters(management, backend, runner, retention, codex, ClaudeAdapter::default())
    }

    /// Supply both native harness executables from trusted host configuration.
    pub fn with_agent_adapters(
        management: impl AsRef<Path>,
        backend: Arc<dyn WorkspaceBackend>,
        runner: Arc<dyn Runner>,
        retention: Retention,
        codex: CodexAdapter,
        claude: ClaudeAdapter,
    ) -> Result<Self, Error> {
        Self::with_runtime(
            management,
            backend,
            runner,
            retention,
            codex,
            claude,
            #[cfg(windows)]
            None,
            #[cfg(unix)]
            true,
        )
    }

    fn with_runtime(
        management: impl AsRef<Path>,
        backend: Arc<dyn WorkspaceBackend>,
        runner: Arc<dyn Runner>,
        retention: Retention,
        codex: CodexAdapter,
        claude: ClaudeAdapter,
        #[cfg(windows)] windows_tests: Option<windows::WindowsTests>,
        #[cfg(unix)] resume_jobs: bool,
    ) -> Result<Self, Error> {
        let (store, mut state) = Store::open(management.as_ref())?;
        let build_copies = build_copies::BuildCopies::open(&store.root)?;
        state.record_job_progress();
        let boot_id = interrupted::boot_id();
        if jobs::recover(
            &mut state,
            &store,
            backend.as_ref(),
            runner.as_ref(),
            retention,
            boot_id.as_deref(),
        ) {
            state.record_job_progress();
            store.save(&state)?;
        }
        let (dispatch_wake, wakeups) = mpsc::sync_channel(1);
        let inner = Arc::new(Inner {
            store,
            build_copies,
            #[cfg(any(unix, windows))]
            document_write_lock: Mutex::new(()),
            document_snapshots: Mutex::default(),
            runtime: Mutex::new(Runtime {
                state,
                active: BTreeMap::new(),
                integrating: BTreeMap::new(),
                integration_patch_misses: BTreeMap::new(),
                active_pushes: std::collections::BTreeSet::new(),
                agent_mcp: BTreeMap::new(),
                agent_models: AgentModels::default(),
                resuming_conversations: BTreeMap::new(),
                storage_fault: false,
                shutting_down: false,
            }),
            changed: Condvar::new(),
            async_changed: watch::Sender::new(()),
            dispatch_wake,
            backend,
            runner,
            #[cfg(windows)]
            windows_tests,
            codex,
            claude,
            retention,
            boot_id,
        });
        let core = Self { inner };
        #[cfg(unix)]
        if !resume_jobs {
            return Ok(core);
        }
        Inner::start_dispatcher(wakeups)?;
        Inner::start_copy_maintenance(&core.inner)?;
        let waiting = {
            let runtime = core.inner.lock()?;
            runtime.state.workspaces.values().filter(|entry| {
                entry.per_request && entry.workspace.state == WorkspaceState::Closed
                    && runtime.state.jobs.values().any(|job| {
                        job.job.ws == entry.workspace.id && job.job.state == JobState::Queued
                            && job.agent.as_ref().is_none_or(|agent| agent.directory_job.is_none())
                    })
            }).map(|entry| (entry.owner.clone(), entry.workspace.id.clone())).collect::<Vec<_>>()
        };
        for (owner, workspace) in waiting {
            // If the path or its approved execution policy changed, leave the job held.
            let _ = core.reopen_directory(&owner, &workspace);
        }
        Ok(core)
    }

    /// Advisory only. The actual drain must still take the runtime lock again.
    pub fn idle_for_update(&self) -> Result<bool, Error> {
        let runtime = self.inner.lock()?;
        Ok(!runtime.storage_fault && !runtime.shutting_down && runtime.active.is_empty()
            && runtime.integrating.is_empty() && runtime.active_pushes.is_empty())
    }

    /// Unlike the distribution updater, an automatic Dev switch waits for
    /// queued jobs too. Do not let a new dispatch or push race the final vote.
    pub fn report_dev_idle(&self, probe: &Path) {
        use fuzukue_server_protocol::enrollment::dev;
        let Ok(runtime) = self.inner.lock() else { return };
        let job = runtime.active.keys().next()
            .or_else(|| runtime.state.jobs.values().find(|entry| !entry.job.state.is_terminal())
                .map(|entry| &entry.job.id))
            .or_else(|| runtime.state.queue.values().find(|item|
                matches!(item.status, QueueStatus::Pending | QueueStatus::Repairing))
                .map(|item| &item.job));
        if let Some(id) = job {
            dev::report_waiting(probe, &id.0);
        } else if !runtime.integrating.is_empty() {
            if let Some(item) = runtime.state.integrations.values().find(|item|
                item.report.state == IntegrationState::Pending)
            {
                dev::report_waiting(probe, &item.job.0);
            }
        } else if !runtime.storage_fault && !runtime.shutting_down && runtime.active_pushes.is_empty()
        {
            dev::report_idle(probe);
        }
    }

    /// Stop dispatching once active jobs, integrations and pushes have finished.
    /// Queued commands remain durable for the next launch.
    pub fn shutdown_if_idle(&self) -> Result<bool, Error> {
        let mut runtime = self.inner.lock()?;
        if !(runtime.active.is_empty() && runtime.integrating.is_empty() && runtime.active_pushes.is_empty()) {
            return Ok(false);
        }
        runtime.shutting_down = true;
        Ok(true)
    }

    /// Stop accepting and dispatching commands, and wait for active jobs to stop
    /// and commit their results. Queued jobs remain durable for reopening the
    /// workspace after a restart.
    pub fn shutdown(&self) -> Result<(), Error> {
        let mut runtime = self.inner.runtime.lock().map_err(|_| Error::Unavailable)?;
        runtime.shutting_down = true;
        for stop in runtime.active.values().chain(runtime.integrating.values()) {
            stop.request(StopReason::Close);
        }
        while !(runtime.active.is_empty() && runtime.integrating.is_empty()) && !runtime.storage_fault {
            runtime = self
                .inner
                .changed
                .wait(runtime)
                .map_err(|_| Error::Unavailable)?;
        }
        if runtime.storage_fault {
            return Err(Error::Unavailable);
        }
        Ok(())
    }

    /// Return the configured capabilities. Use `workspace_execution` for a launch
    /// policy and `JobResult::execution` for controls the supervisor recorded.
    pub fn isolation_capabilities(&self) -> IsolationCapabilities {
        self.inner.isolation()
    }

    /// Look up an accepted request belonging to the authenticated actor.
    pub fn get_request(
        &self,
        actor: &ActorId,
        request: &RequestId,
    ) -> Result<RequestRecord, Error> {
        let runtime = self.inner.lock()?;
        Ok(runtime.state.request(actor, request, now())?.record.clone())
    }
}

impl Inner {
    fn lock(&self) -> Result<MutexGuard<'_, Runtime>, Error> {
        let runtime = self.runtime.lock().map_err(|_| Error::Unavailable)?;
        if runtime.storage_fault {
            return Err(Error::Unavailable);
        }
        Ok(runtime)
    }

    fn commit(&self, runtime: &mut Runtime, mut state: State) -> Result<(), Error> {
        state.record_job_progress();
        self.store.save(&state)?;
        runtime.state = state;
        self.notify_changed();
        Ok(())
    }

    fn notify_changed(&self) {
        self.changed.notify_all();
        self.async_changed.send_replace(());
    }

    fn commit_or_fault(&self, runtime: &mut Runtime, state: State) -> bool {
        if self.commit(runtime, state).is_ok() {
            return true;
        }
        runtime.storage_fault = true;
        self.notify_changed();
        false
    }

    fn isolation(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            separate_working_tree: self.backend.separate_working_tree(),
            ..self.runner.isolation()
        }
    }
}

fn now() -> Time {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    Time(u64::try_from(millis).unwrap_or(u64::MAX))
}

fn expires(retention: Duration) -> Time {
    Time(
        now()
            .0
            .saturating_add(u64::try_from(retention.as_millis()).unwrap_or(u64::MAX)),
    )
}
