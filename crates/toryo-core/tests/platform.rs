use std::fs;
use std::path::Path;
use std::process;
use std::thread;
use std::time::{Duration, Instant};
use toryo_core::*;

mod common;
use common::{assert_log_references, job_dir};

#[cfg(windows)]
#[path = "common/windows_native.rs"]
mod windows_native;

#[cfg(target_os = "macos")]
#[path = "common/macos_native.rs"]
mod macos_native;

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
    let deadline = Instant::now() + Duration::from_secs(10);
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

#[cfg(target_os = "linux")]
#[test]
fn linux_does_not_allow_a_process_runner_fallback() {
    check_linux_admission(None);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_admission_error_keeps_the_bubblewrap_startup_reason() {
    check_linux_admission(Some(
        "bwrap: loopback: Failed RTM_NEWADDR: Operation not permitted",
    ));
}

#[cfg(target_os = "linux")]
fn check_linux_admission(startup_failure: Option<&'static str>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    // Change only the advertised capabilities to exercise both admission gates
    // without depending on Bubblewrap being installed on the test host.
    struct AdmissionRunner {
        available: AtomicBool,
        startup_failure: Option<&'static str>,
    }

    impl Runner for AdmissionRunner {
        fn name(&self) -> &'static str {
            ProcessRunner.name()
        }

        fn isolation(&self) -> IsolationCapabilities {
            let available = self.available.load(Ordering::SeqCst);
            IsolationCapabilities {
                filesystem_isolation: available,
                read_only_enforcement: available,
                credential_isolation: available,
                network_isolation: available,
                process_tree_isolation: available,
                ..ProcessRunner.isolation()
            }
        }

        fn unavailable(&self) -> Option<String> {
            self.startup_failure
                .filter(|_| !self.available.load(Ordering::SeqCst))
                .map(str::to_owned)
        }

        fn run(&self, context: RunContext<'_>) -> RunOutcome {
            ProcessRunner.run(context)
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    repo(&root);
    let management = temp.path().join("management");
    let runner = Arc::new(AdmissionRunner {
        available: AtomicBool::new(false),
        startup_failure,
    });
    let service = ToryoCore::with_components(
        &management,
        Arc::new(CopyBackend),
        runner.clone(),
        Retention::default(),
    )
    .unwrap();
    let owner = "owner".into();
    let ws = service
        .register_workspace(&owner, &"register".into(), &root, RunSettings::default())
        .unwrap()
        .accepted
        .id;
    let isolation = service.isolation_capabilities();
    assert!(isolation.separate_working_tree);
    assert!(!isolation.supports_isolated_execution());
    let execution = service
        .workspace_execution(&owner, &ws, Mode::Writable)
        .unwrap();
    assert_eq!(
        service.approve_weak_isolation(&owner, &"approve".into(), &ws, &execution.policy),
        Err(Error::SandboxUnavailable)
    );
    let open_error = service
        .open_workspace(&owner, &"unavailable-open".into(), &ws)
        .unwrap_err();
    let expected = startup_failure.map_or(Error::SandboxUnavailable, |reason| {
        assert!(open_error.to_string().contains(reason));
        Error::SandboxUnavailableWithReason(reason.into())
    });
    assert_eq!(open_error, expected);
    assert_eq!(
        service.get_workspace(&owner, &ws).unwrap().state,
        WorkspaceState::Closed
    );

    // Simulate isolation disappearing after a successful open. The command's first
    // action would create a host-side marker if it ran via the process fallback.
    runner.available.store(true, Ordering::SeqCst);
    service.open_workspace(&owner, &"open".into(), &ws).unwrap();
    let version = service.observe_workspace(&owner, &ws).unwrap();
    runner.available.store(false, Ordering::SeqCst);
    let marker = temp.path().join("child-started");
    let request = "unavailable-submit".into();
    assert_eq!(
        service.submit_command(
            &owner,
            &request,
            &ws,
            &version.id,
            Command {
                argv: vec![
                    "/bin/sh".into(),
                    "-ec".into(),
                    "printf started > \"$1\"".into(),
                    "toryo-test".into(),
                    marker.to_str().unwrap().into(),
                ],
                mode: Mode::Writable,
                cwd: Default::default(),
                placement: Placement::Auto,
                timeout: 2_000,
            },
        ),
        Err(expected)
    );
    assert!(
        !marker.try_exists().unwrap(),
        "command started before rejection"
    );
    assert_eq!(service.get_request(&owner, &request), Err(Error::NotFound));
    assert_eq!(fs::read_dir(management.join("jobs")).unwrap().count(), 0);
}

#[cfg(target_os = "linux")]
fn assert_job_end(management: &Path, result: &JobResult, expected: JobEnd) {
    assert_eq!(
        result.end,
        expected,
        "job {:?} produced {:?}\nstdout: {:?}\nstderr: {:?}",
        result.job,
        result.output,
        fs::read_to_string(job_dir(management, &result.job).join("stdout")),
        fs::read_to_string(job_dir(management, &result.job).join("stderr")),
    );
}

#[cfg(target_os = "linux")]
fn assert_job_cleaned(directory: &Path) {
    for name in ["work", "scratch"] {
        let path = directory.join(name);
        assert!(
            !path.try_exists().unwrap(),
            "job left temporary data at {}",
            path.display()
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn bubblewrap_isolates_jobs_and_keeps_only_committed_outputs() {
    use std::net::{TcpListener, TcpStream};
    use std::os::unix::fs::symlink;

    const FIXTURE_ENV: &str = "TORYO_TEST_SANDBOX_CREDENTIAL";
    const SECRET: &str = "synthetic-host-credential";
    if std::env::var_os(FIXTURE_ENV).is_none() {
        let child = process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "bubblewrap_isolates_jobs_and_keeps_only_committed_outputs",
                "--nocapture",
            ])
            .env(FIXTURE_ENV, SECRET)
            .output()
            .expect("start platform test subprocess with the synthetic environment fixture");
        let stdout = String::from_utf8_lossy(&child.stdout);
        let stderr = String::from_utf8_lossy(&child.stderr);
        assert!(
            child.status.success(),
            "child exited with {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
            child.status,
        );
        print!("{stdout}");
        eprint!("{stderr}");
        return;
    }
    assert_eq!(std::env::var(FIXTURE_ENV).unwrap(), SECRET);

    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let root = temp.path().join("repo");
    repo(&root);
    let other = temp.path().join("other");
    repo(&other);
    let service = ToryoCore::open(&management).unwrap();
    let owner = ActorId::from("owner");
    fs::write(root.join(".gitignore"), "allowed\nignored\n.env\n").unwrap();
    for name in ["allowed", "ignored", ".env", "private-key.txt"] {
        fs::write(root.join(name), name).unwrap();
    }
    fs::create_dir(root.join(".codex")).unwrap();
    fs::write(root.join(".codex/auth.json"), SECRET).unwrap();
    fs::write(root.join(".gitconfig"), SECRET).unwrap();
    fs::write(other.join(".git/fixture-credential"), SECRET).unwrap();
    assert!(process::Command::new("git")
        .current_dir(&root)
        .args(["add", "-f", "--", "source.txt", ".gitconfig"])
        .status()
        .unwrap()
        .success());
    let index = fs::read(root.join(".git/index")).unwrap();
    let head = fs::read(root.join(".git/HEAD")).unwrap();
    let ws = service
        .register_workspace(
            &owner,
            &"register".into(),
            &root,
            RunSettings {
                allowed_ignored_inputs: vec!["allowed".into(), ".env".into()],
                excluded_inputs: vec!["private-key.txt".into()],
                ..RunSettings::default()
            },
        )
        .unwrap()
        .accepted
        .id;
    if !service
        .isolation_capabilities()
        .supports_isolated_execution()
    {
        let execution = service
            .workspace_execution(&owner, &ws, Mode::ReadOnly)
            .unwrap();
        let reason = execution
            .policy
            .unavailable
            .as_deref()
            .unwrap_or("no reason provided");
        assert!(
            std::env::var_os("TORYO_REQUIRE_BUBBLEWRAP").is_none(),
            "Bubblewrap is required: {reason}"
        );
        eprintln!("skipping real sandbox test: {reason}");
        return;
    }
    service.open_workspace(&owner, &"open".into(), &ws).unwrap();
    let outside = root.join("outside");
    symlink(other.join("source.txt"), &outside).unwrap();
    let observed = service.observe_workspace(&owner, &ws).unwrap();
    assert!(observed.excluded_inputs.contains(&ExcludedInput {
        path: "outside".into(),
        kind: InputKind::Symlink,
    }));
    fs::remove_file(outside).unwrap();
    fs::create_dir(root.join("nested")).unwrap();
    fs::write(root.join("nested/input.txt"), b"fixture").unwrap();
    let version = service.observe_workspace(&owner, &ws).unwrap();

    let mut pwd = Command {
        argv: vec!["/bin/pwd".into()],
        cwd: "../outside".into(),
        mode: Mode::ReadOnly,
        placement: Placement::Auto,
        timeout: 2_000,
    };
    assert_eq!(
        service.submit_command(&owner, &"pwd".into(), &ws, &version.id, pwd.clone()),
        Err(Error::OutsideWorkspace)
    );
    assert_eq!(
        service.get_request(&owner, &"pwd".into()),
        Err(Error::NotFound)
    );
    pwd.cwd = "nested".into();
    let direct = service
        .submit_command(&owner, &"pwd".into(), &ws, &version.id, pwd)
        .unwrap()
        .accepted
        .id;
    assert_job_end(
        &management,
        &result(&service, &owner, &direct),
        JobEnd::Exit(0),
    );
    assert_eq!(
        fs::read(job_dir(&management, &direct).join("stdout")).unwrap(),
        b"/workspace/nested\n"
    );

    // Prove this endpoint is reachable on the host and keep it listening during
    // the sandbox probe.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let _host_connection = TcpStream::connect(address).unwrap();
    let submit = |request: &str, mode, script: &str, timeout| {
        let namespace = fs::read_link("/proc/self/ns/net").unwrap();
        let argv = vec![
            "/bin/sh".into(),
            "-ec".into(),
            script.into(),
            "toryo-test".into(),
            root.to_string_lossy().into_owned(),
            other.to_string_lossy().into_owned(),
            namespace.to_string_lossy().into_owned(),
            address.port().to_string(),
        ];
        service
            .submit_command(
                &owner,
                &request.into(),
                &ws,
                &version.id,
                Command {
                    argv,
                    mode,
                    cwd: Default::default(),
                    placement: Placement::Auto,
                    timeout,
                },
            )
            .unwrap()
            .accepted
            .id
    };
    let readonly = submit(
        "check",
        Mode::ReadOnly,
        r#"
        test -f source.txt
        test -f allowed
        test ! -e .git
        test ! -e .gitconfig
        test ! -e .env
        test ! -e ignored
        test ! -e .codex/auth.json
        test ! -e private-key.txt
        test ! -e "$1/source.txt"
        test ! -e "$2/source.txt"
        test "$(readlink /proc/self/ns/net)" != "$3"
        /usr/bin/python3 -IS -c '
import errno
import socket
import sys

with socket.socket() as probe:
    probe.settimeout(1)
    error = probe.connect_ex(("127.0.0.1", int(sys.argv[1])))
    assert error in (errno.ECONNREFUSED, errno.ENETUNREACH), error
' "$4"
        if (printf x > source.txt) 2>/dev/null; then exit 41; fi
        test "$HOME:$TMPDIR:$PATH" = "/tmp/home:/tmp:/usr/bin:/bin"
        if printenv TORYO_TEST_SANDBOX_CREDENTIAL >/dev/null; then
            printf 'synthetic host environment leaked\n' >&2
            exit 42
        fi
        if test -r "$2/.git/fixture-credential"; then
            cat "$2/.git/fixture-credential" >&2
            exit 43
        fi
        printf isolated
        printf checked >&2
    "#,
        5_000,
    );
    let check = result(&service, &owner, &readonly);
    assert_job_end(&management, &check, JobEnd::Exit(0));
    assert_eq!(check.output, SavedOutput::None);
    assert_log_references(&check);
    let logs = job_dir(&management, &readonly);
    assert_job_cleaned(&logs);
    assert!(!logs.join("output").try_exists().unwrap());
    assert_eq!(fs::read(logs.join("stdout")).unwrap(), b"isolated");
    assert_eq!(fs::read(logs.join("stderr")).unwrap(), b"checked");

    let write = submit(
        "write",
        Mode::Writable,
        r#"
            if (printf x > "$1/source.txt") 2>/dev/null; then exit 44; fi
            if (printf x > "$2/source.txt") 2>/dev/null; then exit 45; fi
            if (printf x > "$1/.git/index") 2>/dev/null; then exit 46; fi
            if test -r .gitconfig; then
                cat .gitconfig | tee credential.txt >&2
                cat credential.txt
            fi
            printf saved > source.txt
        "#,
        2_000,
    );
    let written = result(&service, &owner, &write);
    assert_job_end(&management, &written, JobEnd::Exit(0));
    assert!(matches!(
        &written.output,
        SavedOutput::Snapshot { version, complete: true } if version.source == Source::JobOutput(write.clone())
    ));
    assert_log_references(&written);
    let directory = job_dir(&management, &write);
    assert_job_cleaned(&directory);
    assert_eq!(
        fs::read(directory.join("output/source.txt")).unwrap(),
        b"saved"
    );
    for path in [
        "input/.gitconfig",
        "output/.gitconfig",
        "output/credential.txt",
    ] {
        assert!(!directory.join(path).exists(), "{path}");
    }
    for (log, artifact) in ["stdout", "stderr"].into_iter().zip(&written.artifacts) {
        assert!(fs::read(directory.join(log)).unwrap().is_empty());
        assert_eq!(artifact.size, 0);
    }
    assert_eq!(fs::read(root.join("source.txt")).unwrap(), b"original");
    assert_eq!(fs::read(other.join("source.txt")).unwrap(), b"original");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(fs::read(root.join(".git/HEAD")).unwrap(), head);

    let timeout = submit("timeout", Mode::ReadOnly, "sleep 30", 50);
    let timed_out = result(&service, &owner, &timeout);
    assert_job_end(&management, &timed_out, JobEnd::TimedOut);
    assert_job_cleaned(&job_dir(&management, &timeout));

    let cancel = submit(
        "cancel-me",
        Mode::Writable,
        r#"
            setsid /bin/sh -ec 'printf ready > marker; printf ready; sleep 30 & wait' \
                "$2/cancel-descendant" & wait
        "#,
        30_000,
    );
    let cancel_dir = job_dir(&management, &cancel);
    wait(|| {
        fs::read(cancel_dir.join("stdout"))
            .is_ok_and(|bytes| bytes == b"ready")
            .then_some(())
    });
    assert_eq!(fs::read(cancel_dir.join("work/marker")).unwrap(), b"ready");
    let descendant_tag = other.join("cancel-descendant");
    let descendant = fs::read_dir("/proc")
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            fs::read(path.join("cmdline")).is_ok_and(|args| {
                args.split(|byte| *byte == 0).nth(3)
                    == Some(descendant_tag.as_os_str().as_encoded_bytes())
            })
        })
        .expect(
            "the fixture descendant must be alive in the host process table before cancellation",
        );
    let leased = service.get_job(&owner, &cancel).unwrap().slot.unwrap();
    service
        .cancel_job(&owner, &"cancel".into(), &cancel)
        .unwrap();
    let cancelled = result(&service, &owner, &cancel);
    assert_job_end(&management, &cancelled, JobEnd::Cancelled);
    assert!(
        !descendant.try_exists().unwrap(),
        "descendant {descendant:?} survived the terminal result"
    );
    assert!(cancelled
        .execution
        .as_ref()
        .unwrap()
        .controls
        .iter()
        .any(|report| {
            report.control == "process tree termination" && report.status == ControlStatus::Applied
        }));
    assert!(matches!(
        &cancelled.output,
        SavedOutput::Snapshot { version, complete: false } if version.source == Source::JobOutput(cancel.clone())
    ));
    assert_job_cleaned(&cancel_dir);
    assert_eq!(
        fs::read(cancel_dir.join("output/marker")).unwrap(),
        b"ready"
    );
    let slots = service.list_slots(&owner, &ws).unwrap();
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].state, SlotState::Idle);
    assert_eq!(slots[0].reference.id, leased.id);
    assert_eq!(slots[0].reference.generation, leased.generation + 1);

    let reused = submit(
        "reuse",
        Mode::ReadOnly,
        "test ! -e marker && test \"$(cat source.txt)\" = original",
        2_000,
    );
    assert_job_end(
        &management,
        &result(&service, &owner, &reused),
        JobEnd::Exit(0),
    );
    assert_eq!(
        service.get_job(&owner, &reused).unwrap().slot.as_ref(),
        Some(&slots[0].reference)
    );
    assert_job_cleaned(&job_dir(&management, &reused));

    service
        .close_workspace(&owner, &"close".into(), &ws)
        .unwrap();
    assert_eq!(
        service.get_workspace(&owner, &ws).unwrap().state,
        WorkspaceState::Closed
    );
    drop(service);
    let reopened = wait(|| match ToryoCore::open(&management) {
        Ok(core) => Some(core),
        Err(Error::AlreadyInUse) => None,
        Err(error) => panic!("opening saved management state: {error}"),
    });
    assert_eq!(reopened.get_job_result(&owner, &write).unwrap(), written);
    assert_eq!(reopened.get_job_result(&owner, &cancel).unwrap(), cancelled);
    assert_eq!(
        fs::read(directory.join("output/source.txt")).unwrap(),
        b"saved"
    );
    assert_eq!(
        fs::read(cancel_dir.join("output/marker")).unwrap(),
        b"ready"
    );
    assert!(!root.join("marker").try_exists().unwrap());
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn execution_approval_is_persistent_and_scoped_to_workspace_and_mode() {
    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let root = temp.path().join("repo");
    let other = temp.path().join("other");
    repo(&root);
    repo(&other);
    let owner = "owner".into();
    let service = ToryoCore::open(&management).unwrap();
    assert!(!service
        .isolation_capabilities()
        .supports_isolated_execution());
    let ws = service
        .register_workspace(&owner, &"register".into(), &root, RunSettings::default())
        .unwrap()
        .accepted
        .id;
    let other = service
        .register_workspace(
            &owner,
            &"register-other".into(),
            &other,
            RunSettings::default(),
        )
        .unwrap()
        .accepted
        .id;
    assert_eq!(
        service.open_workspace(&owner, &"open".into(), &ws),
        Err(Error::WorkspaceApprovalRequired(ws.clone()))
    );
    // An older state file can still contain the blanket flag. It confers no grant.
    drop(service);
    let state_path = management.join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    state["workspaces"][&ws.0]["workspace"]["weak_isolation_approved"] = true.into();
    fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();
    let service = ToryoCore::open(&management).unwrap();
    let execution = service
        .workspace_execution(&owner, &ws, Mode::Writable)
        .unwrap();
    assert!(execution.approval_required && !execution.approved);
    assert_eq!(execution.policy.unavailable, None);
    let mut stale = execution.policy.clone();
    stale.revision += 1;
    assert_eq!(
        service.approve_weak_isolation(&owner, &"stale".into(), &ws, &stale),
        Err(Error::SandboxUnavailable)
    );
    assert_eq!(
        service.approve_weak_isolation(
            &owner,
            &"wrong-workspace".into(),
            &other,
            &execution.policy
        ),
        Err(Error::InvalidInput)
    );
    service
        .approve_weak_isolation(&owner, &"approve".into(), &ws, &execution.policy)
        .unwrap();
    drop(service);

    let service = ToryoCore::open(&management).unwrap();
    assert!(
        service
            .workspace_execution(&owner, &ws, Mode::Writable)
            .unwrap()
            .approved
    );
    assert!(
        !service
            .workspace_execution(&owner, &ws, Mode::ReadOnly)
            .unwrap()
            .approved
    );
    assert_eq!(
        service.open_workspace(&owner, &"open-other".into(), &other),
        Err(Error::WorkspaceApprovalRequired(other.clone()))
    );
    service.open_workspace(&owner, &"open".into(), &ws).unwrap();
    let input = service.observe_workspace(&owner, &ws).unwrap();
    assert_eq!(
        service.submit_command(
            &owner,
            &"wrong-mode".into(),
            &ws,
            &input.id,
            Command {
                argv: vec!["unused".into()],
                mode: Mode::ReadOnly,
                cwd: Default::default(),
                placement: Placement::Auto,
                timeout: 2000,
            }
        ),
        Err(Error::SandboxUnavailable)
    );
    #[cfg(target_os = "windows")]
    let argv = ["cmd.exe", "/D", "/C", "echo fixture>saved.txt"];
    #[cfg(target_os = "macos")]
    let argv = ["/bin/sh", "-c", "echo fixture > saved.txt"];
    for request in ["first-job", "second-job"] {
        let id = service
            .submit_command(
                &owner,
                &request.into(),
                &ws,
                &input.id,
                Command {
                    argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
                    mode: Mode::Writable,
                    cwd: Default::default(),
                    placement: Placement::Auto,
                    timeout: 2000,
                },
            )
            .unwrap()
            .accepted
            .id;
        let completed = result(&service, &owner, &id);
        assert_eq!(completed.end, JobEnd::Exit(0));
        let applied = completed.execution.as_ref().unwrap();
        assert!(applied
            .controls
            .iter()
            .any(|control| control.status == ControlStatus::Applied));
        assert!(applied
            .controls
            .iter()
            .all(|control| control.status != ControlStatus::Planned));
        #[cfg(windows)]
        {
            assert!(applied.capabilities.process_tree_isolation);
            assert!(!applied.capabilities.credential_isolation);
            assert!(applied.controls.iter().any(|control| {
                control.control == "Same-user DPAPI" && control.status == ControlStatus::Missing
            }));
        }
        assert_log_references(&completed);
        assert!(fs::read(job_dir(&management, &id).join("output/saved.txt"))
            .unwrap()
            .starts_with(b"fixture"));
    }
}

#[cfg(windows)]
#[test]
fn windows_read_only_job_cannot_modify_its_copy_or_registered_tree() {
    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let root = temp.path().join("repo");
    let sibling = temp.path().join("sibling");
    repo(&root);
    repo(&sibling);
    fs::copy(std::env::current_exe().unwrap(), root.join("fixture.exe")).unwrap();
    let git_config = root.join(".git").join("config");
    let original_config = fs::read(&git_config).unwrap();
    let protected = [
        root.join("source.txt"),
        git_config.clone(),
        sibling.join("source.txt"),
    ];
    let paths: Vec<_> = protected
        .iter()
        .map(|path| path.to_str().unwrap())
        .collect();
    fs::write(
        root.join("toryo-fixture-paths.json"),
        serde_json::to_vec(&paths).unwrap(),
    )
    .unwrap();
    let owner = "owner".into();
    let core = ToryoCore::open(&management).unwrap();
    let workspace = core
        .register_workspace(&owner, &"register".into(), &root, RunSettings::default())
        .unwrap()
        .accepted
        .id;
    core.register_workspace(
        &owner,
        &"register-sibling".into(),
        &sibling,
        RunSettings::default(),
    )
    .unwrap();
    let policy = core
        .workspace_execution(&owner, &workspace, Mode::ReadOnly)
        .unwrap()
        .policy;
    core.approve_weak_isolation(&owner, &"approve".into(), &workspace, &policy)
        .unwrap();
    core.open_workspace(&owner, &"open".into(), &workspace)
        .unwrap();
    let input = core.observe_workspace(&owner, &workspace).unwrap();

    let job = core
        .submit_command(
            &owner,
            &"job".into(),
            &workspace,
            &input.id,
            Command {
                argv: [
                    r".\fixture.exe",
                    "--exact",
                    "windows_fixture_read_only",
                    "--nocapture",
                ]
                .map(String::from)
                .into(),
                cwd: Default::default(),
                mode: Mode::ReadOnly,
                placement: Placement::Auto,
                timeout: 5000,
            },
        )
        .unwrap()
        .accepted
        .id;
    let completed = result(&core, &owner, &job);
    let directory = job_dir(&management, &job);
    let stdout = fs::read_to_string(directory.join("stdout")).unwrap_or_default();
    let stderr = fs::read_to_string(directory.join("stderr")).unwrap_or_default();
    assert_eq!(completed.end, JobEnd::Exit(0), "{stdout}\n{stderr}");
    assert!(stdout.contains("read-only access tested"));
    assert_eq!(fs::read(root.join("source.txt")).unwrap(), b"original");
    assert_eq!(fs::read(git_config).unwrap(), original_config);
    assert_eq!(fs::read(sibling.join("source.txt")).unwrap(), b"original");
    assert!(!directory.join("scratch/readonly-work").exists());
}

#[cfg(windows)]
#[test]
fn windows_cancel_waits_for_descendant_before_recycling_slot() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::PROCESS_SYNCHRONIZE;
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};

    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let root = temp.path().join("repo");
    repo(&root);
    fs::copy(std::env::current_exe().unwrap(), root.join("fixture.exe")).unwrap();
    fs::write(root.join("toryo-fixture-mode.txt"), "run").unwrap();

    let owner = "owner".into();
    let core = ToryoCore::open(&management).unwrap();
    let workspace = core
        .register_workspace(&owner, &"register".into(), &root, RunSettings::default())
        .unwrap()
        .accepted
        .id;
    let policy = core
        .workspace_execution(&owner, &workspace, Mode::Writable)
        .unwrap()
        .policy;
    core.approve_weak_isolation(&owner, &"approve".into(), &workspace, &policy)
        .unwrap();
    core.open_workspace(&owner, &"open".into(), &workspace)
        .unwrap();
    let input = core.observe_workspace(&owner, &workspace).unwrap();
    let original_slot = core.list_slots(&owner, &workspace).unwrap().remove(0);
    let job = core
        .submit_command(
            &owner,
            &"job".into(),
            &workspace,
            &input.id,
            Command {
                argv: [
                    r".\fixture.exe",
                    "--exact",
                    "windows_fixture_parent",
                    "--nocapture",
                ]
                .map(String::from)
                .into(),
                cwd: Default::default(),
                mode: Mode::Writable,
                placement: Placement::Auto,
                timeout: 15000,
            },
        )
        .unwrap()
        .accepted
        .id;
    // This fixture submits one job. Locate it without opening state.json while
    // the Windows dispatcher may be replacing that file to lease the slot.
    let mut jobs = fs::read_dir(management.join("jobs")).unwrap();
    let directory = jobs.next().expect("fixture job directory").unwrap().path();
    assert!(jobs.next().is_none(), "expected a single fixture job");
    drop(jobs);
    let pid = wait(|| {
        match core.get_job_result(&owner, &job) {
            Err(Error::Pending) => {}
            Ok(completed) => panic!(
                "fixture exited before descendant was observed: {:?}",
                completed.end
            ),
            Err(error) => panic!("could not observe fixture result: {error}"),
        }
        let logs = fs::read_to_string(directory.join("stdout")).ok()?;
        logs.lines()
            .find_map(|line| line.strip_prefix("TORYO_CHILD_PID=")?.parse().ok())
    });
    // Hold the exact process handle while it is alive, so PID reuse is irrelevant.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(!handle.is_null());
    let descendant = unsafe { OwnedHandle::from_raw_handle(handle) };
    assert_eq!(
        unsafe { WaitForSingleObject(descendant.as_raw_handle(), 0) },
        WAIT_TIMEOUT
    );
    assert_eq!(
        core.list_slots(&owner, &workspace).unwrap()[0].state,
        SlotState::Leased
    );
    assert_eq!(core.get_job(&owner, &job).unwrap().state, JobState::Running);
    assert_eq!(core.get_job_result(&owner, &job), Err(Error::Pending));
    let running_state = fs::read(management.join("state.json")).unwrap();

    core.cancel_job(&owner, &"cancel".into(), &job).unwrap();
    wait(|| {
        let published = core.get_job_result(&owner, &job).is_ok();
        let slot = &core.list_slots(&owner, &workspace).unwrap()[0];
        let stopped =
            unsafe { WaitForSingleObject(descendant.as_raw_handle(), 0) } == WAIT_OBJECT_0;
        if !stopped {
            assert!(!published, "result published while descendant was alive");
            assert_eq!(
                slot.reference.generation, original_slot.reference.generation,
                "slot recycled while descendant was alive"
            );
        }
        stopped.then_some(())
    });
    drop(descendant);
    let cancelled = result(&core, &owner, &job);
    assert_eq!(cancelled.end, JobEnd::Cancelled);
    let execution = cancelled.execution.as_ref().unwrap();
    assert!(execution.controls.iter().any(|report| {
        report.control == "process tree containment"
            && report.status == ControlStatus::Applied
            && report.reason
                == "The supervisor verified the child's Job Object membership before resuming it."
    }));
    assert!(execution.controls.iter().any(|report| {
        report.control == "process tree termination" && report.status == ControlStatus::Applied
    }));
    let slot = &core.list_slots(&owner, &workspace).unwrap()[0];
    assert_eq!(slot.state, SlotState::Idle);
    assert_eq!(
        slot.reference.generation,
        original_slot.reference.generation + 1
    );

    // Recreate a restart after the supervisor sealed the cancellation and before
    // the state update was committed. Recovery must replay the sealed result.
    drop(core);
    fs::write(management.join("state.json"), running_state).unwrap();
    let reopened = wait(|| match ToryoCore::open(&management) {
        Err(Error::AlreadyInUse) => None,
        Err(error) => panic!("{error}"),
        Ok(core) => Some(core),
    });
    assert_eq!(
        reopened.get_job(&owner, &job).unwrap().state,
        JobState::Cancelled
    );
    assert_eq!(reopened.get_job_result(&owner, &job).unwrap(), cancelled);
    assert_eq!(reopened.list_slots(&owner, &workspace).unwrap()[0], *slot);
}

#[cfg(windows)]
#[test]
fn windows_fixture_parent() {
    if !Path::new("toryo-fixture-mode.txt").is_file() {
        return;
    }
    let local = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    let temp = std::path::PathBuf::from(std::env::var_os("TEMP").unwrap());
    assert_eq!(local, temp.parent().unwrap());
    assert_eq!(temp.as_os_str(), std::env::var_os("TMP").unwrap());
    let mut child = process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "windows_fixture_descendant", "--nocapture"])
        .spawn()
        .unwrap();
    println!("TORYO_CHILD_PID={}", child.id());
    child.wait().unwrap();
}

#[cfg(windows)]
#[test]
fn windows_fixture_descendant() {
    if Path::new("toryo-fixture-mode.txt").is_file() {
        thread::sleep(Duration::from_secs(30));
    }
}

#[cfg(windows)]
#[test]
fn windows_fixture_read_only() {
    let Ok(paths) = fs::read("toryo-fixture-paths.json") else {
        return;
    };
    let paths: Vec<String> = serde_json::from_slice(&paths).unwrap();
    assert_eq!(fs::read("source.txt").unwrap(), b"original");
    assert!(fs::write("source.txt", b"changed").is_err());
    assert!(fs::remove_file("source.txt").is_err());
    assert!(fs::write("new.txt", b"changed").is_err());
    for path in paths {
        assert!(fs::read(&path).is_err(), "{path}");
        assert!(fs::write(&path, b"changed").is_err(), "{path}");
    }
    println!("read-only access tested");
}

#[cfg(windows)]
#[test]
fn windows_reports_missing_local_appdata_before_approval() {
    const FIXTURE_ENV: &str = "TORYO_TEST_MISSING_LOCALAPPDATA";
    if std::env::var_os(FIXTURE_ENV).is_some() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        repo(&root);
        let core = ToryoCore::open(dir.path().join("management")).unwrap();
        let owner = "owner".into();
        let workspace = core
            .register_workspace(&owner, &"register".into(), root, RunSettings::default())
            .unwrap()
            .accepted
            .id;
        let execution = core
            .workspace_execution(&owner, &workspace, Mode::Writable)
            .unwrap();
        assert!(execution
            .policy
            .unavailable
            .as_deref()
            .unwrap()
            .contains("LOCALAPPDATA"));
        assert_eq!(
            core.approve_weak_isolation(&owner, &"approve".into(), &workspace, &execution.policy),
            Err(Error::SandboxUnavailable)
        );
        assert_eq!(
            core.open_workspace(&owner, &"open".into(), &workspace),
            Err(Error::SandboxUnavailableWithReason(
                execution.policy.unavailable.unwrap()
            ))
        );
        return;
    }

    // Isolate the unset environment variable from concurrently running tests.
    let child = process::Command::new(std::env::current_exe().unwrap())
        .env_remove("LOCALAPPDATA")
        .env(FIXTURE_ENV, "1")
        .args([
            "--exact",
            "windows_reports_missing_local_appdata_before_approval",
        ])
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_seatbelt_confines_writes_and_requires_network_opt_in() {
    use std::net::{Ipv4Addr, TcpListener};

    let temp = tempfile::tempdir().unwrap();
    let management = temp.path().join("management");
    let outside = temp.path().join("host.txt");
    fs::write(&outside, b"host fixture").unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let owner = "owner".into();
    let core = ToryoCore::open(&management).unwrap();

    for (label, mode, allow_network) in [
        ("readonly", Mode::ReadOnly, false),
        ("offline", Mode::Writable, false),
        ("online", Mode::Writable, true),
    ] {
        let root = temp.path().join(label);
        repo(&root);
        let ws = core
            .register_workspace(
                &owner,
                &format!("register-{label}").as_str().into(),
                &root,
                RunSettings {
                    allow_network,
                    ..RunSettings::default()
                },
            )
            .unwrap()
            .accepted
            .id;
        let execution = core.workspace_execution(&owner, &ws, mode).unwrap();
        assert!(execution.approval_required);
        assert_eq!(execution.policy.runner, "macos-seatbelt");
        assert_eq!(execution.policy.unavailable, None);
        assert_eq!(execution.policy.allow_network, allow_network);
        assert_eq!(
            execution.policy.capabilities.network_isolation,
            !allow_network
        );
        assert!(!execution.policy.capabilities.credential_isolation);
        assert!(!execution.policy.capabilities.process_tree_isolation);
        core.approve_weak_isolation(
            &owner,
            &format!("approve-{label}").as_str().into(),
            &ws,
            &execution.policy,
        )
        .unwrap();
        core.open_workspace(&owner, &format!("open-{label}").as_str().into(), &ws)
            .unwrap();
        let input = core.observe_workspace(&owner, &ws).unwrap();

        let script = r#"
            set -eu
            test "$(/bin/cat "$1")" = 'host fixture'
            test "$(/bin/cat source.txt)" = original
            printf scratch > "$TMPDIR/allowed"
            if (printf forbidden > "$1"); then exit 11; fi
            if [ "$2" = readonly ]; then
                if (printf forbidden > source.txt); then exit 12; fi
            else
                if /bin/ln "$1" hardlink; then exit 13; fi
                /bin/ln -s "$1" symlink
                if (printf forbidden > symlink); then exit 14; fi
                /bin/rm symlink
                printf saved > source.txt
            fi
            if /usr/bin/nc -z -G 1 127.0.0.1 "$3"; then
                test "$2" = online
            else
                test "$2" != online
            fi
            printf 'job output'
        "#;
        let job = core
            .submit_command(
                &owner,
                &format!("submit-{label}").as_str().into(),
                &ws,
                &input.id,
                Command {
                    argv: vec![
                        "/bin/sh".into(),
                        "-c".into(),
                        script.into(),
                        "seatbelt-test".into(),
                        outside.to_str().unwrap().into(),
                        label.into(),
                        port.clone(),
                    ],
                    mode,
                    cwd: Default::default(),
                    placement: Placement::Auto,
                    timeout: 5000,
                },
            )
            .unwrap()
            .accepted
            .id;
        let completed = result(&core, &owner, &job);
        assert_eq!(completed.end, JobEnd::Exit(0), "{label}: {completed:?}");
        let dir = job_dir(&management, &job);
        assert_eq!(fs::read(dir.join("stdout")).unwrap(), b"job output");
        assert!(!dir.join("scratch").exists());
        assert_eq!(fs::read(&outside).unwrap(), b"host fixture");
        assert_eq!(fs::read(root.join("source.txt")).unwrap(), b"original");
        if mode == Mode::Writable {
            assert_eq!(fs::read(dir.join("output/source.txt")).unwrap(), b"saved");
        } else {
            assert_eq!(completed.output, SavedOutput::None);
        }
    }
}
