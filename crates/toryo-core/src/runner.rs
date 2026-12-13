#[cfg(unix)]
use crate::ControlStatus;
use crate::{
    BackendError, Command, ControlReport, IsolationCapabilities, Job, JobId, Mode, Version,
    Workspace,
};
#[cfg(unix)]
use std::fs::{self, File};
#[cfg(unix)]
use std::io;
use std::path::Path;
#[cfg(unix)]
use std::process::{Child, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
#[cfg(unix)]
use std::time::{Duration, Instant};

pub(crate) const WINDOWS_APPCONTAINER_RUNNER: &str = "windows-appcontainer-job";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum StopReason {
    Cancel = 1,
    Close = 2,
}

/// Job stop requests are visible to a runner before startup and during execution.
#[derive(Clone, Debug, Default)]
pub struct StopToken(Arc<AtomicU8>);

impl StopToken {
    pub fn reason(&self) -> Option<StopReason> {
        match self.0.load(Ordering::Acquire) {
            1 => Some(StopReason::Cancel),
            2 => Some(StopReason::Close),
            _ => None,
        }
    }

    pub(crate) fn request(&self, reason: StopReason) {
        let _ = self
            .0
            .compare_exchange(0, reason as u8, Ordering::AcqRel, Ordering::Acquire);
    }
}

/// The fixed input and private paths assigned to a single command execution.
pub struct RunContext<'a> {
    pub job: &'a JobId,
    pub input: &'a Version,
    pub command: &'a Command,
    /// Validated, immutable selection pinned when this job was accepted.
    pub skills: &'a crate::SkillSnapshot,
    /// Explicit per-job MCP selection; adapters must enforce their own isolation.
    pub mcp: &'a crate::McpSnapshot,
    /// The workspace explicitly opted in and approved the selected launch policy.
    pub allow_network: bool,
    /// The approved policy explicitly requests IP loopback access.
    pub allow_local_connections: bool,
    pub working_tree: &'a Path,
    pub cwd: &'a Path,
    pub scratch: &'a Path,
    /// Recovery instructions for this job and the host paths it can inspect.
    pub interruption: Option<(&'a str, &'a [std::path::PathBuf])>,
    pub stdout: &'a Path,
    pub stderr: &'a Path,
    pub stop: &'a StopToken,
}

#[cfg(unix)]
impl RunContext<'_> {
    pub(crate) fn command_timeout(&self) -> Duration {
        Duration::from_millis(self.command.timeout)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunOutcome {
    Exit(i32),
    TimedOut,
    Stopped { started: bool },
    StartFailed,
    SandboxUnavailable { os_error: Option<i32> },
    Unknown { started: bool },
}

/// Persisted identity and private paths for reconciling a quarantined job at startup.
pub struct JobRecoveryContext<'a> {
    pub workspace: &'a Workspace,
    pub job: &'a Job,
    pub command: &'a Command,
    pub working_tree: &'a Path,
    pub scratch: &'a Path,
}

/// Runs one job and returns only after its processes are stopped or their status is unknown.
/// The runner is responsible for timeout, stop handling, and the isolation it advertises.
/// When an outcome indicates the command started, the runner's launch controls took effect.
pub trait Runner: Send + Sync + 'static {
    fn name(&self) -> &'static str;

    fn isolation(&self) -> IsolationCapabilities;

    /// Additional controls and limits specific to the selected mode.
    fn controls(&self, _mode: Mode) -> Vec<ControlReport> {
        Vec::new()
    }

    /// Controls and disclosures when the workspace explicitly requests general network access.
    /// Returning `None` rejects that workspace setting for this runner.
    fn controls_with_network(&self, _mode: Mode) -> Option<Vec<ControlReport>> {
        None
    }

    /// Controls and disclosures when loopback access is explicitly requested,
    /// optionally together with full network access. Returning `None` rejects the request.
    fn controls_with_local_connections(
        &self,
        _mode: Mode,
        _allow_network: bool,
    ) -> Option<Vec<ControlReport>> {
        None
    }

    /// An unmet host prerequisite that prevents this runner from starting.
    fn unavailable(&self) -> Option<String> {
        None
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome;

    fn run_shared(&self, context: RunContext<'_>, _cache: &Path) -> RunOutcome {
        self.run(context)
    }

    fn run_cached(&self, context: RunContext<'_>, output: &Path, _target: &Path) -> RunOutcome {
        self.run_shared(context, output)
    }

    /// Run the owner's configured test on a private copy of the job's files.
    fn run_configured_test(
        &self,
        context: RunContext<'_>,
        output: &Path,
        target: &Path,
    ) -> RunOutcome {
        self.run_cached(context, output, target)
    }

    /// Return the time measured by the command deadline clock when available.
    /// Sandbox setup and termination are outside that interval.
    fn run_configured_test_timed(
        &self,
        context: RunContext<'_>,
        output: &Path,
        target: &Path,
    ) -> (RunOutcome, Option<std::time::Duration>) {
        (self.run_configured_test(context, output, target), None)
    }

    fn run_worker(&self, context: RunContext<'_>, _target: &Path) -> RunOutcome {
        self.run(context)
    }

    /// Idempotently confirm that this job and all descendants have stopped.
    /// The core calls the original runner by name when termination is uncertain.
    /// Success permits backend cleanup and leaves the job's recorded result intact.
    fn recover_job(&self, _context: &JobRecoveryContext<'_>) -> Result<(), BackendError> {
        Err(BackendError::RecoveryRequired)
    }
}

/// Local Unix execution for trusted callers. It uses a minimal environment and a
/// separate process group. Host filesystem and network access remain available.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessRunner;

impl Runner for ProcessRunner {
    fn name(&self) -> &'static str {
        "portable-process"
    }

    fn isolation(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            process_group_termination: cfg!(unix),
            ..IsolationCapabilities::default()
        }
    }

    #[cfg(unix)]
    fn controls(&self, _mode: Mode) -> Vec<ControlReport> {
        vec![ControlReport {
            control: "environment allowlist".into(),
            status: ControlStatus::Applied,
            reason: "Inherits only PATH and sets private home and temporary paths.".into(),
        }]
    }

    #[cfg(windows)]
    fn run(&self, _context: RunContext<'_>) -> RunOutcome {
        RunOutcome::SandboxUnavailable { os_error: None }
    }

    #[cfg(unix)]
    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        self.execute(context, None, None)
    }

    #[cfg(unix)]
    fn run_shared(&self, context: RunContext<'_>, cache: &Path) -> RunOutcome {
        self.execute(context, Some(cache), None)
    }

    #[cfg(unix)]
    fn run_cached(&self, context: RunContext<'_>, output: &Path, target: &Path) -> RunOutcome {
        self.execute(context, Some(output), Some(target))
    }
    #[cfg(unix)]
    fn run_worker(&self, context: RunContext<'_>, target: &Path) -> RunOutcome {
        self.execute(context, None, Some(target))
    }

}

#[cfg(unix)]
impl ProcessRunner {
    fn execute(&self, context: RunContext<'_>, output: Option<&Path>, target: Option<&Path>) -> RunOutcome {
        if context.stop.reason().is_some() {
            return RunOutcome::Stopped { started: false };
        }

        if let Some(output) = output.filter(|_| context.command.mode == crate::Mode::Writable) {
            let Ok(cwd) = context.cwd.strip_prefix(context.working_tree) else { return RunOutcome::StartFailed };
            if crate::build_copies::link_outputs(context.working_tree, cwd, output).is_err() {
                return RunOutcome::StartFailed;
            }
        }
        let Ok(mut child) = spawn(&context, output, target) else {
            return RunOutcome::StartFailed;
        };
        let (outcome, _) = wait(
            &mut child,
            context.stop,
            context.command_timeout(),
            stop_group_after_exit,
            stop_child,
        );
        outcome
    }
}

#[cfg(unix)]
pub(crate) fn wait(
    child: &mut Child,
    stop: &StopToken,
    timeout: Duration,
    confirm_exit: impl Fn(&Child) -> io::Result<()>,
    terminate: impl Fn(&mut Child) -> io::Result<()>,
) -> (RunOutcome, Duration) {
    let began = Instant::now();
    loop {
        let status = child.try_wait();
        let elapsed = began.elapsed();
        match status {
            Ok(Some(status)) => {
                let outcome = if confirm_exit(child).is_ok() {
                    RunOutcome::Exit(exit_code(status))
                } else {
                    let _ = terminate(child);
                    RunOutcome::Unknown { started: true }
                };
                return (outcome, elapsed);
            }
            Ok(None) => {}
            Err(_) => {
                let _ = terminate(child);
                return (RunOutcome::Unknown { started: true }, elapsed);
            }
        }

        if let Some(outcome) = stop_outcome(stop, elapsed, timeout) {
            if terminate(child).is_err() {
                return (RunOutcome::Unknown { started: true }, elapsed);
            }
            return (outcome, elapsed);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(unix)]
fn stop_outcome(stop: &StopToken, elapsed: Duration, timeout: Duration) -> Option<RunOutcome> {
    if stop.reason().is_some() {
        Some(RunOutcome::Stopped { started: true })
    } else {
        (elapsed >= timeout).then_some(RunOutcome::TimedOut)
    }
}

#[cfg(all(test, unix))]
#[test]
fn command_timeout_obeys_milliseconds_and_stop_takes_priority() {
    let limit = Duration::from_secs(600);
    let stop = StopToken::default();
    for millis in [600, 10_271, 19_441, 599_999] {
        assert_eq!(
            stop_outcome(&stop, Duration::from_millis(millis), limit),
            None
        );
    }
    for deadline in [Duration::from_millis(600), limit] {
        assert_eq!(
            stop_outcome(&stop, deadline, deadline),
            Some(RunOutcome::TimedOut)
        );
    }
    for reason in [StopReason::Cancel, StopReason::Close] {
        let stop = StopToken::default();
        stop.request(reason);
        for elapsed in [Duration::ZERO, limit] {
            assert_eq!(
                stop_outcome(&stop, elapsed, limit),
                Some(RunOutcome::Stopped { started: true })
            );
        }
    }
}

#[cfg(unix)]
fn spawn(context: &RunContext<'_>, output: Option<&Path>, target: Option<&Path>) -> io::Result<Child> {
    fs::create_dir(context.scratch)?;
    let stdout = File::create_new(context.stdout)?;
    let stderr = File::create_new(context.stderr)?;

    let mut command = std::process::Command::new(&context.command.argv[0]);
    command
        .args(&context.command.argv[1..])
        .current_dir(context.cwd)
        .env_clear()
        .env("HOME", context.scratch)
        .env("USERPROFILE", context.scratch)
        .env("TMPDIR", context.scratch)
        .env("TMP", context.scratch)
        .env("TEMP", context.scratch)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr);
    if let Some(target) = target {
        command.envs(crate::build_copies::build_env(target, &context.cwd.join(crate::build_copies::LATEX)));
    } else if let Some(output) = output {
        command.envs(crate::build_copies::build_env(&output.join("target"), &context.cwd.join(crate::build_copies::LATEX)));
    }
    if let Some((note, _)) = context.interruption {
        command.env(crate::interrupted::ENV, note);
    }
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    use std::os::unix::process::CommandExt;
    command.process_group(0);
    command.spawn()
}

#[cfg(unix)]
pub(crate) fn stop_child(child: &mut Child) -> io::Result<()> {
    signal_group(child)?;
    child.wait()?;
    Ok(())
}

#[cfg(unix)]
fn stop_group_after_exit(child: &Child) -> io::Result<()> {
    signal_group(child)
}

#[cfg(unix)]
fn signal_group(child: &Child) -> io::Result<()> {
    // The child creates a group using its own PID. Never use persisted PIDs for signaling.
    let group = -(child.id() as libc::pid_t);
    if unsafe { libc::kill(group, libc::SIGKILL) } == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        return Ok(());
    }
    Err(error)
}

#[cfg(unix)]
pub(crate) fn exit_code(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .unwrap_or_else(|| -status.signal().unwrap_or(1))
}
