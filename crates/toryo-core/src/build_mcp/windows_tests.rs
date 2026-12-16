use super::*;
use std::fs;
use std::path::{Path, PathBuf};

fn workspace(core: &ToryoCore, project: &Path) -> WorkspaceId {
    fs::create_dir(project).unwrap();
    let status = std::process::Command::new("git.exe")
        .args(["init", "--quiet"])
        .current_dir(project)
        .status()
        .unwrap();
    assert!(status.success());
    core.register_workspace(
        &"owner".into(),
        &"register".into(),
        project,
        RunSettings::default(),
    )
    .unwrap()
    .accepted
    .id
}

fn policy(core: &ToryoCore, id: &WorkspaceId) -> WorkspaceExecution {
    core.workspace_execution(&"owner".into(), id, Mode::Writable)
        .unwrap()
}

#[test]
fn windows_shared_test_capabilities_match_owner_settings() {
    let root = tempfile::tempdir().unwrap();
    for (selected, expected) in [
        (None, WindowsTestRunner::Elevated),
        (
            Some(WindowsTestRunner::Unelevated),
            WindowsTestRunner::Unelevated,
        ),
        (
            Some(WindowsTestRunner::AppContainer),
            WindowsTestRunner::AppContainer,
        ),
    ] {
        let directory = tempfile::tempdir_in(root.path()).unwrap();
        let management = directory.path().join("management");
        let core = match selected {
            None => ToryoCore::open(management),
            Some(runner) => ToryoCore::open_with_windows_test_runner(management, runner),
        }
        .unwrap();
        let id = workspace(&core, &directory.path().join("repo"));
        let execution = policy(&core, &id);
        let capabilities = execution.windows_test_runner.unwrap();
        assert_eq!(capabilities.runner, expected);
        assert_eq!(
            capabilities.allow_network,
            expected != WindowsTestRunner::AppContainer
        );
        assert_eq!(
            capabilities.allow_local_connections,
            expected != WindowsTestRunner::AppContainer
        );
        assert_eq!(execution.policy.runner, "windows-appcontainer-job");
        assert!(!execution.policy.allow_network);
        assert!(!execution.policy.allow_local_connections);
        core.shutdown().unwrap();
    }
}

async fn invoke(tool: BuildTool) -> BuildReport {
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        "Bearer test-only".parse().unwrap(),
    );
    let response = handle(
        State(WorkerTools {
            inner: tool.inner.clone(),
            job: tool.entry.job.id.clone(),
            command: AgentInputId(1),
            build: Some(tool),
            bearer: "test-only".into(),
        }),
        headers,
        Json(json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "run_tests", "arguments": {}},
        })),
    )
    .await;
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    let result = &reply["result"];
    let report: BuildReport =
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["isError"], !report.passed);
    assert_eq!(
        report.windows_test_runner,
        Some(WindowsTestCapabilities {
            runner: WindowsTestRunner::Elevated,
            allow_network: true,
            allow_local_connections: true,
        })
    );
    report
}

#[tokio::test]
#[ignore = "requires native Codex elevated Windows sandbox already set up and TORYO_TEST_CARGO pointing to cargo.exe"]
async fn native_codex_runs_configured_cargo_checks_and_tests() {
    let local = std::env::var_os("LOCALAPPDATA").unwrap();
    let root = tempfile::Builder::new()
        .prefix("toryo-codex-test-")
        .tempdir_in(local)
        .unwrap();
    let cargo = PathBuf::from(std::env::var_os("TORYO_TEST_CARGO").unwrap());
    assert!(cargo.is_absolute() && cargo.is_file());
    let core = ToryoCore::open(root.path().join("management")).unwrap();
    let ws = workspace(&core, &root.path().join("repo"));
    let actor = "owner".into();
    let execution = policy(&core, &ws);
    if execution.approval_required {
        core.approve_weak_isolation(&actor, &"approve".into(), &ws, &execution.policy)
            .unwrap();
    }
    core.open_workspace(&actor, &"open".into(), &ws).unwrap();
    let version = core.observe_workspace(&actor, &ws).unwrap();
    let test = TestSpec {
        argv: vec![],
        timeout: 60_000,
    };
    let entry = JobEntry {
        job: Job {
            id: "fixture".into(),
            ws,
            actor,
            input: version,
            placement: Placement::SharedBuild,
            slot: None,
            state: JobState::Running,
        },
        command: Command {
            argv: vec![],
            cwd: ".".into(),
            timeout: test.timeout,
            mode: Mode::Writable,
            placement: Placement::SharedBuild,
        },
        directory: "fixture".into(),
        skills: SkillSnapshot::default(),
        mcp: McpSnapshot::default(),
        agent: None,
        input_policy: 0,
        runner: None,
        boot_id: None,
        policy: None,
        result: None,
        work_activity_expires_at: None,
        work_activity_output_purged: false,
        worker_reports: Default::default(),
        progress: vec![],
    };
    let work = core.inner.store.job(&entry).join("work");
    fs::create_dir_all(work.join("src")).unwrap();
    fs::write(
        work.join("Cargo.toml"),
        "[package]\nname = 'toryo-fixture'\nversion = '0.1.0'\nedition = '2021'\n",
    )
    .unwrap();
    let mut tool = BuildTool {
        inner: core.inner.clone(),
        entry,
        test,
        stop: StopToken::default(),
        allow_network: false,
    };
    for (verb, input, expected) in [
        ("check", "#[test] fn fixture() { assert_eq!(2+2, 4); }", 0),
        ("test", "#[test] fn fixture() { assert_eq!(2+2, 4); }", 0),
        ("test", "#[test] fn fixture() { assert_eq!(2+2, 5); }", 101),
        ("check", "pub fn fixture() -> u32 { \"wrong type\" }", 101),
    ] {
        fs::write(work.join("src").join("lib.rs"), input).unwrap();
        tool.test.argv = vec![
            cargo.to_str().unwrap().to_owned(),
            verb.into(),
            "--offline".into(),
        ];
        let report = invoke(tool.clone()).await;
        assert_eq!(report.outcome, format!("Exit({expected})"), "{report:?}");
        assert!(report.log_directory.join("stdout").is_file());
        assert!(report.log_directory.join("stderr").is_file());
        assert!(!report.stderr.is_empty());
        if verb == "test" {
            assert!(report.stdout.contains("test result:"));
        }
        assert!(!work.join("target").exists());
        println!("cargo {verb} --offline returned {expected}");
    }
    verify_cancel_and_timeout(&mut tool, &work).await;
    core.shutdown().unwrap();
    drop(tool);
    drop(core);
    root.close().unwrap();
}

async fn verify_cancel_and_timeout(tool: &mut BuildTool, work: &Path) {
    let powershell = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    fs::write(
        work.join("child.ps1"),
        r#"param($Probe, $Port)
$ErrorActionPreference = 'Stop'
$socket = [Net.Sockets.TcpClient]::new('127.0.0.1', [int]$Port)
$socket.Dispose()
$child = Start-Process -PassThru -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList '-NoProfile -NonInteractive -Command "Start-Sleep -Seconds 20"'
[Console]::WriteLine("$Probe $PID $($child.Id)")
[Console]::Out.Flush()
Start-Sleep -Seconds 20
"#,
    )
    .unwrap();
    let logs = work.parent().unwrap().join("tests");
    for (name, outcome) in [
        ("cancel-probe", "Stopped { started: true }"),
        ("timeout-probe", "TimedOut"),
    ] {
        tool.test = TestSpec {
            argv: vec![
                powershell.to_str().unwrap().into(),
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-File".into(),
                "child.ps1".into(),
                name.into(),
                listener.local_addr().unwrap().port().to_string(),
            ],
            timeout: 10_000,
        };
        tool.stop = StopToken::default();
        let probe = tokio::spawn(invoke(tool.clone()));
        if name == "cancel-probe" {
            // Wait for the sandboxed parent to connect to the listener and report
            // that it spawned a child before cancelling the actual test call.
            let _ = tokio::time::timeout(Duration::from_secs(9), async {
                loop {
                    let started = fs::read_dir(&logs).unwrap().flatten().any(|entry| {
                        fs::read_to_string(entry.path().join("stdout"))
                            .is_ok_and(|stdout| stdout.contains(name))
                    });
                    if started || probe.is_finished() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
            })
            .await;
            tool.stop.request(StopReason::Cancel);
        }
        let report = probe.await.unwrap();
        assert_eq!(report.outcome, outcome, "{report:?}");
        let pids: Vec<u32> = report
            .stdout
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap_or_else(|| {
                panic!("process and loopback probe did not reach readiness: {report:?}")
            })
            .split_whitespace()
            .map(|pid| pid.parse::<u32>().unwrap())
            .collect();
        let [parent, child] = pids.as_slice() else {
            panic!("expected both parent and child PIDs: {pids:?}");
        };
        let pid_check = format!(
            "if (Get-Process -Id {parent},{child} -ErrorAction SilentlyContinue) {{ exit 1 }}"
        );
        let status = std::process::Command::new(&powershell)
            .args(["-NoProfile", "-NonInteractive", "-Command", &pid_check])
            .status()
            .unwrap();
        assert!(
            status.success(),
            "{name} left PID {parent} or {child} running"
        );
        println!("{name} reached loopback and stopped both processes");
    }
}
