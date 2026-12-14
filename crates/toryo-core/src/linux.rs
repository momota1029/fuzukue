mod seccomp;

use crate::runner::{exit_code, stop_child, wait};
use crate::startup_probe::{self, StartupTrace};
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

const BUILD_RUNTIME: &[&str] = &["/etc/alternatives", "/usr/include", "/usr/libexec"];

// Package data for scripts/shot.sh in owner-configured tests only. Keep the
// mounts optional so machines without a graphical stack can run other tests.
const TEST_RUNTIME: &[&str] = &[
    "/usr/share/fonts/opentype/ipaexfont-gothic",
    "/usr/share/fonts/opentype/ipaexfont-mincho",
    "/usr/share/fonts/truetype/dejavu",
    "/usr/share/X11/xkb",
    "/usr/share/xkeyboard-config-2",
    "/usr/share/vulkan/icd.d/lvp_icd.json",
    "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
    "/usr/share/vulkan/icd.d/lvp_icd.aarch64.json",
];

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
    program: Result<PathBuf, String>,
}

impl Default for LinuxSandboxRunner {
    fn default() -> Self {
        let mut failures = Vec::new();
        for program in ["/usr/bin/bwrap", "/bin/bwrap"] {
            let path = Path::new(program);
            match probe(path) {
                Ok(()) => {
                    return Self {
                        program: Ok(path.into()),
                    }
                }
                Err(failure) => failures.push(format!("{program}: {failure}")),
            }
        }
        Self {
            program: Err(format!(
                "Bubblewrap did not pass its startup probe. {}",
                failures.join("; "),
            )),
        }
    }
}

impl Runner for LinuxSandboxRunner {
    fn name(&self) -> &'static str {
        "bubblewrap"
    }

    fn isolation(&self) -> IsolationCapabilities {
        let available = self.program.is_ok();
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
        self.program.as_ref().ok()?;
        Some(self.controls(mode))
    }

    fn controls_with_local_connections(
        &self,
        mode: Mode,
        allow_network: bool,
    ) -> Option<Vec<ControlReport>> {
        self.program.as_ref().ok()?;
        let mut controls = self.controls(mode);
        if !allow_network {
            controls.push(ControlReport {
                control: "private loopback".into(),
                status: ControlStatus::Applied,
                reason: "Bubblewrap enables loopback inside a private network namespace.".into(),
            });
        }
        Some(controls)
    }

    fn controls(&self, _mode: Mode) -> Vec<ControlReport> {
        if self.program.is_err() {
            return Vec::new();
        }
        vec![ControlReport {
            control: "system call filter".into(),
            status: ControlStatus::Applied,
            reason: "Rejects VM sockets, io_uring and request_key, and kills callers of another architecture's system-call entry. Other system calls pass."
                .into(),
        }]
    }

    fn unavailable(&self) -> Option<String> {
        self.program.as_ref().err().cloned()
    }

    fn run(&self, context: RunContext<'_>) -> RunOutcome {
        self.execute(context, None, None, &[], &mut StartupTrace::default())
    }

    fn run_shared(&self, context: RunContext<'_>, cache: &Path) -> RunOutcome {
        self.execute(context, Some(cache), None, &[], &mut StartupTrace::default())
    }

    fn run_cached(&self, context: RunContext<'_>, output: &Path, target: &Path) -> RunOutcome {
        self.execute(context, Some(output), Some(target), &[], &mut StartupTrace::default())
    }

    fn run_configured_test(
        &self,
        context: RunContext<'_>,
        output: &Path,
        target: &Path,
    ) -> RunOutcome {
        self.run_configured_test_timed(context, output, target).0
    }

    fn run_configured_test_timed(
        &self,
        context: RunContext<'_>,
        output: &Path,
        target: &Path,
    ) -> (RunOutcome, Option<Duration>) {
        let mut trace = StartupTrace::default();
        let outcome = self.execute(context, Some(output), Some(target), TEST_RUNTIME, &mut trace);
        (outcome, trace.command_elapsed)
    }

    fn run_worker(&self, context: RunContext<'_>, target: &Path) -> RunOutcome {
        self.execute(context, None, Some(target), &[], &mut StartupTrace::default())
    }
}

impl LinuxSandboxRunner {
    fn execute(
        &self,
        context: RunContext<'_>,
        cache: Option<&Path>,
        target: Option<&Path>,
        extra_runtime: &[&str],
        trace: &mut StartupTrace,
    ) -> RunOutcome {
        if context.stop.reason().is_some() {
            return RunOutcome::Stopped { started: false };
        }
        let Ok(program) = &self.program else {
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
        if let Some(cache) = cache {
            for path in BUILD_RUNTIME.iter().chain(extra_runtime) {
                command.args(["--ro-bind-try", path, path]);
            }
            if let Some(toolchain) = std::env::var_os("TORYO_RUST_TOOLCHAIN") {
                command
                    .arg("--ro-bind")
                    .arg(toolchain)
                    .arg("/opt/rust")
                    .args(["--setenv", "PATH", "/opt/rust/bin:/usr/bin:/bin"]);
            }
            if let Some(toolchain) = std::env::var_os("TORYO_LEAN_TOOLCHAIN") {
                command.arg("--ro-bind").arg(toolchain).arg("/opt/lean");
                let path = if std::env::var_os("TORYO_RUST_TOOLCHAIN").is_some() {
                    "/opt/lean/bin:/opt/rust/bin:/usr/bin:/bin"
                } else {
                    "/opt/lean/bin:/usr/bin:/bin"
                };
                command.args(["--setenv", "PATH", path]);
            }
            command.arg("--bind").arg(cache).arg("/build");
            if let Some(target) = target {
                command.arg("--bind").arg(target).arg("/build/target");
            }
            if context.command.placement == crate::Placement::ReleaseBuild {
                // Never seed a release build from worker-writable registry sources.
                let cargo = std::env::var_os("CARGO_HOME").map(PathBuf::from)
                    .or_else(|| std::env::home_dir().map(|home| home.join(".cargo")));
                if let Some(cargo) = cargo {
                    let home = Path::new("/tmp/cargo-home");
                    command.arg("--dir").arg(home);
                    for directory in ["registry", "git"] {
                        command.arg("--ro-bind-try").arg(cargo.join(directory))
                            .arg(home.join(directory));
                    }
                    command.args(["--setenv", "CARGO_HOME"]).arg(home);
                }
            } else if let Ok(cargo) = std::fs::read_link(cache.join("cargo-home")) {
                command.arg("--bind").arg(cargo).arg("/cargo-home")
                    .args(["--setenv", "CARGO_HOME", "/cargo-home"]);
            }
            command.args(["--setenv", "XDG_CACHE_HOME", "/build/cache"]);
        }
        if cache.is_none() {
            if let Some(target) = target {
                command.arg("--bind").arg(target).arg("/build/target");
            }
        }
        if cache.is_some() || target.is_some() {
            let latex = Path::new("/workspace").join(cwd).join(crate::build_copies::LATEX);
            for (name, value) in crate::build_copies::build_env(Path::new("/build/target"), &latex) {
                command.args(["--setenv", name]).arg(value);
            }
        }
        command
            .arg(mount)
            .arg(context.working_tree)
            .arg("/workspace");
        if let Some(cache) = cache.filter(|_| context.command.mode == Mode::Writable) {
            let Ok(outputs) = crate::build_copies::output_dirs(context.working_tree, cwd, cache) else {
                return RunOutcome::StartFailed;
            };
            for (relative, output) in outputs {
                let local = context.working_tree.join(&relative);
                match std::fs::create_dir(&local) {
                    Ok(()) => {},
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists
                        && std::fs::symlink_metadata(&local).is_ok_and(|info| info.is_dir()) => {},
                    Err(_) => return RunOutcome::StartFailed,
                }
                command.arg("--bind").arg(output).arg(Path::new("/workspace").join(relative));
            }
        }
        command
            .arg("--chdir")
            .arg(Path::new("/workspace").join(cwd))
            .stdout(stdout)
            .stderr(stderr);
        if let Some((note, paths)) = context.interruption {
            command.args(["--setenv", crate::interrupted::ENV, note]);
            for path in paths {
                command.arg("--ro-bind-try").arg(path).arg(path);
            }
        }
        run_sandbox(
            command,
            context.command.argv.iter().map(String::as_str),
            context.stop,
            context.command_timeout(),
            trace,
        )
    }
}

fn probe(program: &Path) -> Result<(), String> {
    startup_probe::run(|trace, stderr| {
        let mut command = sandbox(program, false);
        command
            .args(["--chdir", "/"])
            .stdout(Stdio::null())
            .stderr(stderr);
        Ok(run_sandbox(
            command,
            ["/bin/true"],
            &StopToken::default(),
            HANDSHAKE_TIMEOUT,
            trace,
        ))
    })
}

#[cfg(test)]
#[test]
fn only_configured_tests_see_read_only_headless_data() {
    let runner = LinuxSandboxRunner::default();
    if let Some(reason) = runner.unavailable() {
        assert!(std::env::var_os("TORYO_REQUIRE_BUBBLEWRAP").is_none(), "{reason}");
        eprintln!("Skipping headless mount check: {reason}");
        return;
    }

    // Test hosts may have only a subset of the capture packages installed.
    let files = [
        "/usr/share/fonts/opentype/ipaexfont-gothic/ipaexg.ttf",
        "/usr/share/fonts/opentype/ipaexfont-mincho/ipaexm.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/X11/xkb/rules/evdev",
        "/usr/share/vulkan/icd.d/lvp_icd.json",
        "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
        "/usr/share/vulkan/icd.d/lvp_icd.aarch64.json",
    ];
    for configured in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let work = root.join("work");
        let output = root.join("output");
        let target = root.join("target");
        for path in [&work, &output, &target] {
            fs::create_dir(path).unwrap();
        }
        let script = r#"
import os, sys
assert not os.path.exists('/usr/share/doc')
for path in sys.argv[2:]:
    if sys.argv[1] == 'test':
        assert os.access(path, os.R_OK), path
        assert os.statvfs(path).f_flag & os.ST_RDONLY, path
    else:
        assert not os.path.exists(path), path
"#;
        let kind = if configured { "test" } else { "build" };
        let argv = ["/usr/bin/python3", "-I", "-S", "-c", script, kind]
            .into_iter()
            .chain(files.into_iter().filter(|path| Path::new(path).is_file()))
            .map(str::to_owned)
            .collect();
        let context = RunContext {
            job: &"job".into(),
            input: &crate::Version {
                id: "snapshot".into(),
                ws: "workspace".into(),
                document_limits: None,
                source: crate::Source::Registered,
                base_commit: None,
                excluded_inputs: Vec::new(),
                expires_at: crate::Time(0),
            },
            command: &crate::Command {
                argv,
                cwd: ".".into(),
                mode: Mode::Writable,
                placement: crate::Placement::SharedBuild,
                timeout: 10_000,
            },
            skills: &crate::SkillSnapshot::default(),
            mcp: &crate::McpSnapshot::default(),
            allow_network: false,
            allow_local_connections: false,
            working_tree: &work,
            cwd: &work,
            scratch: &root.join("scratch"),
            interruption: None,
            stdout: &root.join("stdout"),
            stderr: &root.join("stderr"),
            stop: &StopToken::default(),
        };
        let outcome = if configured {
            let (outcome, elapsed) = runner.run_configured_test_timed(context, &output, &target);
            assert!(elapsed.is_some(), "the configured command must have started");
            outcome
        } else {
            runner.run_cached(context, &output, &target)
        };
        let stderr = fs::read_to_string(root.join("stderr")).unwrap();
        assert_eq!(outcome, RunOutcome::Exit(0), "{kind}: {stderr}");
    }
}

#[cfg(test)]
#[test]
#[ignore = "diagnostic observation for native CI"]
fn linux_startup_probe_diagnostics() {
    let runner = LinuxSandboxRunner::default();
    match runner.program {
        Err(report) => println!("{report}"),
        Ok(program) => println!("Bubblewrap startup probe: {program:?} status=0"),
    }

    // Use the production Bubblewrap args with the same trusted payload. These
    // controls omit Toryo's pre-exec filter and namespace handshakes.
    let program = Path::new("/usr/bin/bwrap");
    for (label, share, argv) in [
        ("shared network", true, &["/bin/true"][..]),
        ("private network", false, &["/bin/true"][..]),
        (
            "private network IPv4 loopback",
            false,
            &[
                "/usr/bin/python3",
                "-I",
                "-S",
                "-c",
                "import socket; s=socket.socket(); s.bind(('127.0.0.1', 0)); s.listen(); \
                 socket.create_connection(s.getsockname(), 2).close(); s.accept()[0].close()",
            ][..],
        ),
    ] {
        let report = startup_probe::run(|trace, stderr| {
            trace.stage = Some("standalone Bubblewrap");
            let mut child = sandbox(program, share)
                .args(["--chdir", "/", "--"])
                .args(argv)
                .stdout(Stdio::null())
                .stderr(stderr)
                .spawn()?;
            let (outcome, _) = wait(
                &mut child,
                &StopToken::default(),
                HANDSHAKE_TIMEOUT,
                |_| Ok(()),
                stop_child,
            );
            Ok(outcome)
        });
        println!(
            "{label}: {}",
            report.err().unwrap_or_else(|| "status=0".into())
        );
    }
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
    RUNTIME
        .iter()
        .chain(BUILD_RUNTIME)
        .chain(TEST_RUNTIME)
        .map(PathBuf::from)
        .chain(std::env::var_os("TORYO_RUST_TOOLCHAIN").map(PathBuf::from))
        .chain(std::env::var_os("TORYO_LEAN_TOOLCHAIN").map(PathBuf::from))
        .any(|directory| {
            directory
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
    trace: &mut StartupTrace,
) -> RunOutcome {
    trace.stage = Some("setup or launcher spawn");
    let (mut child, info, mut gate) = match spawn_blocked(&mut command, argv) {
        Ok(child) => child,
        Err(error) => {
            trace.errno = error.raw_os_error();
            return RunOutcome::StartFailed;
        }
    };

    let namespace = match namespace_handle(info, &child, trace) {
        Ok(namespace) => namespace,
        Err(error) => {
            trace.errno = error.raw_os_error();
            // Before the gate opens, the setup process is still in the launcher's group.
            return if stop_child(&mut child).is_ok() {
                trace.status = child.try_wait().ok().flatten().map(exit_code);
                RunOutcome::StartFailed
            } else {
                RunOutcome::Unknown { started: false }
            };
        }
    };

    trace.stage = Some("release launch gate");
    let stopping = stop.reason().is_some();
    let release = if stopping {
        Ok(())
    } else {
        gate.write_all(&[1])
    };
    if stopping || release.is_err() {
        trace.errno = release.err().and_then(|error| error.raw_os_error());
        if stop_namespace(&mut child, &namespace).is_err() {
            return RunOutcome::Unknown { started: false };
        }
        trace.status = child.try_wait().ok().flatten().map(exit_code);
        return if stopping {
            RunOutcome::Stopped { started: false }
        } else {
            RunOutcome::StartFailed
        };
    }
    drop(gate);

    trace.stage = Some("payload");
    let (outcome, elapsed) = wait(
        &mut child,
        stop,
        timeout,
        |_| wait_for_exit(&namespace, 0),
        |child| stop_namespace(child, &namespace),
    );
    trace.command_elapsed = Some(elapsed);
    trace.status = child.try_wait().ok().flatten().map(exit_code);
    outcome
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

fn namespace_handle(
    info: UnixStream,
    child: &Child,
    trace: &mut StartupTrace,
) -> io::Result<OwnedFd> {
    trace.stage = Some("read Bubblewrap process info");
    let mut bytes = Vec::new();
    info.take(4096).read_to_end(&mut bytes)?;
    trace.stage = Some("decode Bubblewrap process info");
    let info: SandboxInfo = serde_json::from_slice(&bytes)?;
    if info.pid <= 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // Holding the launch gate keeps PID 1 in setup while we obtain a stable kernel handle.
    trace.stage = Some("open namespace pidfd");
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, info.pid, 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let namespace = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
    trace.stage = Some("verify namespace parent");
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
