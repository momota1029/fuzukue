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
const START: &str = "printf R >&0 && IFS= read -r ready && [ \"$ready\" = go ] || exit 125; \
     exec </dev/null || exit 125; exec -- \"$@\"";

pub(super) fn run(
    mut args: Vec<OsString>,
    argv: &[String],
    cwd: &Path,
    scratch: &Path,
    stdout: &File,
    stderr: &File,
    stop: &StopToken,
    timeout: Duration,
) -> io::Result<RunOutcome> {
    if stop.reason().is_some() {
        return Ok(RunOutcome::Stopped { started: false });
    }
    args.splice(0..0, [SANDBOX_EXEC.into()]);
    args.extend(["/bin/sh", "-c", START, "toryo-seatbelt"].map(OsString::from));
    args.extend(argv.iter().map(OsString::from));
    let mut env = vec![OsString::from("PATH=/usr/bin:/bin:/usr/sbin:/sbin")];
    for key in ["HOME=", "TMPDIR=", "TMP=", "TEMP="] {
        let mut entry = OsString::from(key);
        entry.push(scratch);
        env.push(entry);
    }

    let (mut gate, child_gate) = UnixStream::pair()?;
    gate.set_nonblocking(true)?;
    let pid = match spawn(
        &args,
        &env,
        cwd,
        [&child_gate as &dyn AsRawFd, stdout, stderr],
    ) {
        Ok(pid) => pid,
        Err(error) => return Ok(unavailable(error.raw_os_error())),
    };
    drop(child_gate);
    let outcome = wait_for_start(pid, &mut gate, stop, timeout);
    Ok(outcome)
}

fn wait_for_start(
    pid: libc::pid_t,
    gate: &mut UnixStream,
    stop: &StopToken,
    timeout: Duration,
) -> RunOutcome {
    let began = Instant::now();
    loop {
        if stop.reason().is_some() {
            return finish(pid, false, RunOutcome::Stopped { started: false });
        }
        let mut ready = [0];
        match gate.read(&mut ready) {
            Ok(1) if ready[0] == b'R' => {
                if stop.reason().is_some() {
                    return finish(pid, false, RunOutcome::Stopped { started: false });
                }
                if gate.write_all(b"go\n").is_err() {
                    return finish(pid, false, unavailable(None));
                }
                return wait_for_job(pid, stop, timeout);
            }
            Ok(_) => return finish(pid, false, unavailable(None)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return finish(pid, false, unavailable(error.raw_os_error())),
        }
        if began.elapsed() >= HANDSHAKE_TIMEOUT {
            return finish(pid, false, unavailable(None));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn wait_for_job(pid: libc::pid_t, stop: &StopToken, timeout: Duration) -> RunOutcome {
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
            return RunOutcome::Unknown { started: true };
        }
        if unsafe { info.si_pid() } == pid {
            return match stop_group(pid) {
                Ok(status) if libc::WIFEXITED(status) => {
                    RunOutcome::Exit(libc::WEXITSTATUS(status))
                }
                Ok(status) => RunOutcome::Exit(-libc::WTERMSIG(status)),
                Err(_) => RunOutcome::Unknown { started: true },
            };
        }
        if stop.reason().is_some() {
            return finish(pid, true, RunOutcome::Stopped { started: true });
        }
        if began.elapsed() >= timeout {
            return finish(pid, true, RunOutcome::TimedOut);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn finish(pid: libc::pid_t, started: bool, outcome: RunOutcome) -> RunOutcome {
    if stop_group(pid).is_ok() {
        outcome
    } else {
        RunOutcome::Unknown { started }
    }
}

fn stop_group(pid: libc::pid_t) -> io::Result<libc::c_int> {
    // Signal both the group and the unreaped leader in case it changed groups.
    let group = signal(-pid);
    signal(pid)?;
    let began = Instant::now();
    loop {
        let mut status = 0;
        match unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) } {
            waited if waited == pid => return group.map(|()| status),
            0 => {}
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
        if began.elapsed() >= HANDSHAKE_TIMEOUT {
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
