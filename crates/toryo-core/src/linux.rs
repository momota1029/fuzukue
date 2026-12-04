mod seccomp;

use crate::runner::{stop_child, wait};
use crate::{
    ControlReport, ControlStatus, IsolationCapabilities, Mode, RunContext, RunOutcome, Runner,
    StopToken,
};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

const RUNTIME: &[&str] = &[
    "/usr/bin",
    "/usr/lib",
    "/usr/lib32",
    "/usr/lib64",
    "/bin",
    "/lib",
    "/lib32",
    "/lib64",
];

/// Linux runner using Bubblewrap with private mount, user and PID namespaces.
/// Jobs use a private network namespace by default and can share the host network
/// after policy approval.
///
/// In both cases the seccomp filter rejects `AF_VSOCK` sockets, io_uring and
/// `request_key`, and kills callers of another architecture's system-call entry.
/// A launch fails if the filter cannot be installed.
#[derive(Debug)]
pub struct LinuxSandboxRunner {
    program: Option<PathBuf>,
}

impl Default for LinuxSandboxRunner {
    fn default() -> Self {
        let program = ["/usr/bin/bwrap", "/bin/bwrap"]
            .into_iter()
            .map(PathBuf::from)
            .find(|path| probe(path));
        Self { program }
    }
}

impl Runner for LinuxSandboxRunner {
    fn name(&self) -> &'static str {
        "bubblewrap"
    }

    fn isolation(&self) -> IsolationCapabilities {
        let available = self.program.is_some();
        IsolationCapabilities {
            filesystem_isolation: available,
            read_only_enforcement: available,
            credential_isolation: available,
            network_isolation: available,
            process_tree_isolation: available,
            process_group_termination: available,
            ..IsolationCapabilities::default()
        }
    }

    fn controls_with_network(&self, mode: Mode) -> Option<Vec<ControlReport>> {
        self.program.as_ref()?;
        Some(self.controls(mode))
    }

    fn controls(&self, _mode: Mode) -> Vec<ControlReport> {
        if self.program.is_none() {
            return Vec::new();
        }
        vec![ControlReport {
            control: "system call filter".into(),
            status: ControlStatus::Applied,
            reason: "Rejects VM sockets, io_uring and request_key, and kills callers of another architecture's system-call entry. Other system calls pass."
                .into(),
        }]
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        if context.stop.reason().is_some() {
            return RunOutcome::Stopped { started: false };
        }
        let Some(program) = &self.program else {
            return RunOutcome::StartFailed;
        };
        let Ok(cwd) = context.cwd.strip_prefix(context.working_tree) else {
            return RunOutcome::StartFailed;
        };
        let (Ok(stdout), Ok(stderr)) = (
            File::create_new(context.stdout),
            File::create_new(context.stderr),
        ) else {
            return RunOutcome::StartFailed;
        };
        let mount = match context.command.mode {
            Mode::ReadOnly => "--ro-bind",
            Mode::Writable => "--bind",
        };
        let mut command = sandbox(program, context.allow_network);
        command
            .arg(mount)
            .arg(context.working_tree)
            .arg("/workspace")
            .arg("--chdir")
            .arg(Path::new("/workspace").join(cwd))
            .stdout(stdout)
            .stderr(stderr);
        run_sandbox(
            command,
            context.command.argv.iter().map(String::as_str),
            context.stop,
            Duration::from_millis(context.command.timeout),
        )
    }
}

fn probe(program: &Path) -> bool {
    let mut command = sandbox(program, false);
    command
        .args(["--chdir", "/"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    run_sandbox(
        command,
        ["/bin/true"],
        &StopToken::default(),
        HANDSHAKE_TIMEOUT,
    ) == RunOutcome::Exit(0)
}

fn sandbox(program: &Path, allow_network: bool) -> Command {
    let network = if allow_network {
        "--share-net"
    } else {
        "--unshare-net"
    };
    let mut command = Command::new(program);
    command
        .process_group(0)
        .stdin(Stdio::null())
        .env_clear()
        .args([
            "--unshare-all",
            network,
            "--unshare-user",
            "--disable-userns",
            "--cap-drop",
            "ALL",
            "--die-with-parent",
            "--new-session",
            "--as-pid-1",
            "--clearenv",
        ]);
    for directory in RUNTIME {
        command.args(["--ro-bind-try", directory, directory]);
    }
    command.args([
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--dir",
        "/tmp/home",
        "--setenv",
        "HOME",
        "/tmp/home",
        "--setenv",
        "TMPDIR",
        "/tmp",
        "--setenv",
        "PATH",
        "/usr/bin:/bin",
    ]);
    command
}

pub(crate) fn overlaps_runtime(path: &Path) -> bool {
    RUNTIME.iter().any(|directory| {
        Path::new(directory)
            .canonicalize()
            .is_ok_and(|directory| crate::git::overlaps(path, &directory))
    })
}

#[derive(Deserialize)]
struct SandboxInfo {
    #[serde(rename = "child-pid")]
    pid: libc::pid_t,
}

fn run_sandbox<'a>(
    mut command: Command,
    argv: impl IntoIterator<Item = &'a str>,
    stop: &StopToken,
    timeout: Duration,
) -> RunOutcome {
    let Ok((mut child, info, mut gate)) = spawn_blocked(&mut command, argv) else {
        return RunOutcome::StartFailed;
    };
    let Ok(namespace) = namespace_handle(info, &child) else {
        // Before the gate opens, the setup process is still in the launcher's group.
        return if stop_child(&mut child).is_ok() {
            RunOutcome::StartFailed
        } else {
            RunOutcome::Unknown { started: false }
        };
    };
    let stopping = stop.reason().is_some();
    if stopping || gate.write_all(&[1]).is_err() {
        if stop_namespace(&mut child, &namespace).is_err() {
            return RunOutcome::Unknown { started: false };
        }
        return if stopping {
            RunOutcome::Stopped { started: false }
        } else {
            RunOutcome::StartFailed
        };
    }
    drop(gate);

    wait(
        &mut child,
        stop,
        timeout,
        |_| wait_for_exit(&namespace, 0),
        |child| stop_namespace(child, &namespace),
    )
}

fn spawn_blocked<'a>(
    command: &mut Command,
    argv: impl IntoIterator<Item = &'a str>,
) -> io::Result<(Child, UnixStream, UnixStream)> {
    let mut filter = seccomp::Filter::new()?;
    let (info_reader, info_writer) = UnixStream::pair()?;
    let (gate_reader, gate_writer) = UnixStream::pair()?;
    info_reader.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
    let info_fd = info_writer.as_raw_fd();
    let gate_fd = gate_reader.as_raw_fd();

    command
        .arg("--info-fd")
        .arg(info_fd.to_string())
        .arg("--block-fd")
        .arg(gate_fd.to_string())
        .arg("--")
        .args(argv);
    // Only the private handshake descriptors survive exec in addition to stdio.
    // The filter goes in last. Bubblewrap and the whole sandbox inherit it, and a
    // failure to install it aborts the spawn before anything runs.
    // The closure runs after fork and uses only syscalls and errno.
    unsafe {
        command.pre_exec(move || {
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) < 0
                || libc::fcntl(info_fd, libc::F_SETFD, 0) < 0
                || libc::fcntl(gate_fd, libc::F_SETFD, 0) < 0
            {
                return Err(io::Error::last_os_error());
            }
            filter.install()
        });
    }
    let child = command.spawn()?;
    Ok((child, info_reader, gate_writer))
}

fn namespace_handle(info: UnixStream, child: &Child) -> io::Result<OwnedFd> {
    let mut bytes = Vec::new();
    info.take(4096).read_to_end(&mut bytes)?;
    let info: SandboxInfo = serde_json::from_slice(&bytes)?;
    if info.pid <= 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Holding the launch gate keeps PID 1 in setup while we obtain a stable kernel handle.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, info.pid, 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let namespace = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
    let status = fs::read_to_string(format!("/proc/{}/status", info.pid))?;
    let parent = status
        .lines()
        .find_map(|line| line.strip_prefix("PPid:"))
        .and_then(|pid| pid.trim().parse::<u32>().ok());
    if parent != Some(child.id()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(namespace)
}

fn stop_namespace(child: &mut Child, namespace: &OwnedFd) -> io::Result<()> {
    // Signaling namespace PID 1 makes the kernel terminate the remaining namespace
    // processes. Wait for that cleanup before handing the working tree back to core.
    let sent = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            namespace.as_raw_fd(),
            libc::SIGKILL,
            std::ptr::null::<libc::siginfo_t>(),
            0u32,
        )
    };
    if sent < 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error);
        }
    }
    wait_for_exit(namespace, HANDSHAKE_TIMEOUT.as_millis() as libc::c_int)?;
    child.wait()?;
    Ok(())
}

fn wait_for_exit(namespace: &OwnedFd, millis: libc::c_int) -> io::Result<()> {
    let mut event = libc::pollfd {
        fd: namespace.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    match unsafe { libc::poll(&mut event, 1, millis) } {
        result if result < 0 => Err(io::Error::last_os_error()),
        result if result > 0 && event.revents & libc::POLLIN != 0 => Ok(()),
        _ => Err(io::ErrorKind::TimedOut.into()),
    }
}
