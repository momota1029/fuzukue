use std::fs;
use std::path::Path;
use std::process;
use std::thread;
use std::time::{Duration, Instant};
use toryo_core::*;

mod common;
use common::{assert_log_references, job_dir};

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
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    repo(&root);
    let service = ToryoCore::with_components(
        temp.path().join("management"),
        std::sync::Arc::new(CopyBackend),
        std::sync::Arc::new(ProcessRunner),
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
    assert_eq!(
        service.open_workspace(&owner, &"open".into(), &ws),
        Err(Error::SandboxUnavailable)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn bubblewrap_isolates_jobs_and_keeps_only_committed_outputs() {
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
            .unwrap();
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
    if !service
        .isolation_capabilities()
        .supports_isolated_execution()
    {
        eprintln!("skipping real sandbox test because Bubblewrap is unavailable");
        return;
    }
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
    service.open_workspace(&owner, &"open".into(), &ws).unwrap();
    let outside = root.join("outside");
    symlink(other.join("source.txt"), &outside).unwrap();
    assert_eq!(
        service.observe_workspace(&owner, &ws),
        Err(Error::OutsideWorkspace)
    );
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
    assert_eq!(result(&service, &owner, &direct).end, JobEnd::Exit(0));
    assert_eq!(
        fs::read(job_dir(&management, &direct).join("stdout")).unwrap(),
        b"/workspace/nested\n"
    );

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
        if (printf x > source.txt) 2>/dev/null; then exit 41; fi
        if printenv TORYO_TEST_SANDBOX_CREDENTIAL; then exit 42; fi
        if test -r "$2/.git/fixture-credential"; then
            cat "$2/.git/fixture-credential" >&2
            exit 43
        fi
        printf isolated
        printf checked >&2
    "#,
        2_000,
    );
    let check = result(&service, &owner, &readonly);
    assert_eq!(check.end, JobEnd::Exit(0));
    assert_eq!(check.output, SavedOutput::None);
    assert_log_references(&check);
    let logs = job_dir(&management, &readonly);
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
    assert_eq!(written.end, JobEnd::Exit(0));
    assert_log_references(&written);
    let directory = job_dir(&management, &write);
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
    for (log, artifact) in ["stdout", "stderr"].into_iter().zip(written.artifacts) {
        assert!(fs::read(directory.join(log)).unwrap().is_empty());
        assert_eq!(artifact.size, 0);
    }
    assert_eq!(fs::read(root.join("source.txt")).unwrap(), b"original");
    assert_eq!(fs::read(other.join("source.txt")).unwrap(), b"original");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(fs::read(root.join(".git/HEAD")).unwrap(), head);

    let timeout = submit("timeout", Mode::ReadOnly, "sleep 30", 50);
    assert_eq!(result(&service, &owner, &timeout).end, JobEnd::TimedOut);

    let cancel = submit(
        "cancel-me",
        Mode::Writable,
        "sleep 30 & printf ready > marker; printf ready; wait",
        30_000,
    );
    wait(|| {
        fs::read_dir(management.join("jobs"))
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| fs::read(entry.path().join("stdout")).is_ok_and(|bytes| bytes == b"ready"))
            .then_some(())
    });
    service
        .cancel_job(&owner, &"cancel".into(), &cancel)
        .unwrap();
    let cancelled = result(&service, &owner, &cancel);
    assert_eq!(cancelled.end, JobEnd::Cancelled);
    assert!(cancelled.execution.unwrap().controls.iter().any(|report| {
        report.control == "process tree termination" && report.status == ControlStatus::Applied
    }));
    assert_eq!(
        fs::read(job_dir(&management, &cancel).join("output/marker")).unwrap(),
        b"ready"
    );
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
        Err(Error::SandboxUnavailable)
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
        Err(Error::SandboxUnavailable)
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
    let directory = job_dir(&management, &job);
    let pid = wait(|| {
        if let Ok(completed) = core.get_job_result(&owner, &job) {
            panic!(
                "fixture exited before descendant was observed: {:?}",
                completed.end
            );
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
    core.cancel_job(&owner, &"cancel".into(), &job).unwrap();
    wait(|| {
        let published = core.get_job_result(&owner, &job).is_ok();
        let stopped =
            unsafe { WaitForSingleObject(descendant.as_raw_handle(), 0) } == WAIT_OBJECT_0;
        assert!(
            !published || stopped,
            "result published while descendant was alive"
        );
        stopped.then_some(())
    });
    drop(descendant);
    let cancelled = result(&core, &owner, &job);
    assert_eq!(cancelled.end, JobEnd::Cancelled);
    let execution = cancelled.execution.unwrap();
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
            Err(Error::SandboxUnavailable)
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
