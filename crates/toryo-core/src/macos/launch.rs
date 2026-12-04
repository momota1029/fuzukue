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
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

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
    mut args: Vec<OsString>,
    start: Start,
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
    let mut env = vec![OsString::from("PATH=/usr/bin:/bin:/usr/sbin:/sbin")];
    for key in ["HOME=", "TMPDIR=", "TMP=", "TEMP="] {
        let mut entry = OsString::from(key);
        entry.push(scratch);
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

fn exit_code(status: libc::c_int) -> i32 {
    if libc::WIFEXITED(status) {
        libc::WEXITSTATUS(status)
    } else {
        -libc::WTERMSIG(status)
    }
}

fn wait_for_job(
    pid: libc::pid_t,
    stop: &StopToken,
    timeout: Duration,
    trace: &mut StartupTrace,
) -> RunOutcome {
    let began = Instant::now();
    loop {
        // Keep the leader waitable until we signal its group; a reaped PID could
        // be recycled for a process group that does not belong to this job.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let status = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if status != 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            trace.errno = error.raw_os_error();
            return RunOutcome::Unknown { started: true };
        }
        if unsafe { info.si_pid() } == pid {
            // Keep the observed status even if signaling or reaping fails.
            let status = unsafe { info.si_status() };
            trace.status = match info.si_code {
                libc::CLD_EXITED => Some(status),
                libc::CLD_KILLED | libc::CLD_DUMPED => Some(-status),
                _ => None,
            };
            return match stop_group(pid, trace) {
                Ok(code) => RunOutcome::Exit(code),
                Err(_) => RunOutcome::Unknown { started: true },
            };
        }
        if stop.reason().is_some() {
            return finish(pid, true, RunOutcome::Stopped { started: true }, trace);
        }
        if began.elapsed() >= timeout {
            return finish(pid, true, RunOutcome::TimedOut, trace);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn finish(
    pid: libc::pid_t,
    started: bool,
    outcome: RunOutcome,
    trace: &mut StartupTrace,
) -> RunOutcome {
    match stop_group(pid, trace) {
        Ok(_) => outcome,
        Err(_) => RunOutcome::Unknown { started },
    }
}

fn stop_group(pid: libc::pid_t, trace: &mut StartupTrace) -> io::Result<i32> {
    // Signal both the group and the unreaped leader in case it changed groups.
    let group = signal(-pid).or_else(|error| {
        trace.cleanup_group_errno = error.raw_os_error();
        // Darwin skips zombies when signaling a group and can return EPERM
        // for a group containing only its unreaped leader. Verify membership
        // before reaping, while the group ID still belongs to this job.
        let mut members = [0; 2];
        if error.raw_os_error() == Some(libc::EPERM)
            && (unsafe {
                libc::proc_listpgrppids(
                    pid,
                    members.as_mut_ptr().cast(),
                    std::mem::size_of_val(&members) as libc::c_int,
                )
            }) == 1
            && members[0] == pid
        {
            return Ok(());
        }
        Err(error)
    });
    signal(pid).inspect_err(|error| {
        trace.stage = Some("signal leader");
        trace.errno = error.raw_os_error();
    })?;
    let began = Instant::now();
    loop {
        let mut status = 0;
        match unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } {
            waited if waited == pid => {
                let code = exit_code(status);
                trace.status = Some(code);
                return group.map(|()| code).inspect_err(|error| {
                    trace.stage = Some("signal process group");
                    trace.errno = error.raw_os_error();
                });
            }
            0 => {}
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    trace.stage = Some("reap leader");
                    trace.errno = error.raw_os_error();
                    return Err(error);
                }
            }
        }
        if began.elapsed() >= HANDSHAKE_TIMEOUT {
            trace.stage = Some("reap leader timeout");
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn signal(target: libc::pid_t) -> io::Result<()> {
    if unsafe { libc::kill(target, libc::SIGKILL) } != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error);
        }
    }
    Ok(())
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

    #[test]
    fn wait_for_job_preserves_status_when_only_the_leader_exits() {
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
            let mut trace = StartupTrace::default();
            let outcome = wait_for_job(pid, &StopToken::default(), HANDSHAKE_TIMEOUT, &mut trace);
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
