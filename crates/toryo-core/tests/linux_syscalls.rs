//! System-call boundary of real Linux jobs.
//!
//! The job runs a copy of this test binary, which records what each call returned.
//! VM socket connections are attempted only to a listener owned by this test on
//! the local context ID.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::process;
use std::thread;
use std::time::{Duration, Instant};
use toryo_core::*;

mod common;
use common::{assert_log_references, job_dir};

const PROBE: &str = "syscall-probe";
const PROBE_CONFIG: &str = "syscall-probe.json";
const NETWORK_CONFIG: &str = "network-probe.json";
const NETWORK_MARKER: &[u8] = b"toryo-network-probe";
const OBSERVATION: &str = "TORYO_OBS ";
const IO_URING_PARAMS: usize = 120;

fn repo(path: &Path) {
    fs::create_dir(path).unwrap();
    assert!(process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    fs::write(path.join("source.txt"), b"original").unwrap();
}

fn wait<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < deadline, "condition did not become true");
        thread::sleep(Duration::from_millis(10));
    }
}

fn result(core: &ToryoCore, owner: &ActorId, job: &JobId) -> JobResult {
    wait(|| match core.get_job_result(owner, job) {
        Ok(result) => Some(result),
        Err(Error::Pending) => None,
        Err(error) => panic!("{error}"),
    })
}

fn sandbox_available(core: &ToryoCore) -> bool {
    if core.isolation_capabilities().supports_isolated_execution() {
        return true;
    }
    assert!(
        std::env::var_os("TORYO_REQUIRE_BUBBLEWRAP").is_none(),
        "Bubblewrap is required but Toryo's sandbox probe failed"
    );
    eprintln!("skipping real sandbox test because Bubblewrap is unavailable");
    false
}

fn command(argv: &[&str], mode: Mode) -> Command {
    Command {
        argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        cwd: Default::default(),
        mode,
        placement: Placement::Auto,
        timeout: 30_000,
    }
}

fn approve_network_policy(core: &ToryoCore, owner: &ActorId, workspace: &WorkspaceId, mode: Mode) {
    let execution = core.workspace_execution(owner, workspace, mode).unwrap();
    assert!(execution.policy.allow_network);
    assert!(execution.approval_required);
    assert!(!execution.approved);
    assert!(!execution.policy.capabilities.network_isolation);
    assert_eq!(execution.policy.unavailable, None);
    core.approve_weak_isolation(
        owner,
        &RequestId(format!("approve-{mode:?}")),
        workspace,
        &execution.policy,
    )
    .unwrap();
}

#[test]
fn linux_jobs_reject_restricted_syscalls_and_keep_local_networking() {
    check_linux_syscalls(NetworkAccess::Denied, false);
    check_linux_syscalls(NetworkAccess::Denied, true);
    check_linux_syscalls(NetworkAccess::Full, false);
}

fn check_linux_syscalls(network_access: NetworkAccess, allow_local_connections: bool) {
    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let root = temp.path().join("repo");
    repo(&root);
    let core = ToryoCore::open(&management).unwrap();
    if !sandbox_available(&core) {
        return;
    }

    // A listener on the local context ID needs the kernel's VSOCK loopback transport.
    let listener = vsock_listener();
    match &listener {
        Ok((_, port)) => println!("host: local VSOCK listener on port {port}"),
        Err(error) => println!("host: no local VSOCK listener: {error}"),
    }
    let port = listener.as_ref().ok().map(|(_, port)| *port);
    fs::copy(std::env::current_exe().unwrap(), root.join(PROBE)).unwrap();
    fs::write(root.join(PROBE_CONFIG), serde_json::to_vec(&port).unwrap()).unwrap();

    let owner = ActorId::from("owner");
    let workspace = core
        .register_workspace(
            &owner,
            &"register".into(),
            &root,
            RunSettings {
                allow_network: network_access == NetworkAccess::Full,
                allow_local_connections,
                ..RunSettings::default()
            },
        )
        .unwrap()
        .accepted
        .id;
    if network_access == NetworkAccess::Full {
        for mode in [Mode::ReadOnly, Mode::Writable] {
            approve_network_policy(&core, &owner, &workspace, mode);
        }
    }
    core.open_workspace(&owner, &"open".into(), &workspace)
        .unwrap();
    let version = core.observe_workspace(&owner, &workspace).unwrap();

    // Shared networking inherits the host's IPv6 loopback availability.
    let expected_ipv6 = match network_access {
        NetworkAccess::Denied => "ok".to_owned(),
        NetworkAccess::Full => text(tcp_loopback("::1")),
    };
    for (request, mode) in [("read-only", Mode::ReadOnly), ("writable", Mode::Writable)] {
        let job = core
            .submit_command(
                &owner,
                &request.into(),
                &workspace,
                &version.id,
                command(
                    &[
                        "./syscall-probe",
                        "--exact",
                        "linux_syscall_fixture",
                        "--nocapture",
                    ],
                    mode,
                ),
            )
            .unwrap()
            .accepted
            .id;
        let completed = result(&core, &owner, &job);
        let directory = job_dir(&management, &job);
        let stdout = fs::read_to_string(directory.join("stdout")).unwrap_or_default();
        let stderr = fs::read_to_string(directory.join("stderr")).unwrap_or_default();
        assert_eq!(completed.end, JobEnd::Exit(0), "{stdout}\n{stderr}");
        assert_log_references(&completed);
        let execution = completed.execution.as_ref().unwrap();
        assert_eq!(
            execution.allow_network,
            network_access == NetworkAccess::Full
        );
        assert_eq!(execution.allow_local_connections, allow_local_connections);
        assert_eq!(
            execution.controls.iter().any(|report| {
                report.control == "private loopback" && report.status == ControlStatus::Applied
            }),
            allow_local_connections
        );
        assert!(execution.controls.iter().any(|report| {
            report.control == "system call filter" && report.status == ControlStatus::Applied
        }));
        let observed: BTreeMap<&str, &str> = stdout
            .lines()
            .filter_map(|line| line.split_once(OBSERVATION))
            .filter_map(|(_, entry)| entry.split_once('='))
            .collect();
        for (name, value) in &observed {
            println!("{network_access:?}/{request}: {name}={value}");
        }

        let mut expected = vec![
            ("no_new_privs", "1"),
            ("seccomp_mode", "2"),
            ("vsock_stream", "EPERM"),
            ("vsock_stream_flags", "EPERM"),
            ("vsock_dgram", "EPERM"),
            ("vsock_seqpacket", "EPERM"),
            ("vsock_upper_bits", "EPERM"),
            ("vsock_socketpair", "EPERM"),
            ("io_uring_setup", "EPERM"),
            ("io_uring_enter", "EPERM"),
            ("io_uring_register", "EPERM"),
            ("request_key", "EPERM"),
            ("exec_child", "vsock=EPERM io_uring=EPERM"),
            // Each policy permits ordinary networking within its network namespace.
            ("inet4_tcp", "ok"),
            ("inet4_tcp_child", "ok"),
            ("inet4_udp", "ok"),
            ("inet6_tcp", expected_ipv6.as_str()),
            ("unix_socketpair", "ok"),
            ("unix_path", "ok"),
            ("netlink_route", "created"),
        ];
        if cfg!(target_arch = "x86_64") {
            expected.extend([
                ("x32_vsock", "EPERM"),
                ("x32_io_uring_setup", "EPERM"),
                ("x32_request_key", "EPERM"),
                ("i386_vsock", "killed by signal 31"),
            ]);
        }
        let mismatches: Vec<_> = expected
            .into_iter()
            .filter(|(name, value)| observed.get(name) != Some(value))
            .map(|(name, value)| {
                format!(
                    "{name}: expected {value:?}, observed {:?}",
                    observed.get(name)
                )
            })
            .collect();
        assert!(
            mismatches.is_empty(),
            "{network_access:?}/{request}: {mismatches:#?}"
        );
        if port.is_some() {
            assert_eq!(observed.get("vsock_local_connect"), None);
        }
    }
}

#[test]
fn linux_full_network_requires_workspace_policy_approval() {
    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let core = ToryoCore::open(&management).unwrap();
    if !sandbox_available(&core) {
        return;
    }

    // Bind only a test-owned socket on an address assigned to this machine.
    let address = std::env::var("TORYO_TEST_NETWORK_ADDRESS")
        .map(|address| address.parse::<Ipv4Addr>().unwrap())
        .unwrap_or(Ipv4Addr::LOCALHOST);
    assert!(!address.is_unspecified());
    let listener = TcpListener::bind((address, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let destination = listener.local_addr().unwrap();
    println!("controlled TCP destination: {destination}");

    let owner = ActorId::from("owner");
    let register = |core: &ToryoCore, name: &str| {
        let root = temp.path().join(name);
        repo(&root);
        fs::copy(std::env::current_exe().unwrap(), root.join(PROBE)).unwrap();
        fs::write(
            root.join(NETWORK_CONFIG),
            serde_json::to_vec(&destination).unwrap(),
        )
        .unwrap();
        core.register_workspace(&owner, &name.into(), &root, RunSettings::default())
            .unwrap()
            .accepted
            .id
    };
    let workspace = register(&core, "selected");
    drop(core);

    // Emulate a workspace stored before networking preferences were introduced.
    let state_path = management.join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    state["workspaces"][&workspace.0]["workspace"]["settings"]
        .as_object_mut()
        .unwrap()
        .remove("allow_network")
        .unwrap();
    fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    let core = ToryoCore::open(&management).unwrap();
    let other = register(&core, "other");

    let denied_policy = core
        .workspace_execution(&owner, &workspace, Mode::ReadOnly)
        .unwrap();
    assert!(!denied_policy.policy.allow_network);
    assert!(denied_policy.policy.capabilities.network_isolation);
    assert!(!denied_policy.approval_required);
    core.open_workspace(&owner, &"open-default".into(), &workspace)
        .unwrap();
    check_destination(
        &core,
        &management,
        &owner,
        &workspace,
        "legacy-default",
        NetworkAccess::Denied,
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        core.set_workspace_network_access(
            &owner,
            &"set-open".into(),
            &workspace,
            NetworkAccess::Full
        ),
        Err(Error::WorkspaceBusy)
    );
    core.close_workspace(&owner, &"close-default".into(), &workspace)
        .unwrap();

    core.set_workspace_network_access(&owner, &"set-full".into(), &workspace, NetworkAccess::Full)
        .unwrap();
    assert_eq!(
        core.open_workspace(&owner, &"open-unapproved".into(), &workspace),
        Err(Error::WorkspaceApprovalRequired(workspace.clone()))
    );
    let full_policy = core
        .workspace_execution(&owner, &workspace, Mode::ReadOnly)
        .unwrap()
        .policy;
    assert_eq!(
        core.approve_weak_isolation(
            &owner,
            &"stale-review".into(),
            &workspace,
            &denied_policy.policy
        ),
        Err(Error::SandboxUnavailable)
    );
    assert_eq!(
        core.approve_weak_isolation(&owner, &"cross-workspace".into(), &other, &full_policy),
        Err(Error::InvalidInput)
    );
    approve_network_policy(&core, &owner, &workspace, Mode::ReadOnly);
    drop(core);

    let core = ToryoCore::open(&management).unwrap();
    core.open_workspace(&owner, &"open-approved".into(), &workspace)
        .unwrap();
    let version = core.observe_workspace(&owner, &workspace).unwrap();
    assert_eq!(
        core.submit_command(
            &owner,
            &"unapproved-mode".into(),
            &workspace,
            &version.id,
            command(&["/bin/true"], Mode::Writable),
        ),
        Err(Error::SandboxUnavailable)
    );
    check_destination(
        &core,
        &management,
        &owner,
        &workspace,
        "explicitly-approved",
        NetworkAccess::Full,
    );
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut marker = Vec::new();
    peer.read_to_end(&mut marker).unwrap();
    assert_eq!(marker, NETWORK_MARKER);

    core.open_workspace(&owner, &"open-other".into(), &other)
        .unwrap();
    check_destination(
        &core,
        &management,
        &owner,
        &other,
        "other-workspace",
        NetworkAccess::Denied,
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );

    core.close_workspace(&owner, &"close-full".into(), &workspace)
        .unwrap();
    core.set_workspace_network_access(
        &owner,
        &"set-denied".into(),
        &workspace,
        NetworkAccess::Denied,
    )
    .unwrap();
    core.open_workspace(&owner, &"open-revoked".into(), &workspace)
        .unwrap();
    check_destination(
        &core,
        &management,
        &owner,
        &workspace,
        "revoked",
        NetworkAccess::Denied,
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    core.close_workspace(&owner, &"close-revoked".into(), &workspace)
        .unwrap();
    core.set_workspace_network_access(
        &owner,
        &"set-full-again".into(),
        &workspace,
        NetworkAccess::Full,
    )
    .unwrap();
    // The previous approval receipt can be replayed but cannot reinstate the grant.
    core.approve_weak_isolation(&owner, &"approve-ReadOnly".into(), &workspace, &full_policy)
        .unwrap();
    assert_eq!(
        core.open_workspace(&owner, &"open-after-replay".into(), &workspace),
        Err(Error::WorkspaceApprovalRequired(workspace.clone()))
    );
}

fn check_destination(
    core: &ToryoCore,
    management: &Path,
    owner: &ActorId,
    workspace: &WorkspaceId,
    label: &str,
    access: NetworkAccess,
) {
    let version = core.observe_workspace(owner, workspace).unwrap();
    let job = core
        .submit_command(
            owner,
            &label.into(),
            workspace,
            &version.id,
            command(
                &[
                    "./syscall-probe",
                    "--exact",
                    "linux_network_fixture",
                    "--nocapture",
                ],
                Mode::ReadOnly,
            ),
        )
        .unwrap()
        .accepted
        .id;
    let completed = result(core, owner, &job);
    let directory = job_dir(management, &job);
    let stdout = fs::read_to_string(directory.join("stdout")).unwrap();
    let stderr = fs::read_to_string(directory.join("stderr")).unwrap();
    println!("{label} ({workspace:?}, {access:?}) job {job:?}:\n{stdout}{stderr}");
    assert_eq!(completed.end, JobEnd::Exit(0), "{stdout}\n{stderr}");
    assert_log_references(&completed);
    let policy = completed.execution.unwrap();
    assert_eq!(policy.allow_network, access == NetworkAccess::Full);
    let expected = match access {
        NetworkAccess::Denied => "TORYO_NETWORK blocked:",
        NetworkAccess::Full => "TORYO_NETWORK connected:",
    };
    assert!(stdout.contains(expected), "{stdout}");
}

/// Runs inside a job. It does nothing in an ordinary test run.
#[test]
fn linux_network_fixture() {
    let Ok(config) = fs::read(NETWORK_CONFIG) else {
        return;
    };
    let destination: SocketAddr = serde_json::from_slice(&config).unwrap();
    println!();
    match TcpStream::connect_timeout(&destination, Duration::from_secs(3)) {
        Ok(mut stream) => {
            stream.write_all(NETWORK_MARKER).unwrap();
            println!("TORYO_NETWORK connected: {destination}");
        }
        Err(error) => println!("TORYO_NETWORK blocked: {destination}: {error}"),
    }
}

#[test]
fn linux_runner_fails_closed_when_the_system_call_filter_cannot_be_installed() {
    const FIXTURE_ENV: &str = "TORYO_TEST_BLOCK_SECCOMP";
    const COMPLETED: &str = "fail-closed checks completed";
    // The blocking filter is irreversible, so it lives in a separate test process.
    if std::env::var_os(FIXTURE_ENV).is_none() {
        let child = process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "linux_runner_fails_closed_when_the_system_call_filter_cannot_be_installed",
                "--nocapture",
            ])
            .env(FIXTURE_ENV, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        let stderr = String::from_utf8_lossy(&child.stderr);
        assert!(child.status.success(), "{stdout}\n{stderr}");
        print!("{stdout}");
        eprint!("{stderr}");
        assert!(
            stdout.contains(COMPLETED) || std::env::var_os("TORYO_REQUIRE_BUBBLEWRAP").is_none(),
            "{stdout}\n{stderr}"
        );
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let core = ToryoCore::open(&management).unwrap();
    if !sandbox_available(&core) {
        return;
    }
    let owner = ActorId::from("owner");
    let prepare = |network_access| {
        let root = temp.path().join(format!("repo-{network_access:?}"));
        repo(&root);
        let workspace = core
            .register_workspace(
                &owner,
                &RequestId(format!("register-{network_access:?}")),
                &root,
                RunSettings {
                    allow_network: network_access == NetworkAccess::Full,
                    ..RunSettings::default()
                },
            )
            .unwrap()
            .accepted
            .id;
        if network_access == NetworkAccess::Full {
            approve_network_policy(&core, &owner, &workspace, Mode::Writable);
        }
        core.open_workspace(
            &owner,
            &RequestId(format!("open-{network_access:?}")),
            &workspace,
        )
        .unwrap();
        let version = core.observe_workspace(&owner, &workspace).unwrap();
        (network_access, workspace, version)
    };
    let jobs = [prepare(NetworkAccess::Denied), prepare(NetworkAccess::Full)];

    deny_new_seccomp_filters().unwrap();

    // The workspaces opened while the filter could be installed. Neither launch can.
    for (access, workspace, version) in jobs {
        let job = core
            .submit_command(
                &owner,
                &RequestId(format!("job-{access:?}")),
                &workspace,
                &version.id,
                command(
                    &["/bin/sh", "-c", "printf ran; printf ran > ran.txt"],
                    Mode::Writable,
                ),
            )
            .unwrap()
            .accepted
            .id;
        let completed = result(&core, &owner, &job);
        let directory = job_dir(&management, &job);
        let stdout = fs::read(directory.join("stdout")).unwrap_or_default();
        println!(
            "{access:?} launch with filter installation denied: end={:?} stdout={:?}",
            completed.end,
            String::from_utf8_lossy(&stdout)
        );
        assert_eq!(completed.end, JobEnd::StartFailed);
        assert!(stdout.is_empty());
        assert!(!directory.join("output/ran.txt").exists());
        assert!(!directory.join("work/ran.txt").exists());
    }

    // A new core probes the host with the same launch path and refuses to open.
    let management = temp.path().join("second-management");
    let core = ToryoCore::open(&management).unwrap();
    assert!(!core.isolation_capabilities().supports_isolated_execution());
    let root = temp.path().join("repo-Denied");
    let workspace = core
        .register_workspace(&owner, &"register".into(), &root, RunSettings::default())
        .unwrap()
        .accepted
        .id;
    let reason = core
        .workspace_execution(&owner, &workspace, Mode::Writable)
        .unwrap()
        .policy
        .unavailable
        .unwrap();
    assert_eq!(
        core.open_workspace(&owner, &"open".into(), &workspace),
        Err(Error::SandboxUnavailableWithReason(reason))
    );
    core.set_workspace_network_access(&owner, &"set-full".into(), &workspace, NetworkAccess::Full)
        .unwrap();
    let policy = core
        .workspace_execution(&owner, &workspace, Mode::Writable)
        .unwrap()
        .policy;
    assert!(policy.unavailable.is_some());
    assert_eq!(
        core.approve_weak_isolation(&owner, &"approve-full".into(), &workspace, &policy),
        Err(Error::SandboxUnavailable)
    );
    println!("{COMPLETED}");
}

/// Makes every later `seccomp(2)` call in this process and its children fail.
fn deny_new_seccomp_filters() -> io::Result<()> {
    let instruction = |code: u32, jt, jf, k| libc::sock_filter {
        code: code as u16,
        jt,
        jf,
        k,
    };
    let mut program = [
        // Load `seccomp_data.nr`.
        instruction(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, 0),
        instruction(
            libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
            0,
            1,
            libc::SYS_seccomp as u32,
        ),
        instruction(
            libc::BPF_RET | libc::BPF_K,
            0,
            0,
            libc::SECCOMP_RET_ERRNO | libc::EACCES as u32,
        ),
        instruction(libc::BPF_RET | libc::BPF_K, 0, 0, libc::SECCOMP_RET_ALLOW),
    ];
    let program = libc::sock_fprog {
        len: program.len() as u16,
        filter: program.as_mut_ptr(),
    };
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0
        || unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                libc::SECCOMP_FILTER_FLAG_TSYNC,
                &program,
            )
        } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Runs inside a job. It does nothing in an ordinary test run.
#[test]
fn linux_syscall_fixture() {
    let Ok(config) = fs::read(PROBE_CONFIG) else {
        return;
    };
    let port: Option<u32> = serde_json::from_slice(&config).unwrap();
    println!();
    let observe = |name: &str, value: String| println!("{OBSERVATION}{name}={value}");

    let status = fs::read_to_string("/proc/self/status").unwrap();
    for (name, field) in [
        ("no_new_privs", "NoNewPrivs:"),
        ("seccomp_mode", "Seccomp:"),
    ] {
        let value = status
            .lines()
            .find_map(|line| line.strip_prefix(field))
            .map_or("missing", str::trim);
        observe(name, value.to_owned());
    }

    let vsock = |kind: libc::c_int| {
        descriptor(unsafe { libc::syscall(libc::SYS_socket, libc::AF_VSOCK, kind, 0) })
    };
    observe("vsock_stream", vsock(libc::SOCK_STREAM));
    observe(
        "vsock_stream_flags",
        vsock(libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK),
    );
    observe("vsock_dgram", vsock(libc::SOCK_DGRAM));
    observe("vsock_seqpacket", vsock(libc::SOCK_SEQPACKET));
    // The kernel reads the address family as a 32-bit integer.
    #[cfg(target_pointer_width = "64")]
    observe(
        "vsock_upper_bits",
        descriptor(unsafe {
            libc::syscall(
                libc::SYS_socket,
                (1u64 << 32) | libc::AF_VSOCK as u64,
                libc::SOCK_STREAM,
                0,
            )
        }),
    );
    let mut pair = [0 as libc::c_int; 2];
    observe(
        "vsock_socketpair",
        call(unsafe {
            libc::syscall(
                libc::SYS_socketpair,
                libc::AF_VSOCK,
                libc::SOCK_STREAM,
                0,
                pair.as_mut_ptr(),
            )
        }),
    );
    if let Some(port) = port {
        if let Some(outcome) = vsock_connect_local(port) {
            observe("vsock_local_connect", outcome);
        }
    }

    let mut params = [0u32; IO_URING_PARAMS / 4];
    observe(
        "io_uring_setup",
        descriptor(unsafe { libc::syscall(libc::SYS_io_uring_setup, 4, params.as_mut_ptr()) }),
    );
    observe(
        "io_uring_enter",
        call(unsafe { libc::syscall(libc::SYS_io_uring_enter, -1, 0, 0, 0, 0usize, 0usize) }),
    );
    observe(
        "io_uring_register",
        call(unsafe { libc::syscall(libc::SYS_io_uring_register, -1, 0, 0usize, 0) }),
    );
    observe("request_key", request_missing_key(libc::SYS_request_key));

    #[cfg(target_arch = "x86_64")]
    {
        const X32: libc::c_long = 0x4000_0000;
        observe(
            "x32_vsock",
            descriptor(unsafe {
                libc::syscall(X32 | libc::SYS_socket, libc::AF_VSOCK, libc::SOCK_STREAM, 0)
            }),
        );
        let mut params = [0u32; IO_URING_PARAMS / 4];
        observe(
            "x32_io_uring_setup",
            descriptor(unsafe {
                libc::syscall(X32 | libc::SYS_io_uring_setup, 4, params.as_mut_ptr())
            }),
        );
        observe(
            "x32_request_key",
            request_missing_key(X32 | libc::SYS_request_key),
        );
        observe("i386_vsock", i386_vsock());
    }

    observe(
        "exec_child",
        python(
            r#"
import ctypes, errno, socket
try:
    socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM).close()
    vsock = "created"
except OSError as error:
    vsock = errno.errorcode.get(error.errno, str(error.errno))
libc = ctypes.CDLL(None, use_errno=True)
params = (ctypes.c_uint32 * 30)()
ring = libc.syscall(425, 4, ctypes.byref(params))
ring = "created" if ring >= 0 else errno.errorcode.get(ctypes.get_errno(), "unknown")
print(f"vsock={vsock} io_uring={ring}", end="")
"#,
            &[],
        ),
    );

    observe("inet4_tcp", text(tcp_loopback("127.0.0.1")));
    observe("inet4_tcp_child", text(tcp_loopback_from_child()));
    observe("inet4_udp", text(udp_loopback()));
    observe("inet6_tcp", text(tcp_loopback("::1")));
    observe("unix_socketpair", text(unix_pair()));
    observe("unix_path", text(unix_path()));
    observe(
        "netlink_route",
        descriptor(unsafe {
            libc::syscall(
                libc::SYS_socket,
                libc::AF_NETLINK,
                libc::SOCK_RAW,
                libc::NETLINK_ROUTE,
            )
        }),
    );
}

fn request_missing_key(number: libc::c_long) -> String {
    // A null callout limits request_key to lookup, even if the filter is absent.
    let description =
        std::ffi::CString::new(format!("toryo-test-missing-{}", process::id())).unwrap();
    call(unsafe {
        libc::syscall(
            number,
            c"user".as_ptr(),
            description.as_ptr(),
            std::ptr::null::<libc::c_char>(),
            0,
        )
    })
}

fn errno_name(error: &io::Error) -> String {
    let Some(code) = error.raw_os_error() else {
        return error.to_string();
    };
    [
        (libc::EPERM, "EPERM"),
        (libc::EACCES, "EACCES"),
        (libc::EBADF, "EBADF"),
        (libc::EINVAL, "EINVAL"),
        (libc::EFAULT, "EFAULT"),
        (libc::ENOSYS, "ENOSYS"),
        (libc::ENODEV, "ENODEV"),
        (libc::EOPNOTSUPP, "EOPNOTSUPP"),
        (libc::EAFNOSUPPORT, "EAFNOSUPPORT"),
        (libc::ESOCKTNOSUPPORT, "ESOCKTNOSUPPORT"),
        (libc::EADDRNOTAVAIL, "EADDRNOTAVAIL"),
        (libc::ECONNREFUSED, "ECONNREFUSED"),
        (libc::ECONNRESET, "ECONNRESET"),
        (libc::ETIMEDOUT, "ETIMEDOUT"),
    ]
    .iter()
    .find(|(value, _)| *value == code)
    .map_or_else(|| format!("errno {code}"), |(_, name)| (*name).to_owned())
}

/// Describes a call that returns a new descriptor, which is closed again.
fn descriptor(result: libc::c_long) -> String {
    if result < 0 {
        return errno_name(&io::Error::last_os_error());
    }
    drop(unsafe { OwnedFd::from_raw_fd(result as libc::c_int) });
    "created".into()
}

fn call(result: libc::c_long) -> String {
    if result < 0 {
        errno_name(&io::Error::last_os_error())
    } else {
        "succeeded".into()
    }
}

fn text(result: io::Result<()>) -> String {
    match result {
        Ok(()) => "ok".into(),
        Err(error) => errno_name(&error),
    }
}

const VMADDR_CID_LOCAL: u32 = 1;

fn vsock_address(port: u32) -> libc::sockaddr_vm {
    // All-zero bytes are a valid `sockaddr_vm`.
    let mut address: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
    address.svm_family = libc::AF_VSOCK as libc::sa_family_t;
    address.svm_cid = VMADDR_CID_LOCAL;
    address.svm_port = port;
    address
}

fn vsock_socket() -> io::Result<OwnedFd> {
    let fd = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn vsock_listener() -> io::Result<(OwnedFd, u32)> {
    let socket = vsock_socket()?;
    let mut address = vsock_address(u32::MAX);
    let mut length = std::mem::size_of_val(&address) as libc::socklen_t;
    let pointer = std::ptr::addr_of_mut!(address).cast::<libc::sockaddr>();
    if unsafe { libc::bind(socket.as_raw_fd(), pointer, length) } != 0
        || unsafe { libc::listen(socket.as_raw_fd(), 4) } != 0
        || unsafe { libc::getsockname(socket.as_raw_fd(), pointer, &mut length) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok((socket, address.svm_port))
}

/// Connects to the test's own listener, when a socket can be created at all.
fn vsock_connect_local(port: u32) -> Option<String> {
    let socket = vsock_socket().ok()?;
    let address = vsock_address(port);
    let result = unsafe {
        libc::connect(
            socket.as_raw_fd(),
            std::ptr::addr_of!(address).cast(),
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    Some(if result == 0 {
        "connected".into()
    } else {
        errno_name(&io::Error::last_os_error())
    })
}

/// Calls `socket(AF_VSOCK)` through the 32-bit x86 entry in a forked child.
#[cfg(target_arch = "x86_64")]
fn i386_vsock() -> String {
    const I386_SOCKET: i32 = 359;
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        let result: i32;
        // The child only issues system calls before exiting, and leaves no core
        // file when killed. `rbx` is restored because the compiler reserves it.
        unsafe {
            libc::prctl(libc::PR_SET_DUMPABLE, 0 as libc::c_ulong);
            std::arch::asm!(
                "xchg {domain}, rbx",
                "int 0x80",
                "xchg {domain}, rbx",
                domain = inout(reg) libc::AF_VSOCK as u64 => _,
                inlateout("eax") I386_SOCKET => result,
                in("ecx") libc::SOCK_STREAM,
                in("edx") 0,
                out("r8") _,
                out("r9") _,
                out("r10") _,
                out("r11") _,
            );
            libc::_exit(if result >= 0 { 0 } else { -result });
        }
    }
    if pid < 0 {
        return errno_name(&io::Error::last_os_error());
    }
    let mut status = 0;
    if unsafe { libc::waitpid(pid, &mut status, 0) } != pid {
        return errno_name(&io::Error::last_os_error());
    }
    if libc::WIFSIGNALED(status) {
        format!("killed by signal {}", libc::WTERMSIG(status))
    } else if libc::WEXITSTATUS(status) == 0 {
        "created".into()
    } else {
        errno_name(&io::Error::from_raw_os_error(libc::WEXITSTATUS(status)))
    }
}

fn python(script: &str, args: &[&str]) -> String {
    match process::Command::new("/usr/bin/python3")
        .args(["-IS", "-c", script])
        .args(args)
        .output()
    {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).into(),
        Ok(output) => format!(
            "{}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).replace('\n', " ")
        ),
        Err(error) => errno_name(&error),
    }
}

fn exchange(mut client: impl Read + Write, mut server: impl Read + Write) -> io::Result<()> {
    let mut bytes = [0; 4];
    client.write_all(b"ping")?;
    server.read_exact(&mut bytes)?;
    server.write_all(&bytes)?;
    client.read_exact(&mut bytes)?;
    if &bytes != b"ping" {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn tcp_loopback(host: &str) -> io::Result<()> {
    let listener = TcpListener::bind((host, 0))?;
    let client = TcpStream::connect_timeout(&listener.local_addr()?, Duration::from_secs(5))?;
    client.set_read_timeout(Some(Duration::from_secs(5)))?;
    let (server, _) = listener.accept()?;
    server.set_read_timeout(Some(Duration::from_secs(5)))?;
    exchange(client, server)
}

/// A listener in the job serves a separate program started by the job.
fn tcp_loopback_from_child() -> io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port().to_string();
    let mut child = process::Command::new("/usr/bin/python3")
        .args([
            "-IS",
            "-c",
            r#"
import socket, sys
with socket.create_connection(("127.0.0.1", int(sys.argv[1])), 5) as peer:
    peer.sendall(b"ping")
    assert peer.recv(4) == b"pong"
"#,
            &port,
        ])
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let served = loop {
        match listener.accept() {
            Ok((mut peer, _)) => {
                break (|| {
                    peer.set_nonblocking(false)?;
                    peer.set_read_timeout(Some(Duration::from_secs(5)))?;
                    let mut bytes = [0; 4];
                    peer.read_exact(&mut bytes)?;
                    peer.write_all(b"pong")
                })();
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline || child.try_wait()?.is_some() {
                    break Err(io::ErrorKind::TimedOut.into());
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => break Err(error),
        }
    };
    if served.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    served?;
    if !status.success() {
        return Err(io::Error::other(format!("client {status}")));
    }
    Ok(())
}

fn udp_loopback() -> io::Result<()> {
    let server = UdpSocket::bind(("127.0.0.1", 0))?;
    let client = UdpSocket::bind(("127.0.0.1", 0))?;
    server.set_read_timeout(Some(Duration::from_secs(5)))?;
    client.send_to(b"ping", server.local_addr()?)?;
    let mut bytes = [0; 4];
    let (length, _) = server.recv_from(&mut bytes)?;
    if &bytes[..length] != b"ping" {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn unix_pair() -> io::Result<()> {
    let (client, server) = UnixStream::pair()?;
    exchange(client, server)
}

fn unix_path() -> io::Result<()> {
    let path = "/tmp/syscall-probe.sock";
    let listener = UnixListener::bind(path)?;
    let client = UnixStream::connect(path)?;
    let (server, _) = listener.accept()?;
    let result = exchange(client, server);
    fs::remove_file(path)?;
    result
}
