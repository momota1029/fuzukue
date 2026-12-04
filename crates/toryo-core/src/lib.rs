//! In-process Toryo workspace and command management.
//!
//! Commands use pinned Git working-tree inputs. Linux requires a working sandbox.
//! Windows and macOS require explicit workspace approval when the selected runner
//! offers weaker isolation.

mod backend;
mod command_session;
mod git;
mod jobs;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod local;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(any(target_os = "macos", all(test, target_os = "linux")))]
#[path = "macos/cleanup.rs"]
mod macos_cleanup;
mod paths;
mod policy;
mod runner;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod startup_probe;
mod store;
mod types;
#[cfg(windows)]
mod windows;
mod workspaces;

#[cfg(test)]
mod observation_tests;

pub use backend::{BackendError, CopyBackend, IsolationCapabilities, WorkspaceBackend};
pub use command_session::{CommandSession, EventCursor, JobProgress, ProgressSubscription};
#[cfg(target_os = "linux")]
pub use linux::LinuxSandboxRunner;
#[cfg(target_os = "macos")]
pub use macos::MacosSeatbeltRunner;
pub use runner::{
    JobRecoveryContext, ProcessRunner, RunContext, RunOutcome, Runner, StopReason, StopToken,
};
pub use types::*;
#[cfg(windows)]
pub use windows::WindowsAppContainerRunner;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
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
    runtime: Mutex<Runtime>,
    changed: Condvar,
    async_changed: watch::Sender<()>,
    backend: Arc<dyn WorkspaceBackend>,
    runner: Arc<dyn Runner>,
    retention: Retention,
}

struct Runtime {
    state: State,
    active: BTreeMap<JobId, StopToken>,
    storage_fault: bool,
}

impl ToryoCore {
    /// Start the portable backend with the platform's default runner.
    pub fn open(management: impl AsRef<Path>) -> Result<Self, Error> {
        #[cfg(target_os = "linux")]
        let runner = Arc::new(LinuxSandboxRunner::default());
        #[cfg(windows)]
        let runner = Arc::new(WindowsAppContainerRunner);
        #[cfg(target_os = "macos")]
        let runner = Arc::new(MacosSeatbeltRunner::default());
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let runner = Arc::new(ProcessRunner);
        Self::with_components(
            management,
            Arc::new(CopyBackend),
            runner,
            Retention::default(),
        )
    }

    /// Install a workspace backend and runner supplied by the embedding application.
    /// The caller trusts these components to uphold their advertised guarantees.
    pub fn with_components(
        management: impl AsRef<Path>,
        backend: Arc<dyn WorkspaceBackend>,
        runner: Arc<dyn Runner>,
        retention: Retention,
    ) -> Result<Self, Error> {
        let (store, mut state) = Store::open(management.as_ref())?;
        state.record_job_progress();
        if jobs::recover(
            &mut state,
            &store,
            backend.as_ref(),
            runner.as_ref(),
            retention,
        ) {
            state.record_job_progress();
            store.save(&state)?;
        }
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                runtime: Mutex::new(Runtime {
                    state,
                    active: BTreeMap::new(),
                    storage_fault: false,
                }),
                changed: Condvar::new(),
                async_changed: watch::Sender::new(()),
                backend,
                runner,
                retention,
            }),
        })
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
