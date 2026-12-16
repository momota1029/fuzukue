use crate::macos_cleanup::{self as cleanup, GroupMembers, ProcessGroup, POLL_INTERVAL};
use crate::startup_probe::StartupTrace;
use crate::{RunOutcome, StopToken};
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::{ffi::OsStrExt, net::UnixStream};
use std::path::Path;
use std::time::{Duration, Instant};

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
pub(super) const SANDBOX_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

// The trusted shell runs only after sandbox-exec has installed the profile. Wait
// for the parent to accept readiness, then close the socket before the job exec.
const READY: &str = "printf R >&0 && IFS= read -r ready && [ \"$ready\" = go ] || exit 125; ";
const EXEC: &str = "exec </dev/null || exit 125; exec -- \"$@\"";

pub(super) struct Launch<'a> {
    pub(super) argv: &'a [String],
    pub(super) cwd: &'a Path,
    pub(super) scratch: &'a Path,
    pub(super) output: [&'a File; 2],
    pub(super) stop: &'a StopToken,
    pub(super) timeout: Duration,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Start {
    Handshake,
    #[cfg(test)]
    Direct,
    #[cfg(test)]
    Shell,
}

pub(super) fn run(
    args: Vec<OsString>,
    start: Start,
    launch: Launch<'_>,
    trace: &mut StartupTrace,
) -> io::Result<RunOutcome> {
    run_with_env(args, start, &[], launch, trace)
}

pub(super) fn run_with_env(
    mut args: Vec<OsString>,
    start: Start,
    environment: &[(&str, OsString)],
    launch: Launch<'_>,
    trace: &mut StartupTrace,
) -> io::Result<RunOutcome> {
    let Launch {
        argv,
        cwd,
        scratch,
        output: [stdout, stderr],
        stop,
        timeout,
    } = launch;
    if stop.reason().is_some() {
        return Ok(RunOutcome::Stopped { started: false });
    }
    trace.stage = Some("launcher setup");
    args.insert(0, SANDBOX_EXEC.into());
    let script = match start {
        Start::Handshake => Some(format!("{READY}{EXEC}")),
        #[cfg(test)]
        Start::Direct => None,
        #[cfg(test)]
        Start::Shell => Some(EXEC.into()),
    };
    if let Some(script) = &script {
        args.extend(["/bin/sh", "-c", script, "toryo-seatbelt"].map(OsString::from));
    }
    args.extend(argv.iter().map(OsString::from));
    let mut env = vec![OsString::from(format!("PATH={SANDBOX_PATH}"))];
    for key in ["HOME=", "TMPDIR=", "TMP=", "TEMP="] {
        let mut entry = OsString::from(key);
        entry.push(scratch);
        env.push(entry);
    }

    for (key, value) in environment {
        let mut entry = OsString::from(format!("{key}="));
        entry.push(value);
        env.push(entry);
    }

    let (mut gate, child_gate) = UnixStream::pair()?;
    gate.set_nonblocking(true)?;
    trace.stage = Some("launcher spawn");
    let pid = match spawn(
        &args,
        &env,
        cwd,
        [&child_gate as &dyn AsRawFd, stdout, stderr],
    ) {
        Ok(pid) => pid,
        Err(error) => {
            trace.errno = error.raw_os_error();
            return Ok(unavailable(trace.errno));
        }
    };
    drop(child_gate);
    Ok(match start {
        Start::Handshake => wait_for_start(pid, &mut gate, stop, timeout, trace),
        #[cfg(test)]
        Start::Direct | Start::Shell => {
            trace.stage = Some("payload without handshake");
            wait_for_job(pid, stop, timeout, trace)
        }
    })
}

fn wait_for_start(
    pid: libc::pid_t,
    gate: &mut UnixStream,
    stop: &StopToken,
    timeout: Duration,
    trace: &mut StartupTrace,
) -> RunOutcome {
    trace.stage = Some("wait for shell readiness");
    let began = Instant::now();
    loop {
        if stop.reason().is_some() {
            return finish(pid, false, RunOutcome::Stopped { started: false }, trace);
        }
        let mut ready = [0];
        match gate.read(&mut ready) {
            Ok(1) if ready[0] == b'R' => {
                if stop.reason().is_some() {
                    return finish(pid, false, RunOutcome::Stopped { started: false }, trace);
                }
                if let Err(error) = gate.write_all(b"go\n") {
                    // Keep the public failure code unchanged for a failed release.
                    trace.errno = error.raw_os_error();
                    return fail_start(pid, trace, "release shell", None);
                }
                trace.stage = Some("payload after shell readiness");
                return wait_for_job(pid, stop, timeout, trace);
            }
            Ok(0) => return fail_start(pid, trace, "shell closed readiness socket", None),
            Ok(_) => return fail_start(pid, trace, "unexpected shell readiness byte", None),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => {
                let errno = error.raw_os_error();
                trace.errno = errno;
                return fail_start(pid, trace, "read shell readiness", errno);
            }
        }
        if began.elapsed() >= HANDSHAKE_TIMEOUT {
            return fail_start(pid, trace, "shell readiness timeout", None);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn fail_start(
    pid: libc::pid_t,
    trace: &mut StartupTrace,
    stage: &'static str,
    os_error: Option<i32>,
) -> RunOutcome {
    trace.stage = Some(stage);
    finish(pid, false, unavailable(os_error), trace)
}

fn wait_for_job(
    pid: libc::pid_t,
    stop: &StopToken,
    timeout: Duration,
    trace: &mut StartupTrace,
) -> RunOutcome {
    cleanup::wait_for_job(&mut ChildGroup(pid), stop, timeout, trace)
}

fn finish(
    pid: libc::pid_t,
    started: bool,
    outcome: RunOutcome,
    trace: &mut StartupTrace,
) -> RunOutcome {
    cleanup::finish(&mut ChildGroup(pid), started, outcome, trace)
}

struct ChildGroup(libc::pid_t);

/// Tokio owns the direct child. Observe its exit without taking over reaping.
pub(crate) async fn stop_agent_group(
    child: &mut tokio::process::Child,
    name: &str,
) -> Result<(), String> {
    use tokio::time::{sleep, timeout};

    let Some(pid) = child.id() else { return Ok(()) };
    let mut group = ChildGroup(pid as libc::pid_t);
    // waitid(WNOWAIT) reserves the PID until our last possible signal.
    // Darwin returns EPERM for a group containing only a zombie.
    let done = group.poll_leader()
        .map_err(|e| format!("could not observe {name} leader: {e}"))?.is_some();
    if !done || !matches!(group.group_members(), GroupMembers::LeaderOnly) {
        if let Err(error) = group.signal_group() {
            // A just-interrupted process can stop accepting signals before
            // Darwin reports its exit to waitid. Give it a bounded window to
            // become observable without signalling again or releasing its PID.
            if !matches!(error.raw_os_error(), Some(libc::ESRCH | libc::EPERM)) {
                return Err(format!("could not stop {name} process group: {error}"));
            }
            let exited = timeout(Duration::from_millis(100), async {
                while group.poll_leader()?.is_none() {
                    sleep(POLL_INTERVAL).await;
                }
                Ok::<_, io::Error>(())
            }).await;
            if !matches!(exited, Ok(Ok(()))) {
                return Err(format!("could not stop {name} process group: {error}"));
            }
        }
    }
    timeout(Duration::from_secs(3), child.wait())
        .await
        .map_err(|_| format!("{name} did not stop"))?
        .map_err(|e| format!("could not reap {name}: {e}"))?;
    // No signals after reaping. libproc snapshots can miss a new child.
    timeout(Duration::from_secs(3), async {
        while !group.group_is_empty()
            .map_err(|e| format!("could not verify {name} process group: {e}"))?
        {
            sleep(POLL_INTERVAL).await;
        }
        Ok(())
    }).await.map_err(|_| format!("{name} process group still has descendants"))?
}

impl ProcessGroup for ChildGroup {
    fn poll_leader(&mut self) -> io::Result<Option<i32>> {
        let info = retry_interrupted(|| {
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            if unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.0 as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            } == 0
            {
                Ok(info)
            } else {
                Err(io::Error::last_os_error())
            }
        })?;
        match unsafe { info.si_pid() } {
            0 => Ok(None),
            pid if pid == self.0 => {
                let status = unsafe { info.si_status() };
                match info.si_code {
                    libc::CLD_EXITED => Ok(Some(status)),
                    libc::CLD_KILLED | libc::CLD_DUMPED => Ok(Some(-status)),
                    _ => Err(io::ErrorKind::InvalidData.into()),
                }
            }
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    fn signal_group(&mut self) -> io::Result<()> {
        signal(-self.0)
    }

    fn signal_leader(&mut self) -> io::Result<()> {
        signal(self.0)
    }

    fn group_members(&mut self) -> GroupMembers {
        let mut members = [0; 2];
        let count = unsafe {
            libc::proc_listpgrppids(
                self.0,
                members.as_mut_ptr().cast(),
                std::mem::size_of_val(&members) as libc::c_int,
            )
        };
        match count {
            1 if members[0] == self.0 => GroupMembers::LeaderOnly,
            1 | 2 => GroupMembers::OtherMembers,
            _ => GroupMembers::Unverified,
        }
    }

    fn reap_leader(&mut self) -> io::Result<i32> {
        retry_interrupted(|| {
            let mut status = 0;
            let waited = unsafe { libc::waitpid(self.0, &mut status, libc::WNOHANG) };
            if waited == self.0 {
                let code = if libc::WIFEXITED(status) {
                    libc::WEXITSTATUS(status)
                } else {
                    -libc::WTERMSIG(status)
                };
                Ok(code)
            } else if waited == 0 {
                Err(io::ErrorKind::WouldBlock.into())
            } else {
                Err(io::Error::last_os_error())
            }
        })
    }

    fn group_is_empty(&mut self) -> io::Result<bool> {
        // XNU's getpriority(PRIO_PGRP) walks the locked kernel group list,
        // including new children that proc_listpgrppids cannot yet see.
        // ESRCH reports that the query found no members. A pending join can
        // hold a reference to the group across the empty interval and add a
        // member after the probe.
        // Clear errno because -1 is also a valid nice value.
        let priority = unsafe {
            *libc::__error() = 0;
            libc::getpriority(libc::PRIO_PGRP, self.0 as libc::id_t)
        };
        if priority != -1 {
            return Ok(false);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            None | Some(0) => Ok(false),
            Some(libc::ESRCH) => Ok(true),
            _ => Err(error),
        }
    }
}

fn retry_interrupted<T>(mut call: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match call() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

fn signal(target: libc::pid_t) -> io::Result<()> {
    if unsafe { libc::kill(target, libc::SIGKILL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
fn unavailable(os_error: Option<i32>) -> RunOutcome {
    RunOutcome::SandboxUnavailable { os_error }
}

fn spawn(
    args: &[OsString],
    env: &[OsString],
    cwd: &Path,
    streams: [&dyn AsRawFd; 3],
) -> io::Result<libc::pid_t> {
    fn strings(values: &[OsString]) -> io::Result<Vec<CString>> {
        values.iter().map(|value| c_string(value)).collect()
    }
    fn pointers(values: &[CString]) -> Vec<*mut libc::c_char> {
        values
            .iter()
            .map(|value| value.as_ptr().cast_mut())
            .chain(std::iter::once(std::ptr::null_mut()))
            .collect()
    }

    let args = strings(args)?;
    let env = strings(env)?;
    let cwd = c_string(cwd.as_os_str())?;
    let args_ptrs = pointers(&args);
    let env_ptrs = pointers(&env);

    // Auto-reaping would release the leader's PID as soon as it exits.
    unsafe {
        let mut action = MaybeUninit::<libc::sigaction>::uninit();
        if libc::sigaction(libc::SIGCHLD, std::ptr::null(), action.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let action = action.assume_init();
        if action.sa_sigaction == libc::SIG_IGN || action.sa_flags & libc::SA_NOCLDWAIT != 0 {
            return Err(io::Error::from_raw_os_error(libc::ECHILD));
        }
    }

    // The Darwin spawn flag closes all descriptors except explicitly mapped
    // ones, even if the embedding process opened them without CLOEXEC.
    // Spawn attributes and actions own their libc allocations until destroyed.
    unsafe {
        let mut attrs = MaybeUninit::uninit();
        check(libc::posix_spawnattr_init(attrs.as_mut_ptr()))?;
        let mut attrs = attrs.assume_init();
        let result = (|| {
            check(libc::posix_spawnattr_setflags(
                &mut attrs,
                (libc::POSIX_SPAWN_CLOEXEC_DEFAULT
                    | libc::POSIX_SPAWN_SETPGROUP
                    | libc::POSIX_SPAWN_SETSIGDEF
                    | libc::POSIX_SPAWN_SETSIGMASK) as libc::c_short,
            ))?;
            check(libc::posix_spawnattr_setpgroup(&mut attrs, 0))?;
            let mut signals = std::mem::zeroed();
            libc::sigemptyset(&mut signals);
            check(libc::posix_spawnattr_setsigmask(&mut attrs, &signals))?;
            libc::sigaddset(&mut signals, libc::SIGPIPE);
            check(libc::posix_spawnattr_setsigdefault(&mut attrs, &signals))?;

            let mut actions = MaybeUninit::uninit();
            check(libc::posix_spawn_file_actions_init(actions.as_mut_ptr()))?;
            let mut actions = actions.assume_init();
            let result = (|| {
                check(libc::posix_spawn_file_actions_addchdir_np(
                    &mut actions,
                    cwd.as_ptr(),
                ))?;
                for (fd, stream) in streams.into_iter().enumerate() {
                    check(libc::posix_spawn_file_actions_adddup2(
                        &mut actions,
                        stream.as_raw_fd(),
                        fd as libc::c_int,
                    ))?;
                }
                let mut pid = 0;
                check(libc::posix_spawn(
                    &mut pid,
                    args[0].as_ptr(),
                    &actions,
                    &attrs,
                    args_ptrs.as_ptr(),
                    env_ptrs.as_ptr(),
                ))?;
                Ok(pid)
            })();
            libc::posix_spawn_file_actions_destroy(&mut actions);
            result
        })();
        libc::posix_spawnattr_destroy(&mut attrs);
        result
    }
}

fn c_string(value: &OsStr) -> io::Result<CString> {
    CString::new(value.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
}

fn check(code: libc::c_int) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Command, CopyBackend, Error, IsolationCapabilities, JobEnd, Mode, Placement, Retention,
        RunContext, Runner, SavedOutput, SlotState, ToryoCore,
    };
    use std::sync::{mpsc, Arc};

    // Force the first signal to fail and optionally hide the child from libproc.
    struct FailFirstGroupSignal {
        child: ChildGroup,
        first_signal: bool,
        saw_other_member: bool,
        hide_member: bool,
        kernel_saw_member: bool,
    }

    impl ProcessGroup for FailFirstGroupSignal {
        fn poll_leader(&mut self) -> io::Result<Option<i32>> {
            self.child.poll_leader()
        }

        fn signal_group(&mut self) -> io::Result<()> {
            if std::mem::take(&mut self.first_signal) {
                Err(io::Error::from_raw_os_error(libc::EPERM))
            } else {
                self.child.signal_group()
            }
        }

        fn signal_leader(&mut self) -> io::Result<()> {
            self.child.signal_leader()
        }

        fn group_members(&mut self) -> GroupMembers {
            if self.hide_member {
                return GroupMembers::LeaderOnly;
            }
            let members = self.child.group_members();
            self.saw_other_member |= matches!(members, GroupMembers::OtherMembers);
            members
        }

        fn reap_leader(&mut self) -> io::Result<i32> {
            self.child.reap_leader()
        }

        fn group_is_empty(&mut self) -> io::Result<bool> {
            let empty = self.child.group_is_empty()?;
            self.kernel_saw_member |= !empty;
            Ok(empty)
        }

        fn pause(&mut self, began: Instant, timeout: Duration) -> bool {
            if self.hide_member && self.kernel_saw_member {
                return false;
            }
            self.child.pause(began, timeout)
        }
    }

    fn start_group(script: &str) -> (ChildGroup, UnixStream) {
        let null = File::options()
            .read(true)
            .write(true)
            .open("/dev/null")
            .unwrap();
        let (mut ready, child_ready) = UnixStream::pair().unwrap();
        ready.set_read_timeout(Some(HANDSHAKE_TIMEOUT)).unwrap();
        let pid = spawn(
            &["/bin/sh", "-c", script].map(OsString::from),
            &[],
            Path::new("/"),
            [&child_ready, &null, &null],
        )
        .unwrap();
        drop(child_ready);
        let mut byte = [0];
        ready.read_exact(&mut byte).unwrap();
        assert_eq!(byte, [b'R']);
        (ChildGroup(pid), ready)
    }

    #[test]
    fn cleanup_regression_native_group_cancel_and_timeout() {
        for cancel in [true, false] {
            let (child, _ready) = start_group("/bin/sleep 20 & printf R >&0; wait");
            let mut process = FailFirstGroupSignal {
                child,
                first_signal: true,
                saw_other_member: false,
                hide_member: false,
                kernel_saw_member: false,
            };
            let stop = StopToken::default();
            let expected = if cancel {
                stop.request(crate::StopReason::Cancel);
                RunOutcome::Stopped { started: true }
            } else {
                RunOutcome::TimedOut
            };
            let mut trace = StartupTrace::default();
            let outcome = cleanup::wait_for_job(&mut process, &stop, Duration::ZERO, &mut trace);
            assert_eq!(
                outcome, expected,
                "stage={:?}, status={:?}, errno={:?}, cleanup_group_errno={:?}",
                trace.stage, trace.status, trace.errno, trace.cleanup_group_errno
            );
            assert!(process.saw_other_member);
            assert_eq!(trace.cleanup_group_errno, Some(libc::EPERM));
            assert_eq!(trace.status, Some(-libc::SIGKILL));
            assert_eq!(
                process.child.poll_leader().unwrap_err().raw_os_error(),
                Some(libc::ECHILD)
            );
        }
    }

    struct DelayedMemberRunner(mpsc::Sender<mpsc::Sender<()>>);

    impl Runner for DelayedMemberRunner {
        fn name(&self) -> &'static str {
            "test-delayed-group-member"
        }

        fn isolation(&self) -> IsolationCapabilities {
            IsolationCapabilities {
                filesystem_isolation: true,
                read_only_enforcement: true,
                credential_isolation: true,
                network_isolation: true,
                process_tree_isolation: true,
                ..IsolationCapabilities::default()
            }
        }

        fn run(&self, context: RunContext<'_>) -> RunOutcome {
            // Keep the real group member alive until the parent closes the socket.
            let (child, _ready) = start_group("exec 3<&0; /bin/cat <&3 & printf R >&0; wait");
            let mut process = FailFirstGroupSignal {
                child,
                first_signal: true,
                saw_other_member: false,
                hide_member: true,
                kernel_saw_member: false,
            };
            let (release, proceed) = mpsc::channel();
            self.0.send(release).unwrap();
            proceed.recv_timeout(HANDSHAKE_TIMEOUT).unwrap();

            let mut trace = StartupTrace::default();
            let outcome =
                cleanup::wait_for_job(&mut process, context.stop, Duration::ZERO, &mut trace);
            assert!(process.kernel_saw_member);
            assert_eq!(trace.cleanup_group_errno, Some(libc::EPERM));
            outcome
        }
    }

    #[test]
    fn cleanup_regression_native_delayed_member_quarantines_slot() {
        for cancel in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("repo");
            std::fs::create_dir(&root).unwrap();
            assert!(std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(&root)
                .status()
                .unwrap()
                .success());
            std::fs::write(root.join("input.txt"), "fixture").unwrap();

            let (ready, running) = mpsc::channel();
            let core = ToryoCore::with_components(
                dir.path().join("management"),
                Arc::new(CopyBackend),
                Arc::new(DelayedMemberRunner(ready)),
                Retention::default(),
            )
            .unwrap();
            let owner = "owner".into();
            let ws = core
                .register_workspace(&owner, &"register".into(), &root, Default::default())
                .unwrap()
                .accepted
                .id;
            core.open_workspace(&owner, &"open".into(), &ws).unwrap();
            let input = core.observe_workspace(&owner, &ws).unwrap();
            let slot = core.list_slots(&owner, &ws).unwrap().remove(0).reference;
            let command = Command {
                argv: vec!["fixture".into()],
                cwd: Default::default(),
                mode: Mode::Writable,
                placement: Placement::Slot(slot.clone()),
                timeout: 10_000,
            };
            let job = core
                .submit_command(&owner, &"run".into(), &ws, &input.id, command.clone())
                .unwrap()
                .accepted;
            let release = running.recv_timeout(HANDSHAKE_TIMEOUT).unwrap();
            if cancel {
                core.cancel_job(&owner, &"cancel".into(), &job.id).unwrap();
            }
            release.send(()).unwrap();

            let began = Instant::now();
            let result = loop {
                match core.get_job_result(&owner, &job.id) {
                    Ok(result) => break result,
                    Err(Error::Pending) if began.elapsed() < HANDSHAKE_TIMEOUT => {
                        std::thread::sleep(POLL_INTERVAL);
                    }
                    result => panic!("missing result for cancel={cancel}: {result:?}"),
                }
            };
            assert_eq!(result.end, JobEnd::Unknown);
            assert_eq!(result.output, SavedOutput::Unavailable);
            let quarantined = core.list_slots(&owner, &ws).unwrap().remove(0);
            assert_eq!(quarantined.reference, slot);
            assert_eq!(quarantined.state, SlotState::Quarantined);
            assert_eq!(
                core.submit_command(&owner, &"next".into(), &ws, &input.id, command),
                Err(Error::RecoveryRequired)
            );
        }
    }

    #[test]
    fn cleanup_regression_native_leader_only_exit_preserves_status() {
        let null = File::options()
            .read(true)
            .write(true)
            .open("/dev/null")
            .unwrap();
        for (script, expected) in [("exit 23", 23), ("kill -TERM $$", -libc::SIGTERM)] {
            let pid = spawn(
                &["/bin/sh", "-c", script].map(OsString::from),
                &[],
                Path::new("/"),
                [&null, &null, &null],
            )
            .unwrap();
            assert!(!ChildGroup(pid).group_is_empty().unwrap());
            let mut trace = StartupTrace::default();
            let outcome = wait_for_job(pid, &StopToken::default(), HANDSHAKE_TIMEOUT, &mut trace);
            assert_eq!(trace.cleanup_group_errno, Some(libc::EPERM));
            assert!(
                matches!(outcome, RunOutcome::Exit(code) if code == expected),
                "{outcome:?}, expected {expected} (stage={:?}, status={:?}, errno={:?}, cleanup_group_errno={:?})",
                trace.stage,
                trace.status,
                trace.errno,
                trace.cleanup_group_errno
            );
        }
    }
}
