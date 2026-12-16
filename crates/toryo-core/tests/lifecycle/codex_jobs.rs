use super::{open, owner, register, repo, Controlled, WAIT};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tokio::time::timeout;
use toryo_core::local::{AgentCall, LocalServer, Request, Response};
use toryo_core::*;
use fuzukue_server_protocol::negotiation::{Hello, DURABLE_REPLAY};

fn setup(root: &Path, adapter: CodexAdapter, retention: Retention) -> (ToryoCore, AgentRequest) {
    let workspace = root.join("workspace");
    repo(&workspace);
    let (sender, _receiver) = mpsc::channel();
    let core = ToryoCore::with_codex_adapter(
        root.join("management"),
        Arc::new(CopyBackend),
        Arc::new(Controlled(sender)),
        retention,
        adapter,
    )
    .unwrap();
    let workspace = register(&core, &workspace, "register", 1);
    open(&core, &workspace, "open");
    let snapshot = core.observe_workspace(&owner(), &workspace).unwrap().id;
    let input = AgentRequest {
        workspace,
        snapshot,
        adapter: AgentAdapter::Codex,
        model: "ordinary".into(),
        instruction: "ask".into(),
        commit_message: None,
        todo_title: None,
        attachments: Vec::new(),
        developer_instructions: None,
        effort: None,
        mcp_tools: None,
        mcp_auto_approve: Vec::new(),
        plan: false,
        codex_approval: None,
        claude_prompts: false,
        claude_manual: false,
        fast: false,
        permissions: grant(Mode::Writable),
    };
    (core, input)
}

fn fixture(root: &Path) -> CodexAdapter {
    let executable = root.join("codex-fixture");
    fs::write(&executable, include_str!("codex_fixture.py")).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    CodexAdapter::new(executable).with_developer_instructions("Toryo fixture host instruction")
}

fn grant(mode: Mode) -> AgentPermissions {
    AgentPermissions {
        mode,
        allow_network: false,
    }
}

async fn event(events: &mut AgentSubscription) -> AgentProgress {
    timeout(WAIT, events.next())
        .await
        .unwrap()
        .unwrap()
        .expect("next agent event")
}

async fn question(events: &mut AgentSubscription) -> (EventCursor, AgentQuestion) {
    loop {
        let progress = event(events).await;
        if let AgentEvent::Question { question } = progress.event {
            return (progress.cursor, question);
        }
    }
}

async fn wait_for_fixture_turn(events: &mut AgentSubscription) {
    loop {
        if let AgentEvent::Native { method, details, .. } = event(events).await.event {
            if method == "item/agentMessage/delta" && details["delta"] == "waiting" {
                return;
            }
        }
    }
}

#[tokio::test]
async fn codex_steer_delivers_in_order_inside_one_running_turn() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "wait for steer".into();
    let session = CommandSession::new(core.clone(), owner());
    let job = session.submit_agent("live".into(), input).await.unwrap().accepted.id;
    let mut events = session.agent_events(job.clone(), None);
    wait_for_fixture_turn(&mut events).await;
    let mut accepted = Vec::new();
    for text in ["first", "second"] {
        let steer = AgentInput::Steer { text: text.into() };
        let receipt = session.send_agent_input(text.into(), job.clone(), steer.clone()).await.unwrap();
        assert_eq!(receipt, session.send_agent_input(text.into(), job.clone(), steer).await.unwrap());
        accepted.push(receipt.accepted.input);
    }
    let result = timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0), "{:?}", result.commands);
    assert_eq!(result.commands.len(), 1);
    let mut delivered = Vec::new();
    while let Some(item) = timeout(WAIT, events.next()).await.unwrap().unwrap() {
        if let AgentEvent::Input { input, delivery: InputDelivery::Delivered } = item.event {
            delivered.push(input);
        }
    }
    assert_eq!(delivered, accepted);
    core.shutdown().unwrap();
}

#[tokio::test]
async fn codex_steer_replays_only_a_definitely_rejected_input() {
    for text in ["fallback", "ambiguous", "cancel"] {
        let temp = tempfile::tempdir().unwrap();
        let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
        input.instruction = "wait for steer".into();
        let session = CommandSession::new(core.clone(), owner());
        let job = session.submit_agent("live".into(), input).await.unwrap().accepted.id;
        let mut events = session.agent_events(job.clone(), None);
        wait_for_fixture_turn(&mut events).await;
        let id = session.send_agent_input(
            "supplement".into(), job.clone(), AgentInput::Steer { text: text.into() },
        ).await.unwrap().accepted.input;
        if text == "cancel" {
            // The RPC was accepted, but the matching user item never came.
            wait_for_fixture_turn(&mut events).await;
            assert_eq!(session.agent_status(job.clone()).await.unwrap().inputs[&id], InputDelivery::Accepted);
            session.cancel("stop".into(), job.clone()).await.unwrap();
        }
        let result = timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();
        let status = session.agent_status(job).await.unwrap();
        if text == "fallback" {
            assert_eq!(result.job.end, JobEnd::Exit(0));
            assert_eq!(result.commands.len(), 2);
            assert_eq!(result.commands[1].command, id);
            assert_eq!(status.inputs[&id], InputDelivery::Delivered);
        } else {
            assert_eq!(result.commands.len(), 1);
            assert!(matches!(status.inputs[&id], InputDelivery::Undelivered { .. }));
            if text == "cancel" {
                assert_eq!(result.job.end, JobEnd::Cancelled);
            } else {
                assert_eq!(result.job.end, JobEnd::Exit(1));
                assert!(result.commands[0].reason.as_deref().unwrap().contains("not retried"));
            }
        }
        core.shutdown().unwrap();
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn codex_interrupted_conversation_resumes_or_starts_fresh_with_current_grants() {
    for available in [true, false] {
        let temp = tempfile::tempdir().unwrap();
        let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
        input.instruction = "wait with recovery evidence".into();
        input.developer_instructions = Some("Scoped job rules".into());
        input.mcp_tools = Some(vec!["fs_read".into()]);
        input.mcp_auto_approve = vec!["fs_read".into()];
        let session = CommandSession::new(core.clone(), owner());
        let previous = session
            .submit_agent_scoped("previous".into(), input.clone(), AgentMcpConnection {
                url: "http://127.0.0.1:1234/mcp?job=fixture".into(),
                bearer: "fixture-secret".into(),
            })
            .await
            .unwrap()
            .accepted
            .id;
        wait_for_fixture_turn(&mut session.agent_events(previous.clone(), None)).await;
        core.shutdown().unwrap();
        assert_eq!(session.agent_result(previous.clone()).await.unwrap().job.end, JobEnd::Interrupted);
        drop(session);
        drop(core);

        let (sender, _receiver) = mpsc::channel();
        let management = temp.path().join("management");
        let core = ToryoCore::with_codex_adapter(
            &management,
            Arc::new(CopyBackend),
            Arc::new(Controlled(sender)),
            Retention::default(),
            fixture(temp.path()),
        )
        .unwrap();
        open(&core, &input.workspace, "reopen");
        input.instruction = "new task after investigation".into();
        input.developer_instructions = Some(if available {
            "Available recovery conversation".into()
        } else {
            "Missing recovery conversation".into()
        });
        input.permissions = grant(Mode::ReadOnly);
        input.mcp_tools = None;
        input.mcp_auto_approve.clear();
        let session = CommandSession::new(core.clone(), owner());
        let job = session.submit_agent("next".into(), input).await.unwrap().accepted.id;
        let result = timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();
        assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
        assert_eq!(result.commands.len(), 1);
        assert_eq!(result.commands[0].permissions.permissions, grant(Mode::ReadOnly));

        let mut events = session.agent_events(job.clone(), None);
        let mut recovery_events = Vec::new();
        let mut text = Vec::new();
        while let Some(item) = timeout(WAIT, events.next()).await.unwrap().unwrap() {
            if let AgentEvent::Native { method, details, .. } = item.event {
                match method.as_str() {
                    "toryo/conversation_recovery" => recovery_events.push(details),
                    "item/agentMessage/delta" => text.push(details["delta"].clone()),
                    _ => {}
                }
            }
        }
        assert_eq!(text, [serde_json::json!("new task after investigation")]);
        assert_eq!(recovery_events.len(), 1);
        let recovery = &recovery_events[0];
        assert_eq!(recovery["interruptedJob"], previous.0);
        assert_eq!(recovery["outcome"], if available { "resumed" } else { "fresh" });
        if !available {
            assert!(recovery["reason"].as_str().unwrap().contains("could not resume"));
        }
        let saved = fs::read_to_string(management.join("state.json")).unwrap();
        assert!(!saved.contains("fixture-secret"));
        assert!(!saved.contains("127.0.0.1:1234"));
        let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            saved["jobs"][&job.0]["agent"]["codex_thread_id"],
            if available { "thread" } else { "fresh-thread" }
        );
        core.shutdown().unwrap();
    }
}

#[tokio::test]
async fn codex_thread_id_is_saved_while_the_turn_is_running() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "wait for interrupt".into();
    let session = CommandSession::new(core.clone(), owner());
    let job = session
        .submit_agent("persist-thread".into(), input)
        .await
        .unwrap()
        .accepted
        .id;
    wait_for_fixture_turn(&mut session.agent_events(job.clone(), None)).await;
    let state: serde_json::Value = serde_json::from_reader(
        fs::File::open(temp.path().join("management/state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(state["jobs"][&job.0]["job"]["state"], "Running");
    assert_eq!(state["jobs"][&job.0]["agent"]["codex_thread_id"], "thread");
    session.cancel("cancel".into(), job).await.unwrap();
    core.shutdown().unwrap();
}

#[tokio::test]
async fn queue_retests_a_moved_target_and_retains_a_failed_trial() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    super::git(&root, &["branch", "integration"]);
    input.instruction = "queue fixture".into();
    let ws = input.workspace.clone();
    let session = CommandSession::new(core.clone(), owner());
    let job = session.submit_agent("implement".into(), input).await.unwrap().accepted.id;
    assert_eq!(session.agent_result(job.clone()).await.unwrap().job.end, JobEnd::Exit(0));
    let spec = TestSpec { argv: vec!["controlled".into()], timeout: 10000 };
    let queued = core.enqueue(&owner(), &job, "integration".into(), spec.clone()).unwrap();
    assert_eq!(queued, core.enqueue(&owner(), &job, "integration".into(), spec).unwrap());
    core.shutdown().unwrap();
    drop(session);
    drop(core);

    let (core, builds) = super::core(&temp.path().join("management"));
    open(&core, &ws, "reopen");
    let advance = || {
        let core = core.clone();
        let ws = ws.clone();
        std::thread::spawn(move || core.integrate_next(&owner(), &ws, "integration").unwrap().unwrap())
    };
    let first = advance();
    let build = builds.recv_timeout(WAIT).unwrap();
    assert_eq!(build.input, "original");
    assert_eq!(core.integrate_next(&owner(), &ws, "integration"), Err(Error::WorkspaceBusy));
    fs::write(root.join("source.txt"), "new target").unwrap();
    super::git(&root, &["-c", "user.name=Fixture", "-c", "user.email=fixture@localhost", "commit", "-qam", "external advance"]);
    super::git(&root, &["update-ref", "refs/heads/integration", "HEAD"]);
    build.finish.send(RunOutcome::Exit(0)).unwrap();
    let held = first.join().unwrap();
    assert_eq!(held.status, QueueStatus::Pending);
    assert!(held.attempts[0].test.as_ref().unwrap().passed);
    super::git(&root, &["diff", "--exit-code", "HEAD", "integration"]);

    let second = advance();
    let build = builds.recv_timeout(WAIT).unwrap();
    assert_eq!(build.input, "new target");
    build.finish.send(RunOutcome::Exit(1)).unwrap();
    let failed = second.join().unwrap();
    assert_eq!(failed.status, QueueStatus::Failed);
    assert_ne!(failed.attempts[0].base, failed.attempts[1].base);
    let last = &failed.attempts[1];
    assert!(!last.test.as_ref().unwrap().passed);
    assert!(last.log_directory.join("merge.stdout").is_file());
    super::git(&root, &["cat-file", "-e", &last.git.reference]);
    super::git(&root, &["diff", "--exit-code", "HEAD", "integration"]);
    assert_eq!(core.queue(&owner(), &ws, "integration").unwrap(), vec![failed]);
    core.shutdown().unwrap();
}

#[tokio::test]
async fn codex_job_replays_and_applies_reduced_permissions_at_the_next_command() {
    verify_reduced_permissions(AgentInput::Instruction {
        text: "check resumed permissions".into(),
    }).await;
}

#[tokio::test]
async fn codex_steer_cannot_bypass_questions_and_permission_changes() {
    verify_reduced_permissions(AgentInput::Steer {
        text: "check resumed permissions".into(),
    }).await;
}

async fn verify_reduced_permissions(followup_input: AgentInput) {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    let root = temp.path().join("workspace");
    fs::write(root.join("local.txt"), "staged").unwrap();
    super::git(&root, &["add", "local.txt"]);
    fs::write(root.join("local.txt"), "working").unwrap();
    let index = fs::read(root.join(".git/index")).unwrap();
    input.snapshot = core.observe_workspace(&owner(), &input.workspace).unwrap().id;
    input.model = "fast".into();
    input.fast = true;
    let session = CommandSession::new(core.clone(), owner());
    let request = "submit".into();
    let accepted = session.submit_agent(request, input.clone()).await.unwrap();
    let job = accepted.accepted.id.clone();
    let mut events = session.agent_events(job.clone(), None);
    assert_eq!(
        event(&mut events).await.event,
        AgentEvent::State {
            state: JobState::Queued,
            slot: None
        },
    );
    let (cursor, question) = question(&mut events).await;
    drop(events);
    let replay = session
        .submit_agent("submit".into(), input.clone())
        .await
        .unwrap();
    assert_eq!(accepted, replay);
    assert_eq!(
        session
            .submit_agent(
                "submit".into(),
                AgentRequest {
                    instruction: "different".into(),
                    ..input.clone()
                }
            )
            .await,
        Err(Error::RequestConflict)
    );
    assert_eq!(
        CommandSession::new(core.clone(), "another-actor".into())
            .agent_status(job.clone())
            .await,
        Err(Error::Forbidden)
    );

    let followup = session
        .send_agent_input("followup".into(), job.clone(), followup_input)
        .await
        .unwrap();
    let permissions = session
        .set_agent_permissions("reduce".into(), job.clone(), grant(Mode::ReadOnly))
        .await
        .unwrap()
        .accepted;
    let waiting = session.agent_status(job.clone()).await.unwrap();
    assert_eq!(waiting.running_command, Some(question.command));
    assert_eq!(
        waiting.running_permissions.unwrap().permissions,
        grant(Mode::Writable)
    );
    assert_eq!(waiting.questions, vec![question.clone()]);
    assert_eq!(
        waiting.inputs[&followup.accepted.input],
        InputDelivery::Accepted
    );
    let payload = AgentInput::Answer {
        question: question.id,
        answers: BTreeMap::from([("choice".into(), vec!["yes".into()])]),
    };
    let answer = session
        .send_agent_input("answer".into(), job.clone(), payload.clone())
        .await
        .unwrap();
    assert_eq!(
        session
            .send_agent_input("answer".into(), job.clone(), payload.clone())
            .await
            .unwrap(),
        answer
    );
    assert_eq!(
        session
            .send_agent_input("another-answer".into(), job.clone(), payload)
            .await,
        Err(Error::AgentQuestionClosed)
    );

    let outcome = timeout(WAIT, session.agent_result(job.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.job.end, JobEnd::Exit(0));
    assert_eq!(outcome.job.changed, Some(true));
    assert_eq!(outcome.outcome, Some(AgentOutcome::Changed));
    let published = core.agent_git_result(&owner(), &job).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        output.stdout
    };
    assert_eq!(
        git(&["show", &format!("{}:artifact.txt", published.reference)]),
        b"first-command"
    );
    assert_eq!(
        git(&["rev-parse", &published.reference]),
        git(&["rev-parse", &published.commit.0])
    );
    assert_eq!(
        git(&["rev-parse", &format!("{}^", published.commit.0)]),
        git(&["rev-parse", "HEAD"])
    );
    assert_eq!(git(&["show", &format!("{}:local.txt", published.reference)]), b"working");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(git(&["show", ":local.txt"]), b"staged");
    assert_eq!(fs::read(root.join("local.txt")).unwrap(), b"working");
    assert!(!root.join("artifact.txt").exists());
    assert_eq!(outcome.commands.len(), 2);
    assert_eq!(outcome.requested, input);
    assert_eq!(
        outcome.commands[0].permissions.permissions,
        grant(Mode::Writable)
    );
    assert_eq!(outcome.commands[1].permissions, permissions);
    for command in outcome.commands {
        assert_eq!(
            command.effective,
            EffectiveAgentSettings {
                model: Some("fixture-fast".into()),
                fast: None
            }
        );
    }
    let SavedOutput::Snapshot {
        version,
        complete: true,
    } = &outcome.job.output
    else {
        panic!("missing saved work");
    };
    assert_eq!(
        core.read_saved_file(&owner(), &version.id, Path::new("artifact.txt"))
            .unwrap(),
        b"first-command"
    );
    super::assert_log_references(&outcome.job);
    assert!(!temp.path().join("workspace/artifact.txt").exists());

    let mut events = session.agent_events(job.clone(), Some(cursor));
    let mut resumed = Vec::new();
    while let Some(progress) = events.next().await.unwrap() {
        assert_eq!(progress.cursor.0, cursor.0 + resumed.len() as u64 + 1);
        resumed.push(progress.event);
    }
    assert_eq!(
        resumed[0],
        AgentEvent::Input {
            input: followup.accepted.input,
            delivery: InputDelivery::Accepted
        }
    );
    assert!(resumed.contains(&AgentEvent::Input {
        input: answer.accepted.input,
        delivery: InputDelivery::Delivered
    }));
    assert!(matches!(
        resumed.last(),
        Some(AgentEvent::State {
            state: JobState::Succeeded,
            ..
        })
    ));
    assert_eq!(
        session
            .send_agent_input(
                "late".into(),
                job,
                AgentInput::Instruction {
                    text: "late".into()
                }
            )
            .await,
        Err(Error::AgentInputClosed)
    );
    core.shutdown().unwrap();
}

#[tokio::test]
async fn codex_scoped_mcp_is_transient_and_tool_limited() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "scoped".into();
    input.permissions = grant(Mode::ReadOnly);
    input.plan = true;
    input.developer_instructions = Some("Scoped job rules".into());
    input.mcp_tools = Some(vec!["fs_read".into()]);
    input.mcp_auto_approve = vec!["fs_read".into()];
    let connection = AgentMcpConnection {
        url: "http://127.0.0.1:1234/mcp?job=fixture".into(),
        bearer: "fixture-secret".into(),
    };
    let session = CommandSession::new(core.clone(), owner());
    let mut invalid_plan = input.clone();
    invalid_plan.permissions = grant(Mode::Writable);
    assert!(matches!(
        session.submit_agent_scoped("writable-plan".into(), invalid_plan, connection.clone()).await,
        Err(Error::InvalidInput)
    ));
    let mut excess = input.clone();
    excess.mcp_auto_approve.push("outside_ceiling".into());
    assert!(matches!(
        session.submit_agent_scoped("excess-approval".into(), excess, connection.clone()).await,
        Err(Error::InvalidInput)
    ));
    assert!(matches!(
        session.submit_agent("missing-connection".into(), input.clone()).await,
        Err(Error::InvalidInput)
    ));
    let mut bad = connection.clone();
    bad.url = "http://example.com/mcp".into();
    assert!(matches!(
        session.submit_agent_scoped("bad-connection".into(), input.clone(), bad).await,
        Err(Error::InvalidInput)
    ));
    let mut mismatched = connection.clone();
    mismatched.url = "http://127.0.0.1:1235/mcp?job=fixture".into();
    let rejected = session.submit_agent_scoped("bad-origin".into(), input.clone(), mismatched).await.unwrap().accepted.id;
    let rejected = timeout(WAIT, session.agent_result(rejected)).await.unwrap().unwrap();
    assert_eq!(rejected.job.end, JobEnd::StartFailed);
    assert!(rejected.commands[0].reason.as_deref().unwrap().contains("outside the Toryo job"));
    let job = session.submit_agent_scoped("scoped".into(), input, connection).await.unwrap().accepted.id;
    let result = timeout(WAIT, session.agent_result(job)).await.unwrap().unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0));
    assert!(!serde_json::to_string(&result).unwrap().contains("fixture-secret"));
    let state = fs::read_to_string(temp.path().join("management/state.json")).unwrap();
    assert!(!state.contains("fixture-secret"));
    assert!(!state.contains("127.0.0.1:1234"));
    core.shutdown().unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn codex_macos_mcp_fails_closed_before_input() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "must not reach Codex".into();
    input.permissions = grant(Mode::ReadOnly);
    let session = CommandSession::new(core.clone(), owner());
    let profile = temp.path().join("codex-fixture-profile");
    let invalid_config = "Codex did not provide a valid MCP registration map";
    let extra_server = "unexpected server count (2)";
    for (case, expected) in [
        ("missing-config", invalid_config),
        ("invalid-config", invalid_config),
        ("invalid-entry", invalid_config),
        ("config-error", invalid_config),
        ("exposed-tools", extra_server),
        ("tools-error", extra_server),
        ("enabled", extra_server),
        ("unregistered", extra_server),
        ("plugin", extra_server),
        ("environment", extra_server),
        ("resources", extra_server),
        ("paginated", "Codex MCP server list was incomplete"),
    ] {
        fs::write(&profile, case).unwrap();
        let job = session.submit_agent(case.into(), input.clone()).await.unwrap().accepted.id;
        let result = timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();
        assert_eq!(result.job.end, JobEnd::StartFailed, "{case}: {result:?}");
        assert_eq!(result.commands.len(), 1, "{case}");
        let reason = result.commands[0].reason.as_deref().unwrap();
        assert!(reason.contains(expected), "{case}: {reason}");
        let persisted = serde_json::to_string(&result).unwrap();
        assert!(!persisted.contains("fixture-personal"), "{case}");
        let status = session.agent_status(job).await.unwrap();
        assert!(matches!(
            status.inputs.get(&result.commands[0].command),
            Some(InputDelivery::Undelivered { .. })
        ), "{case}: {:?}", status.inputs);
    }
    core.shutdown().unwrap();
}

#[tokio::test]
async fn codex_retries_before_input_with_only_granted_mcp_servers_enabled() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("fixture-personal-mcp"), "").unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "scoped".into();
    input.permissions = grant(Mode::ReadOnly);
    input.plan = true;
    input.developer_instructions = Some("Scoped job rules".into());
    input.mcp_tools = Some(vec!["fs_read".into()]);
    input.mcp_auto_approve = vec!["fs_read".into()];
    let connection = AgentMcpConnection {
        url: "http://127.0.0.1:1234/mcp?job=fixture".into(),
        bearer: "fixture-secret".into(),
    };
    let session = CommandSession::new(core.clone(), owner());
    let job = session
        .submit_agent_scoped("personal-mcp".into(), input, connection)
        .await
        .unwrap()
        .accepted
        .id;
    let result = timeout(WAIT, session.agent_result(job)).await.unwrap().unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0), "{:?}", result.commands);
    core.shutdown().unwrap();
}

#[tokio::test]
async fn codex_scoped_job_pins_skill_and_replays_only_the_same_selection() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "scoped with skill".into();
    input.permissions = grant(Mode::ReadOnly);
    input.plan = true;
    input.developer_instructions = Some("Scoped job rules".into());
    input.mcp_tools = Some(vec!["fs_read".into()]);
    input.mcp_auto_approve = vec!["fs_read".into()];
    let connection = AgentMcpConnection {
        url: "http://127.0.0.1:1234/mcp?job=fixture".into(),
        bearer: "fixture-secret".into(),
    };
    let content = "Read the pinned fixture.";
    let skill = PinnedSkill {
        extension_id: "fixture".into(),
        distribution_version: "1".into(),
        distribution_digest: "fixture-distribution".into(),
        element_id: "smoke".into(),
        content: content.into(),
        content_sha256: PinnedSkill::hash_content(content),
    };
    let mut invalid = serde_json::to_value(&skill).unwrap();
    invalid["content"] = serde_json::json!("Modified without updating the digest");
    let invalid_call = serde_json::json!({
        "op": "submit_with_skills",
        "request": "pinned",
        "input": &input,
        "skills": {"skills": [invalid]},
        "connection": &connection,
    });
    assert!(serde_json::from_value::<AgentCall>(invalid_call).is_err());

    let submit = |skill| AgentCall::SubmitWithSkills {
        request: "pinned".into(),
        input: input.clone(),
        skills: SkillSnapshot::new(vec![skill]).unwrap(),
        connection: Some(connection.clone()),
    };
    let mut server = LocalServer::bind(core.clone(), owner()).unwrap();
    let endpoint = toryo_core::client::Endpoint::Unix(server.socket_path().to_owned());
    let key = server.enable_agent_access().unwrap().to_owned();
    let server = tokio::spawn(server.serve());
    let accepted = endpoint
        .agent_call(&key, submit(skill.clone()))
        .await
        .unwrap();
    let Response::Accepted(receipt) = &accepted else {
        panic!("expected an accepted job");
    };
    assert_eq!(
        endpoint.agent_call(&key, submit(skill.clone())).await.unwrap(),
        accepted
    );
    let mut different = skill;
    different.content = "A different valid revision.".into();
    different.content_sha256 = PinnedSkill::hash_content(&different.content);
    let error = endpoint.agent_call(&key, submit(different)).await.unwrap_err();
    assert_eq!(error.downcast_ref::<Error>(), Some(&Error::RequestConflict));

    let job = receipt.accepted.id.clone();
    let Response::AgentResult(result) = endpoint
        .agent_call(&key, AgentCall::Result { job })
        .await
        .unwrap()
    else {
        panic!("expected agent result");
    };
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
    assert_eq!(result.requested.instruction, input.instruction);
    let state = fs::read_to_string(temp.path().join("management/state.json")).unwrap();
    assert!(state.contains(content));
    assert!(!state.contains("fixture-secret"));
    assert!(!state.contains("127.0.0.1:1234"));

    server.abort();
    core.shutdown().unwrap();
}

#[tokio::test]
async fn develop_with_skills_pins_selection_and_test_for_replay() {
    let temp = tempfile::tempdir().unwrap();
    let (core, input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    let content = "Follow the development skill.";
    let skill = PinnedSkill {
        extension_id: "fixture".into(),
        distribution_version: "1".into(),
        distribution_digest: "fixture-distribution".into(),
        element_id: "development".into(),
        content: content.into(),
        content_sha256: PinnedSkill::hash_content(content),
    };
    let test = TestSpec { argv: vec!["true".into()], timeout: 10000 };
    let legacy = serde_json::json!({"op": "develop", "request": "legacy", "input": &input, "test": &test});
    assert!(matches!(serde_json::from_value::<AgentCall>(legacy).unwrap(), AgentCall::Develop { skills, .. } if skills.skills().is_empty()));
    let mut invalid = serde_json::to_value(&skill).unwrap();
    invalid["content"] = serde_json::json!("tampered");
    let bad = serde_json::json!({"op": "develop", "request": "bad", "input": &input, "test": &test, "skills": {"skills": [invalid]}});
    assert!(serde_json::from_value::<AgentCall>(bad).is_err());
    let submit = |skill: PinnedSkill, test: TestSpec| AgentCall::Develop {
        request: "develop-skill".into(),
        input: input.clone(),
        test,
        skills: SkillSnapshot::new(vec![skill]).unwrap(),
    };
    let mut server = LocalServer::bind(core.clone(), owner()).unwrap();
    let endpoint = toryo_core::client::Endpoint::Unix(server.socket_path().to_owned());
    let key = server.enable_agent_access().unwrap().to_owned();
    let server = tokio::spawn(server.serve());
    let accepted = endpoint.agent_call(&key, submit(skill.clone(), test.clone())).await.unwrap();
    assert_eq!(endpoint.agent_call(&key, submit(skill.clone(), test.clone())).await.unwrap(), accepted);
    let reconcile = |request: &str| AgentCall::ReconcileDevelopment {
        request: request.into(),
        input: input.clone(),
        test: test.clone(),
        skills: SkillSnapshot::new(vec![skill.clone()]).unwrap(),
        cancel_pending: true,
    };
    let toryo_core::local::Response::AgentSubmission(Some(found)) =
        endpoint.agent_call(&key, reconcile("develop-skill")).await.unwrap()
    else {
        panic!("expected the original development receipt");
    };
    let toryo_core::local::Response::Accepted(original) = accepted else {
        panic!("expected development receipt");
    };
    assert_eq!(found, original);
    assert!(matches!(endpoint.agent_call(&key, reconcile("cancelled-develop")).await.unwrap(),
        toryo_core::local::Response::AgentSubmission(None)));
    let AgentCall::ReconcileDevelopment { request, input: cancelled_input, test: cancelled_test, skills, .. } =
        reconcile("cancelled-develop")
    else {
        unreachable!();
    };
    let err = endpoint.agent_call(&key, AgentCall::Develop {
        request, input: cancelled_input, test: cancelled_test, skills,
    }).await.unwrap_err();
    assert_eq!(err.downcast_ref::<Error>(), Some(&Error::AgentInputClosed));
    let mut changed_skill = skill.clone();
    changed_skill.content = "Different skill".into();
    changed_skill.content_sha256 = PinnedSkill::hash_content(&changed_skill.content);
    let err = endpoint.agent_call(&key, submit(changed_skill, test.clone())).await.unwrap_err();
    assert_eq!(err.downcast_ref::<Error>(), Some(&Error::RequestConflict));
    let mut changed_test = test;
    changed_test.timeout += 1;
    let err = endpoint.agent_call(&key, submit(skill, changed_test)).await.unwrap_err();
    assert_eq!(err.downcast_ref::<Error>(), Some(&Error::RequestConflict));
    assert!(fs::read_to_string(temp.path().join("management/state.json")).unwrap().contains(content));
    server.abort();
    core.shutdown().unwrap();
}

#[tokio::test]
async fn writable_job_reports_unchanged_pinned_input() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    let root = temp.path().join("workspace");
    fs::write(root.join("local-input.txt"), "local uncommitted input").unwrap();
    input.snapshot = core.observe_workspace(&owner(), &input.workspace).unwrap().id;
    input.instruction = "read only".into();
    let session = CommandSession::new(core.clone(), owner());
    let job = session.submit_agent("unchanged".into(), input).await.unwrap().accepted.id;
    let result = timeout(WAIT, session.agent_result(job)).await.unwrap().unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
    assert_eq!(result.job.changed, Some(false));
    assert_eq!(result.outcome, Some(AgentOutcome::NoChange));
    core.shutdown().unwrap();
}

#[tokio::test]
async fn scoped_submission_reconciles_without_credentials_and_fences_cancelled_requests() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "scoped".into();
    input.permissions = grant(Mode::ReadOnly);
    input.plan = true;
    input.mcp_tools = Some(vec!["fs_read".into()]);
    input.mcp_auto_approve = vec!["fs_read".into()];
    let connection = AgentMcpConnection {
        url: "http://127.0.0.1:1234/mcp?job=fixture".into(),
        bearer: "fixture-secret".into(),
    };
    let session = CommandSession::new(core.clone(), owner());
    for (policy, instructions) in [
        (CodexApproval::Untrusted, "Untrusted scoped job rules"),
        (CodexApproval::ElicitationOnly, "Plan scoped job rules"),
    ] {
        input.codex_approval = Some(policy);
        input.developer_instructions = Some(instructions.into());
        let request = RequestId(instructions.into());
        assert_eq!(session.reconcile_agent_submission(request.clone(), input.clone(), false).await.unwrap(), None);
        let accepted = session.submit_agent_scoped(request.clone(), input.clone(), connection.clone()).await.unwrap();
        assert_eq!(session.reconcile_agent_submission(request.clone(), input.clone(), false).await.unwrap(), Some(accepted.clone()));
        assert_eq!(session.reconcile_agent_submission(request, input.clone(), true).await.unwrap(), Some(accepted.clone()));
        let result = timeout(WAIT, session.agent_result(accepted.accepted.id)).await.unwrap().unwrap();
        assert_eq!(result.job.end, JobEnd::Exit(0));
        assert_eq!(result.job.output, SavedOutput::None);
        assert_eq!(result.outcome, Some(AgentOutcome::NoChange));
    }
    let request = RequestId("cancelled-before-acceptance".into());
    assert_eq!(session.reconcile_agent_submission(request.clone(), input.clone(), true).await.unwrap(), None);
    assert_eq!(session.submit_agent_scoped(request.clone(), input.clone(), connection).await, Err(Error::AgentInputClosed));
    assert_eq!(session.reconcile_agent_submission(request.clone(), input.clone(), true).await.unwrap(), None);
    input.instruction.push_str(" changed");
    assert_eq!(session.reconcile_agent_submission(request, input, true).await, Err(Error::RequestConflict));
    core.shutdown().unwrap();
}

#[tokio::test]
async fn codex_effort_is_optional_checked_and_forwarded() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    let json = serde_json::to_value(&input).unwrap();
    assert!(json.get("effort").is_none());
    assert_eq!(serde_json::from_value::<AgentRequest>(json).unwrap(), input);

    let session = CommandSession::new(core.clone(), owner());
    assert_eq!(session.check_codex_settings("ordinary".into(), Some("high".into()), false).await.unwrap(), "fixture-ordinary");
    assert!(matches!(session.check_codex_settings("ordinary".into(), Some("unsupported".into()), false).await,
        Err(Error::AgentSettings(_))));
    input.effort = Some("unsupported".into());
    assert!(matches!(
        session.submit_agent("unsupported-effort".into(), input.clone()).await,
        Err(Error::AgentSettings(reason)) if reason.contains("does not support effort")
    ));
    assert_eq!(core.get_request(&owner(), &"unsupported-effort".into()), Err(Error::NotFound));

    input.effort = Some("high".into());
    input.instruction = "effort-high".into();
    let job = session.submit_agent("high-effort".into(), input).await.unwrap().accepted.id;
    let result = timeout(WAIT, session.agent_result(job)).await.unwrap().unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0));
    core.shutdown().unwrap();
}

#[tokio::test]
async fn codex_job_reports_native_failures_and_refuses_unsupported_settings() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    let session = CommandSession::new(core.clone(), owner());
    input.fast = true;
    input.model = "ordinary".into();
    assert!(matches!(
        session.submit_agent("unsupported".into(), input.clone()).await,
        Err(Error::AgentSettings(reason)) if reason.contains("does not advertise Fast")
    ));
    assert_eq!(
        core.get_request(&owner(), &"unsupported".into()),
        Err(Error::NotFound)
    );

    input.model = "missing".into();
    assert!(matches!(
        session.submit_agent("missing".into(), input.clone()).await,
        Err(Error::AgentSettings(reason)) if reason.contains("model missing is unavailable")
    ));

    for (model, fast, reason) in [
        ("bad-echo", false, "Codex did not confirm model bad-echo"),
        (
            "fast-bad-echo",
            true,
            "Codex did not acknowledge the requested service tier priority",
        ),
    ] {
        input.model = model.into();
        input.fast = fast;
        let job = session
            .submit_agent(model.into(), input.clone())
            .await
            .unwrap()
            .accepted
            .id;
        let result = timeout(WAIT, session.agent_result(job.clone()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.job.end, JobEnd::StartFailed);
        assert_eq!(result.requested, input);
        assert_eq!(
            result.commands[0].effective,
            EffectiveAgentSettings::default()
        );
        assert_eq!(result.commands[0].reason.as_deref(), Some(reason));
        assert!(matches!(
            session.agent_status(job).await.unwrap().inputs[&AgentInputId(1)],
            InputDelivery::Undelivered { .. }
        ));
    }

    input.fast = false;
    input.model = "ordinary".into();
    input.instruction = "fail".into();
    let job = session
        .submit_agent("failure".into(), input.clone())
        .await
        .unwrap()
        .accepted
        .id;
    let result = timeout(WAIT, session.agent_result(job))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(1));
    assert_eq!(
        result.commands[0].reason.as_deref(),
        Some("native turn failed")
    );
    assert_eq!(result.commands[0].effective.fast, None);

    input.instruction = "reroute".into();
    let job = session
        .submit_agent("reroute".into(), input.clone())
        .await
        .unwrap()
        .accepted
        .id;
    let result = timeout(WAIT, session.agent_result(job))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(1));
    assert_eq!(
        result.commands[0].effective.model.as_deref(),
        Some("fallback")
    );
    assert_eq!(result.commands[0].effective.fast, None);

    input.instruction = "disconnect".into();
    let job = session
        .submit_agent("disconnect".into(), input)
        .await
        .unwrap()
        .accepted
        .id;
    let result = timeout(WAIT, session.agent_result(job))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(1));
    assert_eq!(
        result.commands[0].reason.as_deref(),
        Some("Codex app-server closed stdout")
    );
    core.shutdown().unwrap();
}

#[tokio::test]
async fn codex_job_native_approval_and_cancel_use_their_own_routes() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    let session = CommandSession::new(core.clone(), owner());
    input.instruction = "approval".into();
    input.permissions.mode = Mode::ReadOnly;
    let job = session
        .submit_agent("approval-job".into(), input.clone())
        .await
        .unwrap()
        .accepted
        .id;
    let mut events = session.agent_events(job.clone(), None);
    let (_, approval_question) = question(&mut events).await;
    // Broadening the grant cannot upgrade the already running read-only turn.
    session
        .set_agent_permissions("broaden".into(), job.clone(), grant(Mode::Writable))
        .await
        .unwrap();
    assert_eq!(
        session
            .send_agent_input(
                "approve".into(),
                job.clone(),
                AgentInput::Approval {
                    question: approval_question.id,
                    approve: true
                }
            )
            .await,
        Err(Error::Forbidden)
    );
    session
        .send_agent_input(
            "deny".into(),
            job.clone(),
            AgentInput::Approval {
                question: approval_question.id,
                approve: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        timeout(WAIT, session.agent_result(job))
            .await
            .unwrap()
            .unwrap()
            .job
            .end,
        JobEnd::Exit(0)
    );

    input.instruction = "ask".into();
    input.permissions = grant(Mode::Writable);
    let job = session
        .submit_agent("cancel-job".into(), input)
        .await
        .unwrap()
        .accepted
        .id;
    let mut events = session.agent_events(job.clone(), None);
    let (_, pending_question) = question(&mut events).await;
    assert_eq!(pending_question.method, "item/tool/requestUserInput");
    let pending = session
        .send_agent_input(
            "queued".into(),
            job.clone(),
            AgentInput::Instruction {
                text: "late".into(),
            },
        )
        .await
        .unwrap();
    session.cancel("cancel".into(), job.clone()).await.unwrap();
    let result = timeout(WAIT, session.agent_result(job.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.job.end, JobEnd::Cancelled);
    assert_eq!(result.commands.len(), 1);
    assert_eq!(result.commands[0].end, JobEnd::Cancelled);
    let status = session.agent_status(job.clone()).await.unwrap();
    assert!(status.questions.is_empty());
    assert!(matches!(
        status.inputs[&pending.accepted.input],
        InputDelivery::Undelivered { .. }
    ));
    assert_eq!(session.agent_result(job).await.unwrap(), result);
    core.shutdown().unwrap();
}

#[tokio::test]
async fn codex_job_refuses_secret_questions_and_respects_native_approval_choices() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    let session = CommandSession::new(core.clone(), owner());

    input.instruction = "secret question".into();
    let job = session
        .submit_agent("secret".into(), input.clone())
        .await
        .unwrap()
        .accepted
        .id;
    let mut events = session.agent_events(job.clone(), None);
    loop {
        match event(&mut events).await.event {
            AgentEvent::Question { .. } => panic!("secret request reached the caller"),
            AgentEvent::Native {
                method, details, ..
            } if method == "item/tool/requestUserInput" => {
                assert_eq!(
                    details,
                    serde_json::json!({"reason": "Toryo cannot answer this native Codex request"})
                );
                break;
            }
            _ => {}
        }
    }
    assert_eq!(
        timeout(WAIT, session.agent_result(job))
            .await
            .unwrap()
            .unwrap()
            .job
            .end,
        JobEnd::Exit(0)
    );

    for (instruction, method, approve) in [
        (
            "restricted approval",
            "item/commandExecution/requestApproval",
            false,
        ),
        ("file approval", "item/fileChange/requestApproval", true),
        ("file rejection", "item/fileChange/requestApproval", false),
    ] {
        input.instruction = instruction.into();
        let job = session
            .submit_agent(instruction.into(), input.clone())
            .await
            .unwrap()
            .accepted
            .id;
        let mut events = session.agent_events(job.clone(), None);
        let (_, question) = question(&mut events).await;
        assert_eq!(question.method, method);
        if instruction == "restricted approval" {
            assert_eq!(
                session
                    .send_agent_input(
                        "unavailable-choice".into(),
                        job.clone(),
                        AgentInput::Approval {
                            question: question.id,
                            approve: true,
                        },
                    )
                    .await,
                Err(Error::InvalidInput)
            );
        }
        let response = session
            .send_agent_input(
                format!("{instruction} response").as_str().into(),
                job.clone(),
                AgentInput::Approval {
                    question: question.id,
                    approve,
                },
            )
            .await
            .unwrap();
        let result = timeout(WAIT, session.agent_result(job.clone()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.job.end, JobEnd::Exit(0));
        assert_eq!(result.job.changed, Some(approve));
        assert_eq!(
            session.agent_status(job).await.unwrap().inputs[&response.accepted.input],
            InputDelivery::Delivered
        );
    }
    core.shutdown().unwrap();
}

async fn connect(
    socket: &Path,
    request: Request,
) -> tokio::io::Lines<tokio::io::BufReader<tokio::net::UnixStream>> {
    connect_local(socket, request, false).await
}

async fn connect_local(
    socket: &Path,
    request: Request,
    negotiate: bool,
) -> tokio::io::Lines<tokio::io::BufReader<tokio::net::UnixStream>> {
    use tokio::io::{AsyncWriteExt, BufReader};
    let mut lines = tokio::io::AsyncBufReadExt::lines(BufReader::new(
        tokio::net::UnixStream::connect(socket).await.unwrap(),
    ));
    let greeting = timeout(WAIT, lines.next_line()).await.unwrap().unwrap().unwrap();
    #[derive(serde::Deserialize, Debug, Eq, PartialEq)]
    #[serde(tag = "type", content = "value", rename_all = "snake_case")]
    enum PreviousGreeting {
        Authenticated,
    }
    assert_eq!(
        serde_json::from_str::<PreviousGreeting>(&greeting).unwrap(),
        PreviousGreeting::Authenticated
    );
    if negotiate {
        let offer = Hello::local(&[DURABLE_REPLAY]);
        let mut hello = serde_json::to_vec(&Request::Hello { offer: offer.clone() }).unwrap();
        hello.push(b'\n');
        lines.get_mut().write_all(&hello).await.unwrap();
        let Response::HelloAck(ack) = response(&mut lines).await else {
            panic!("missing Toryo hello acknowledgement");
        };
        assert!(offer.accepts(&ack));
        assert!(ack.supports(DURABLE_REPLAY));
    }
    let mut message = serde_json::to_vec(&request).unwrap();
    message.push(b'\n');
    lines.get_mut().write_all(&message).await.unwrap();
    lines
}

async fn response(
    lines: &mut tokio::io::Lines<tokio::io::BufReader<tokio::net::UnixStream>>,
) -> Response {
    serde_json::from_str(
        &timeout(WAIT, lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn codex_job_standalone_owner_auth_reconnect_and_retention() {
    let temp = tempfile::tempdir().unwrap();
    let retention = Retention {
        results: Duration::from_secs(2),
        ..Retention::default()
    };
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), retention);
    input.instruction = "wait for interrupt".into();
    let mut server = LocalServer::bind(core.clone(), owner()).unwrap();
    let socket = server.socket_path().to_owned();
    let owner_key = server.enable_agent_access().unwrap().to_owned();
    let server = tokio::spawn(server.serve());
    let call = |call| Request::Agent {
        owner_key: owner_key.clone(),
        call,
    };
    let version = Request::OwnerCommand {
        owner_key: owner_key.clone(),
        command: Box::new(Request::ObserveWorkspace {
            workspace: input.workspace.clone(),
        }),
    };
    assert!(matches!(
        response(&mut connect(&socket, version).await).await,
        Response::Version(_)
    ));
    let submit = call(AgentCall::Submit {
        request: "submit".into(),
        input,
    });
    drop(connect(&socket, submit.clone()).await);
    let Response::Accepted(receipt) = response(&mut connect(&socket, submit.clone()).await).await
    else {
        panic!("missing receipt");
    };
    assert_eq!(
        response(&mut connect(&socket, submit).await).await,
        Response::Accepted(receipt.clone())
    );
    let job = receipt.accepted.id;
    let mut events = connect(
        &socket,
        call(AgentCall::Events {
            job: job.clone(),
            after: None,
        }),
    )
    .await;
    let Response::AgentProgress(progress) = response(&mut events).await else {
        panic!("missing event");
    };
    drop(events);
    let mut common = connect(
        &socket,
        call(AgentCall::CommonEvents { job: job.clone(), after: None }),
    ).await;
    let Response::CommonAgentProgress(normalized) = response(&mut common).await else {
        panic!("missing common event");
    };
    assert_eq!(normalized.cursor, progress.cursor);
    assert_eq!(normalized.event, CommonAgentEvent::from_agent(progress.event.clone()));
    assert_eq!(normalized.original, progress.event);
    drop(common);
    let mut events = connect_local(
        &socket,
        call(AgentCall::Events {
            job: job.clone(),
            after: Some(progress.cursor),
        }),
        true,
    )
    .await;
    let Response::AgentProgress(next) = response(&mut events).await else {
        panic!("missing resumed event");
    };
    assert_eq!(next.cursor.0, progress.cursor.0 + 1);
    use tokio::io::AsyncWriteExt;
    let acknowledgement = format!("{{\"op\":\"ack\",\"cursor\":{}}}\n", next.cursor.0);
    events.get_mut().write_all(acknowledgement.as_bytes()).await.unwrap();

    assert_eq!(
        response(
            &mut connect(
                &socket,
                Request::Agent {
                    owner_key: "bad".into(),
                    call: AgentCall::SetPermissions {
                        request: "denied".into(),
                        job: job.clone(),
                        permissions: grant(Mode::ReadOnly)
                    },
                }
            )
            .await
        )
        .await,
        Response::Error(Error::Forbidden)
    );
    assert_eq!(
        response(&mut connect(&socket, Request::Status { job: job.clone() }).await).await,
        Response::Error(Error::Forbidden)
    );
    let cancel = call(AgentCall::Cancel {
        request: "cancel".into(),
        job: job.clone(),
    });
    assert!(matches!(
        response(&mut connect(&socket, cancel).await).await,
        Response::Accepted(_)
    ));
    let result = call(AgentCall::Result { job: job.clone() });
    assert!(
        matches!(response(&mut connect(&socket, result.clone()).await).await,
        Response::AgentResult(result) if result.job.end == JobEnd::Cancelled)
    );
    while response(&mut events).await != Response::End {}
    assert_eq!(
        response(
            &mut connect(
                &socket,
                call(AgentCall::Events {
                    job: job.clone(),
                    after: Some(EventCursor(0))
                })
            )
            .await
        )
        .await,
        Response::Error(Error::InvalidCursor)
    );

    tokio::time::sleep(Duration::from_millis(2100)).await;
    assert_eq!(
        response(&mut connect(&socket, result).await).await,
        Response::Error(Error::ResultExpired)
    );
    assert_eq!(
        response(
            &mut connect(
                &socket,
                call(AgentCall::Events {
                    job: job.clone(),
                    after: Some(progress.cursor)
                })
            )
            .await
        )
        .await,
        Response::Error(Error::CursorExpired)
    );
    let mut expired = connect_local(
        &socket, call(AgentCall::Events { job: job.clone(), after: None }), true,
    ).await;
    let Response::CursorExpired(toryo_core::local::ReplaySnapshot::Agent(snapshot)) =
        response(&mut expired).await
    else {
        panic!("missing negotiated cursor expiry snapshot");
    };
    assert_eq!(snapshot.job.id, job);
    assert!(snapshot.job.state.is_terminal());
    let Response::AgentStatus(status) =
        response(&mut connect(&socket, call(AgentCall::Status { job: job.clone() })).await).await
    else {
        panic!("missing status");
    };
    assert_eq!(snapshot.cursor, status.cursor);
    assert_eq!(
        response(
            &mut connect(
                &socket,
                call(AgentCall::Events {
                    job,
                    after: Some(status.cursor)
                })
            )
            .await
        )
        .await,
        Response::End
    );
    server.abort();
    core.shutdown().unwrap();
}

#[tokio::test]
async fn negotiated_agent_replay_and_request_receipt_survive_core_restart() {
    let temp = tempfile::tempdir().unwrap();
    let retention = Retention::default();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), retention);
    input.instruction = "wait for interrupt".into();

    let mut server = LocalServer::bind(core.clone(), owner()).unwrap();
    let socket = server.socket_path().to_owned();
    let key = server.enable_agent_access().unwrap().to_owned();
    let task = tokio::spawn(server.serve());
    let submit = AgentCall::Submit { request: "replay-receipt".into(), input };
    let call = |call| Request::Agent { owner_key: key.clone(), call };
    let Response::Accepted(receipt) = response(&mut connect(&socket, call(submit.clone())).await).await else {
        panic!("missing acceptance");
    };
    let job = receipt.accepted.id.clone();
    let mut events = connect_local(&socket, call(AgentCall::Events { job: job.clone(), after: None }), true).await;
    let Response::AgentProgress(first) = response(&mut events).await else {
        panic!("missing event before restart");
    };
    drop(events);
    task.abort();
    task.await.unwrap_err();
    core.shutdown().unwrap();
    drop(core);

    let management = temp.path().join("management");
    // Aborted connection tasks and the dispatcher can still hold the core.
    // Keep the runtime free to finish dropping the connection tasks.
    let store = management.clone();
    tokio::task::spawn_blocking(move || super::wait_for_store_release(&store).unlock())
        .await
        .unwrap()
        .unwrap();

    let (sender, _receiver) = mpsc::channel();
    let core = ToryoCore::with_codex_adapter(
        management, Arc::new(CopyBackend), Arc::new(Controlled(sender)),
        retention, fixture(temp.path()),
    ).unwrap();
    let mut server = LocalServer::bind(core.clone(), owner()).unwrap();
    let socket = server.socket_path().to_owned();
    let key = server.enable_agent_access().unwrap().to_owned();
    let task = tokio::spawn(server.serve());
    let call = |call| Request::Agent { owner_key: key.clone(), call };
    let mut retry = connect_local(&socket, call(submit), true).await;
    assert_eq!(response(&mut retry).await, Response::Accepted(receipt));

    let mut events = connect_local(&socket, call(AgentCall::Events {
        job: job.clone(), after: Some(first.cursor),
    }), true).await;
    let mut cursor = first.cursor;
    loop {
        match response(&mut events).await {
            Response::AgentProgress(progress) => {
                assert_eq!(progress.cursor.0, cursor.0 + 1);
                cursor = progress.cursor;
            }
            Response::End => break,
            response => panic!("unexpected event: {response:?}"),
        }
    }
    assert!(cursor.0 > first.cursor.0);
    task.abort();
    task.await.unwrap_err();
    core.shutdown().unwrap();
}

#[tokio::test]
#[ignore = "requires an authenticated Codex CLI; makes two model requests"]
async fn codex_job_live_app_server_start_and_resume() {
    let temp = tempfile::tempdir().unwrap();
    let executable = std::env::var_os("TORYO_CODEX_SMOKE_BIN").map(PathBuf::from);
    let adapter = executable.map_or_else(CodexAdapter::default, CodexAdapter::new);
    let (core, mut input) = setup(temp.path(), adapter, Retention::default());
    input.model = std::env::var("TORYO_CODEX_SMOKE_MODEL").expect("choose a live test model");
    input.fast = std::env::var_os("TORYO_CODEX_SMOKE_FAST").is_some();
    input.instruction = "Reply with only FIRST. Do not use any tools.".into();
    let session = CommandSession::new(core.clone(), owner());
    let submitted = timeout(
        Duration::from_secs(15),
        session.submit_agent("live".into(), input.clone()),
    )
    .await
    .expect("live admission timed out");
    let job = submitted.unwrap().accepted.id;
    let mut events = session.agent_events(job.clone(), None);
    while !matches!(
        event(&mut events).await.event,
        AgentEvent::CommandStarted { .. }
    ) {}
    session
        .send_agent_input(
            "second".into(),
            job.clone(),
            AgentInput::Instruction {
                text: "Reply with only SECOND. Do not use any tools.".into(),
            },
        )
        .await
        .unwrap();
    session
        .set_agent_permissions("read-only".into(), job.clone(), grant(Mode::ReadOnly))
        .await
        .unwrap();
    let result = timeout(Duration::from_secs(30), session.agent_result(job.clone()))
        .await
        .expect("live turns timed out")
        .unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0), "{result:?}");
    assert_eq!(result.commands.len(), 2);
    assert_eq!(result.requested, input);
    assert_eq!(
        result.commands[0].permissions.permissions,
        grant(Mode::Writable)
    );
    assert_eq!(
        result.commands[1].permissions.permissions,
        grant(Mode::ReadOnly)
    );
    for command in result.commands {
        assert_eq!(
            command.effective.model.as_deref(),
            Some(input.model.as_str())
        );
        assert_eq!(command.effective.fast, None);
    }
    let mut replay = session.agent_events(job, None);
    let mut replies = Vec::new();
    while let Some(progress) = timeout(WAIT, replay.next()).await.unwrap().unwrap() {
        if let AgentEvent::Native {
            method, details, ..
        } = progress.event
        {
            if method == "item/completed" && details["item"]["type"] == "agentMessage" {
                replies.push(details["item"]["text"].as_str().unwrap().to_owned());
            }
        }
    }
    assert_eq!(replies, ["FIRST", "SECOND"]);
    core.shutdown().unwrap();
}

#[test]
fn explicit_model_is_persisted_and_part_of_replay_identity() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "wait for interrupt".into();
    let selection = AgentModel::legacy("ordinary");
    let request = RequestId("explicit-model".into());
    let submit = |selection| {
        core.submit_agent_model(
            &owner(), &request, input.clone(), selection,
            SkillSnapshot::default(), None,
        )
    };
    let accepted = submit(selection.clone()).unwrap();
    assert_eq!(accepted, submit(selection.clone()).unwrap());
    assert_eq!(
        submit(AgentModel::legacy("different")),
        Err(Error::RequestConflict)
    );
    let job = accepted.accepted.id;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let session = CommandSession::new(core.clone(), owner());
        wait_for_fixture_turn(&mut session.agent_events(job.clone(), None)).await;
        let state: serde_json::Value = serde_json::from_reader(
            fs::File::open(temp.path().join("management/state.json")).unwrap(),
        ).unwrap();
        assert_eq!(
            state["jobs"][&job.0]["agent"]["selection"],
            serde_json::to_value(selection).unwrap()
        );
        session.cancel("cancel-explicit".into(), job).await.unwrap();
    });
    core.shutdown().unwrap();
}

#[test]
fn openrouter_launch_uses_process_override_and_environment() {
    if std::env::var_os("TORYO_ROUTER_MOCK_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("codex_jobs::openrouter_launch_uses_process_override_and_environment")
            .env("TORYO_ROUTER_MOCK_CHILD", "1")
            .env("OPENROUTER_API_KEY", "synthetic-test-value")
            .env("OPENAI_API_KEY", "synthetic-test-value")
            .status().unwrap();
        assert!(status.success());
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "wait for interrupt".into();
    let selection = AgentModel {
        runtime: AgentRuntime::Codex,
        provider: ModelProvider::Openrouter,
        model: "vendor/mock-model".into(),
    };
    let accepted = core.submit_agent_model(
        &owner(), &RequestId("router".into()), input, selection,
        SkillSnapshot::default(), None,
    ).unwrap();
    let job = accepted.accepted.id;
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let session = CommandSession::new(core.clone(), owner());
        wait_for_fixture_turn(&mut session.agent_events(job.clone(), None)).await;
        session.cancel("cancel-router".into(), job).await.unwrap();
    });
    core.shutdown().unwrap();
}

#[test]
fn named_model_is_resolved_and_pinned_at_submission() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    input.instruction = "wait for interrupt".into();
    let models = AgentModels { models: BTreeMap::from([
        ("review".into(), AgentModel::legacy("ordinary")),
    ]) };
    core.configure_agent_models(models).unwrap();
    let request = RequestId("named-model".into());
    let accepted = core.submit_named_agent(
        &owner(), &request, input.clone(), "review", SkillSnapshot::default(), None,
    ).unwrap();
    core.configure_agent_models(AgentModels { models: BTreeMap::from([
        ("review".into(), AgentModel::legacy("other")),
    ]) }).unwrap();
    assert_eq!(core.submit_named_agent(
        &owner(), &request, input, "review", SkillSnapshot::default(), None,
    ), Err(Error::RequestConflict));
    let job = accepted.accepted.id;
    assert_eq!(core.agent_model(&owner(), &job).unwrap(), AgentModel::legacy("ordinary"));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let session = CommandSession::new(core.clone(), owner());
        wait_for_fixture_turn(&mut session.agent_events(job.clone(), None)).await;
        let state: serde_json::Value = serde_json::from_reader(
            fs::File::open(temp.path().join("management/state.json")).unwrap(),
        ).unwrap();
        assert_eq!(state["jobs"][&job.0]["agent"]["selection"]["model"], "ordinary");
        session.cancel("cancel-named".into(), job).await.unwrap();
    });
    core.shutdown().unwrap();
}


async fn wait_for_integration(
    core: &ToryoCore,
    job: &JobId,
    config: &IntegrationConfig,
    ready: impl Fn(&IntegrationReport) -> bool,
) -> IntegrationReport {
    timeout(WAIT, async {
        loop {
            let report = core.integration(&owner(), job, config.clone(), 0).unwrap();
            if ready(&report) {
                return report;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap()
}

#[tokio::test]
async fn integration_follows_completion_order_and_preserves_conflicting_result_after_restart() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    super::git(&root, &["branch", "-M", "main"]);
    super::git(&root, &["switch", "--detach"]);
    let ws = input.workspace.clone();
    let session = CommandSession::new(core.clone(), owner());
    input.instruction = "report integration result".into();
    let first = session.submit_agent("first".into(), input.clone()).await.unwrap().accepted.id;
    timeout(WAIT, session.agent_result(first.clone())).await.unwrap().unwrap();
    input.instruction = "report conflicting result".into();
    let second = session.submit_agent("second".into(), input).await.unwrap().accepted.id;
    timeout(WAIT, session.agent_result(second.clone())).await.unwrap().unwrap();
    let config = IntegrationConfig {
        test: Some(TestSpec { argv: vec!["controlled".into()], timeout: 10_000 }),
        ..Default::default()
    };
    // The second worker's stream caught up before the first worker's stream.
    assert_eq!(core.ordered_integration(&owner(), &second, config.clone(), 0, std::slice::from_ref(&first)),
        Err(Error::Pending));
    core.close_workspace(&owner(), &"close".into(), &ws).unwrap();
    // Simulate old senders enqueuing both results out of order while offline.
    for job in [&second, &first] {
        assert_eq!(core.integration(&owner(), job, config.clone(), 0).unwrap().state, IntegrationState::Pending);
    }
    core.shutdown().unwrap();
    drop(session);
    drop(core);

    let (core, builds) = super::core(&temp.path().join("management"));
    open(&core, &ws, "reopen");
    let build = builds.recv_timeout(WAIT).unwrap();
    let waiting = core.integration_status(&owner(), &second, 0).unwrap();
    assert_eq!(waiting.events.len(), 1);
    assert_eq!(waiting.events[0].kind, "integration.queued");
    build.finish.send(RunOutcome::Exit(0)).unwrap();
    let complete = |report: &IntegrationReport| report.state != IntegrationState::Pending;
    let promoted = wait_for_integration(&core, &first, &config, complete).await;
    let conflict = wait_for_integration(&core, &second, &config, complete).await;
    assert_eq!(promoted.state, IntegrationState::Promoted);
    assert_eq!(conflict.state, IntegrationState::Conflict);
    assert_eq!(conflict.conflicting_paths, ["candidate.txt"]);
    assert_eq!(git_text(&root, &["show", "main:candidate.txt"]), "worker change");
    let retained = conflict.bundle.unwrap().git;
    assert_eq!(git_text(&root, &["rev-parse", &retained.reference]), retained.commit.0);
    assert_eq!(git_text(&root, &["status", "--porcelain"]), "");
    assert!(!root.join(".git/MERGE_HEAD").exists());
    let snapshot = core.observe_promotion(&owner(), &first).unwrap();
    assert_eq!(snapshot.base_commit.unwrap().0, git_text(&root, &["rev-parse", "main"]));
    assert!(!root.join("candidate.txt").exists());
    assert!(builds.try_recv().is_err());
    core.shutdown().unwrap();
}

#[tokio::test]
async fn integration_preflight_preserves_dirty_index_and_reports_original_edits_separately() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    super::git(&root, &["branch", "-M", "main"]);
    fs::write(root.join("local.txt"), "base").unwrap();
    super::git(&root, &["add", "local.txt"]);
    super::git(&root, &["commit", "-qm", "local file"]);
    fs::write(root.join("local.txt"), "staged").unwrap();
    super::git(&root, &["add", "local.txt"]);
    fs::write(root.join("local.txt"), "unstaged").unwrap();
    let index = fs::read(root.join(".git/index")).unwrap();
    let mut config = IntegrationConfig {
        test: Some(TestSpec { argv: vec!["controlled".into()], timeout: 10_000 }),
        ..Default::default()
    };
    for checkout in [None, Some("main".into())] {
        config.checkout_branch = checkout;
        let warning = core.integration_preflight(&owner(), &input.workspace, &config).unwrap().unwrap();
        assert!(warning.contains("refs/heads/main") && warning.contains("uncommitted tracked changes"));
    }
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    input.snapshot = core.observe_workspace(&owner(), &input.workspace).unwrap().id;
    input.instruction = "report integration result".into();
    let session = CommandSession::new(core.clone(), owner());
    let job = session.submit_agent("dirty-input".into(), input).await.unwrap().accepted.id;
    timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();
    let git = core.agent_git_result(&owner(), &job).unwrap();
    assert_eq!(git.changed_paths, ["candidate.txt"]);
    assert_eq!(git.preexisting_paths, ["local.txt"]);
    let stopped = wait_for_integration(&core, &job, &config, |report| report.state != IntegrationState::Pending).await;
    assert_eq!(stopped.state, IntegrationState::NeedsUser);
    assert_eq!(git_text(&root, &["show", ":local.txt"]), "staged");
    assert_eq!(fs::read_to_string(root.join("local.txt")).unwrap(), "unstaged");
    core.shutdown().unwrap();
}

/// Run the normal desk flow, pausing the isolated test so that the owner's
/// checkout can change after the advisory preflight.
async fn checked_out_trial(
    temp: &Path,
    staging: Option<&str>,
    prepare: impl FnOnce(&Path),
    during_test: impl FnOnce(&Path),
) -> IntegrationReport {
    let root = temp.join("workspace");
    let (core, mut input) = setup(temp, fixture(temp), Retention::default());
    super::git(&root, &["branch", "-M", "main"]);
    let ws = input.workspace.clone();
    let session = CommandSession::new(core.clone(), owner());
    input.instruction = "report integration result".into();
    let job = session.submit_agent("checked-out".into(), input).await.unwrap().accepted.id;
    timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();
    prepare(&root);
    let config = IntegrationConfig {
        test: Some(TestSpec { argv: vec!["controlled".into()], timeout: 10_000 }),
        branch: staging.map(str::to_owned),
        ..Default::default()
    };
    assert_eq!(core.integration_preflight(&owner(), &ws, &config).unwrap(), None);
    core.close_workspace(&owner(), &"close".into(), &ws).unwrap();
    core.integration(&owner(), &job, config.clone(), 0).unwrap();
    core.shutdown().unwrap();
    drop(session);
    drop(core);

    let (core, builds) = super::core(&temp.join("management"));
    open(&core, &ws, "reopen");
    let build = builds.recv_timeout(WAIT).unwrap();
    during_test(&root);
    let before = git_text(&root, &["rev-parse", "main"]);
    build.finish.send(RunOutcome::Exit(0)).unwrap();
    let report = wait_for_integration(&core, &job, &config, |r| r.state != IntegrationState::Pending).await;
    if report.state == IntegrationState::NeedsUser {
        assert_eq!(git_text(&root, &["rev-parse", "main"]), before);
        let result = &report.bundle.as_ref().unwrap().git;
        assert_eq!(git_text(&root, &["rev-parse", &result.reference]), result.commit.0);
    }
    assert!(!root.join(".git/index.lock").exists());
    core.shutdown().unwrap();
    report
}

#[tokio::test]
async fn checked_out_main_advances_and_preserves_untracked_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let report = checked_out_trial(temp.path(), None, |_| {}, |root| {
        fs::write(root.join("local.txt"), "keep").unwrap();
    }).await;
    assert_eq!(report.state, IntegrationState::Promoted, "{:?}", report.events.last());
    assert_eq!(git_text(&root, &["branch", "--show-current"]), "main");
    assert_eq!(git_text(&root, &["rev-parse", "HEAD"]), report.bundle.unwrap().git.commit.0);
    assert_eq!(fs::read_to_string(root.join("candidate.txt")).unwrap(), "worker change");
    assert_eq!(fs::read_to_string(root.join("local.txt")).unwrap(), "keep");
    assert_eq!(git_text(&root, &["status", "--porcelain"]), "?? local.txt");
}

#[tokio::test]
async fn checked_out_linked_main_receives_the_tested_merge_without_switching_the_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let linked = temp.path().join("owner checkout");
    let report = checked_out_trial(temp.path(), None, |root| {
        super::git(root, &["switch", "-qc", "local"]);
        super::git(root, &["worktree", "add", "-q", "--detach", "--lock", "../incomplete"]);
        fs::remove_file(temp.path().join("incomplete/.git")).unwrap();
        super::git(root, &["worktree", "add", "-q", "../owner checkout", "main"]);
        fs::write(linked.join("source.txt"), "advance").unwrap();
        super::git(&linked, &["commit", "-qam", "advance main"]);
    }, |_| {}).await;
    assert_eq!(report.state, IntegrationState::Promoted, "{:?}", report.events.last());
    assert_eq!(git_text(&root, &["branch", "--show-current"]), "local");
    assert!(!root.join("candidate.txt").exists());
    assert_eq!(git_text(&linked, &["branch", "--show-current"]), "main");
    assert_eq!(git_text(&linked, &["rev-parse", "HEAD^2"]), report.bundle.unwrap().git.commit.0);
    assert_eq!(fs::read_to_string(linked.join("candidate.txt")).unwrap(), "worker change");
    assert_eq!(fs::read_to_string(linked.join("source.txt")).unwrap(), "advance");
    assert!(git_text(&linked, &["status", "--porcelain"]).is_empty());
}

#[tokio::test]
async fn checked_out_main_rechecks_tracked_edits_after_candidate_tests() {
    for staged in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let report = checked_out_trial(temp.path(), None, |_| {}, |root| {
            fs::write(root.join("source.txt"), "local edit").unwrap();
            if staged {
                super::git(root, &["add", "source.txt"]);
            }
        }).await;
        assert_eq!(report.state, IntegrationState::NeedsUser);
        assert!(report.events.last().unwrap().summary.contains("uncommitted tracked"));
        assert_eq!(git_text(&root, &["show", ":source.txt"]), if staged { "local edit" } else { "original" });
        assert_eq!(fs::read_to_string(root.join("source.txt")).unwrap(), "local edit");
        assert!(!root.join("candidate.txt").exists());
    }
}

#[tokio::test]
async fn checked_out_main_reports_untracked_and_ignored_collision_paths() {
    for ignored in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let report = checked_out_trial(temp.path(), None, |_| {}, |root| {
            if ignored {
                let info = root.join(".git/info");
                fs::create_dir_all(&info).unwrap();
                fs::write(info.join("exclude"), "candidate.txt\n").unwrap();
            }
            fs::write(root.join("candidate.txt"), "local file").unwrap();
            let expected = if ignored {
                "!! candidate.txt"
            } else {
                "?? candidate.txt"
            };
            assert_eq!(
                git_text(root, &["status", "--short", "--ignored", "--", "candidate.txt"]),
                expected
            );
        }).await;
        assert_eq!(report.state, IntegrationState::NeedsUser);
        let message = &report.events.last().unwrap().summary;
        assert!(message.contains("candidate.txt") && message.contains("untracked"), "{message}");
        assert_eq!(report.conflicting_paths, ["candidate.txt"]);
        assert_eq!(fs::read_to_string(root.join("candidate.txt")).unwrap(), "local file");
        assert!(git_text(&root, &["diff", "--cached", "--name-only"]).is_empty());
    }
}

#[tokio::test]
async fn checked_out_main_blocks_an_in_progress_merge_even_with_a_clean_index() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let report = checked_out_trial(temp.path(), None, |_| {}, |root| {
        let head = git_text(root, &["rev-parse", "HEAD"]);
        fs::write(root.join(".git/MERGE_HEAD"), format!("{head}\n")).unwrap();
    }).await;
    assert_eq!(report.state, IntegrationState::NeedsUser);
    assert!(report.events.last().unwrap().summary.contains("Git operation"));
    assert!(root.join(".git/MERGE_HEAD").exists());
    assert!(!root.join("candidate.txt").exists());
}

#[tokio::test]
async fn checked_out_main_and_staging_advance_to_the_same_tested_commit() {
    let temp = tempfile::tempdir().unwrap();
    let report = checked_out_trial(temp.path(), Some("staging"), |root| {
        super::git(root, &["worktree", "add", "-qb", "staging", "../stage"]);
    }, |_| {}).await;
    assert_eq!(report.state, IntegrationState::Promoted, "{:?}", report.events.last());
    let tested = report.events.last().unwrap().result.as_ref().unwrap();
    for (directory, branch) in [("workspace", "main"), ("stage", "staging")] {
        let root = temp.path().join(directory);
        assert_eq!(git_text(&root, &["branch", "--show-current"]), branch);
        assert_eq!(git_text(&root, &["rev-parse", "HEAD"]), *tested);
        assert_eq!(fs::read_to_string(root.join("candidate.txt")).unwrap(), "worker change");
        assert!(git_text(&root, &["status", "--porcelain"]).is_empty());
    }
}

#[tokio::test]
async fn missing_staging_branch_after_tests_reports_how_to_retry_without_moving_main() {
    let temp = tempfile::tempdir().unwrap();
    let report = checked_out_trial(temp.path(), Some("staging"), |root| {
        super::git(root, &["branch", "staging"]);
    }, |root| {
        super::git(root, &["branch", "-d", "staging"]);
    }).await;
    assert_eq!(report.state, IntegrationState::NeedsUser);
    let message = &report.events.last().unwrap().summary;
    assert!(message.contains("refs/heads/staging") && message.contains("git branch --list"), "{message}");
    assert!(!temp.path().join("workspace/candidate.txt").exists());
}

#[tokio::test]
async fn checked_out_staging_collision_rolls_back_main_and_keeps_both_refs() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let staging = temp.path().join("stage");
    let report = checked_out_trial(temp.path(), Some("staging"), |root| {
        super::git(root, &["worktree", "add", "-qb", "staging", "../stage"]);
    }, |_| {
        fs::write(staging.join("candidate.txt"), "local file").unwrap();
    }).await;
    assert_eq!(report.state, IntegrationState::NeedsUser);
    assert!(report.events.last().unwrap().summary.contains("candidate.txt"));
    assert_eq!(git_text(&root, &["rev-parse", "main"]), git_text(&root, &["rev-parse", "staging"]));
    assert!(!root.join("candidate.txt").exists());
    assert!(git_text(&root, &["status", "--porcelain"]).is_empty());
    assert_eq!(fs::read_to_string(staging.join("candidate.txt")).unwrap(), "local file");
    assert_eq!(git_text(&staging, &["status", "--porcelain"]), "?? candidate.txt");
}

#[tokio::test]
async fn integration_bundle_survives_restart_and_main_race_then_cleans_up() {
    exercise_managed_integration(RunOutcome::Exit(0), IntegrationState::Promoted).await;
}

#[tokio::test]
async fn integration_failed_tests_keep_bundle_and_leave_main_unchanged() {
    exercise_managed_integration(RunOutcome::Exit(1), IntegrationState::TestsFailed).await;
}

#[tokio::test]
async fn integration_updates_only_the_enrolled_checkout_with_the_configured_author() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let management = temp.path().join("management");
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    super::git(&root, &["branch", "-M", "main"]);
    super::git(&root, &["switch", "-c", "integration/dogfood"]);
    let main = git_text(&root, &["rev-parse", "main"]);
    let ws = input.workspace.clone();
    let session = CommandSession::new(core.clone(), owner());
    input.instruction = "report integration result".into();
    input.commit_message = Some("Promote enrolled result\n\nPreserve the result details".into());
    let job = session.submit_agent("enrolled-result".into(), input.clone()).await.unwrap().accepted.id;
    timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();
    let later = session.submit_agent("enrolled-dirty-result".into(), input).await.unwrap().accepted.id;
    timeout(WAIT, session.agent_result(later.clone())).await.unwrap().unwrap();
    let config = IntegrationConfig {
        test: Some(TestSpec { argv: vec!["controlled".into()], timeout: 10_000 }),
        checkout_branch: Some("integration/dogfood".into()),
        ..IntegrationConfig::default()
    };
    let publication = core.agent_git_result(&owner(), &job).unwrap();
    assert_eq!(git_text(&root, &["show", "-s", "--format=%an <%ae>", &publication.commit.0]), "Toryo Test <test@example.test>");

    // Advance the enrolled branch before integration to exercise the merge commit as well.
    fs::write(root.join("source.txt"), "enrolled change").unwrap();
    super::git(&root, &["commit", "-qam", "advance enrolled"]);
    fs::write(root.join("local-untracked.txt"), "preserve").unwrap();
    core.close_workspace(&owner(), &"close-enrolled".into(), &ws).unwrap();
    assert_eq!(core.integration(&owner(), &job, config.clone(), 0).unwrap().state, IntegrationState::Pending);
    core.shutdown().unwrap();
    drop(session);
    drop(core);

    let (core, builds) = super::core(&management);
    open(&core, &ws, "reopen-enrolled");
    let build = builds.recv_timeout(WAIT).unwrap();
    assert_eq!(build.input, "enrolled change");
    build.finish.send(RunOutcome::Exit(0)).unwrap();
    let done = wait_for_integration(&core, &job, &config, |report| report.state != IntegrationState::Pending).await;
    assert_eq!(done.state, IntegrationState::Promoted);
    assert_eq!(git_text(&root, &["rev-parse", "main"]), main);
    assert_eq!(git_text(&root, &["symbolic-ref", "--short", "HEAD"]), "integration/dogfood");
    assert_eq!(fs::read_to_string(root.join("local-untracked.txt")).unwrap(), "preserve");
    assert_eq!(git_text(&root, &["status", "--porcelain", "--untracked-files=no"]), "");
    assert_eq!(git_text(&root, &["show", "-s", "--format=%an <%ae>", "HEAD"]), "Toryo Test <test@example.test>");
    let message = format!("Promote enrolled result\n\nPreserve the result details\n\nToryo-Job: {}", job.0);
    assert_eq!(git_text(&root, &["show", "-s", "--format=%B", &publication.commit.0]), message);
    assert_eq!(git_text(&root, &["show", "-s", "--format=%B", "HEAD"]), message);
    assert_eq!(fs::read_to_string(root.join("candidate.txt")).unwrap(), "worker change");

    let enrolled = git_text(&root, &["rev-parse", "HEAD"]);
    fs::write(root.join("source.txt"), "uncommitted edit").unwrap();
    let stopped = wait_for_integration(&core, &later, &config, |report| report.state != IntegrationState::Pending).await;
    assert_eq!(stopped.state, IntegrationState::NeedsUser);
    assert_eq!(git_text(&root, &["rev-parse", "HEAD"]), enrolled);
    assert_eq!(git_text(&root, &["rev-parse", "main"]), main);
    assert_eq!(fs::read_to_string(root.join("source.txt")).unwrap(), "uncommitted edit");
    assert!(builds.try_recv().is_err());
    core.shutdown().unwrap();
}

#[tokio::test]
async fn stopped_integration_retries_without_overwriting_an_untracked_file() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let management = temp.path().join("management");
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    super::git(&root, &["branch", "-M", "main"]);
    super::git(&root, &["switch", "-c", "integration/dogfood"]);
    let original = git_text(&root, &["rev-parse", "HEAD"]);
    let ws = input.workspace.clone();
    let session = CommandSession::new(core.clone(), owner());
    input.instruction = "report integration result".into();
    let accepted = session.submit_agent("enrolled-conflict".into(), input).await.unwrap();
    let job = accepted.accepted.id;
    timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();

    let config = IntegrationConfig {
        test: Some(TestSpec { argv: vec!["controlled".into()], timeout: 10_000 }),
        checkout_branch: Some("integration/dogfood".into()),
        ..IntegrationConfig::default()
    };
    let untracked = root.join("candidate.txt");
    fs::write(&untracked, "local file").unwrap();
    core.close_workspace(&owner(), &"close-conflict".into(), &ws).unwrap();
    assert_eq!(core.integration(&owner(), &job, config.clone(), 0).unwrap().state, IntegrationState::Pending);
    core.shutdown().unwrap();
    drop(session);
    drop(core);

    let (core, builds) = super::core(&management);
    open(&core, &ws, "reopen-conflict");
    builds.recv_timeout(WAIT).unwrap().finish.send(RunOutcome::Exit(0)).unwrap();
    let blocked = wait_for_integration(&core, &job, &config, |report| report.state != IntegrationState::Pending).await;
    assert_eq!(blocked.state, IntegrationState::NeedsUser);
    assert_eq!(git_text(&root, &["rev-parse", "HEAD"]), original);
    assert_eq!(git_text(&root, &["rev-parse", "main"]), original);
    assert_eq!(fs::read_to_string(&untracked).unwrap(), "local file");
    assert_eq!(git_text(&root, &["status", "--porcelain"]), "?? candidate.txt");
    let first_stop = blocked.events.last().unwrap().cursor;
    assert_eq!(
        core.retry_integration(&owner(), &job, first_stop, first_stop).unwrap().state,
        IntegrationState::Pending
    );
    let blocked_again = wait_for_integration(&core, &job, &config, |report| {
        report.state == IntegrationState::NeedsUser && report.events.last().unwrap().cursor > first_stop
    }).await;
    let second_stop = blocked_again.events.last().unwrap();
    assert_eq!(second_stop.outcome.as_deref(), Some("needs_user"));
    assert_eq!(fs::read_to_string(&untracked).unwrap(), "local file");

    fs::remove_file(&untracked).unwrap();
    let retry = core.retry_integration(&owner(), &job, second_stop.cursor, second_stop.cursor).unwrap();
    assert_eq!(retry.state, IntegrationState::Pending);
    assert_eq!(retry.id, blocked.id);
    let promoted = wait_for_integration(&core, &job, &config, |report| {
        report.state == IntegrationState::Promoted
    }).await;
    assert_eq!(fs::read_to_string(&untracked).unwrap(), "worker change");
    assert_eq!(git_text(&root, &["rev-parse", "main"]), original);
    let replay = core.retry_integration(&owner(), &job, second_stop.cursor, 0).unwrap();
    assert_eq!(replay, promoted);
    assert!(builds.try_recv().is_err());
    core.shutdown().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn stopped_integration_recognizes_manual_promotion() {
    for method in ["ancestor", "cherry-pick", "marker", "reverted", "whitespace"] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let manual = temp.path().join("manual");
        let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
        super::git(&root, &["branch", "-M", "main"]);
        let session = CommandSession::new(core.clone(), owner());
        input.instruction = "report integration result".into();
        let job = session.submit_agent("manual-promotion".into(), input)
            .await.unwrap().accepted.id;
        timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();

        super::git(&root, &["switch", "-c", "local"]);
        super::git(&root, &["worktree", "add", manual.to_str().unwrap(), "main"]);
        let config = IntegrationConfig {
            test: Some(TestSpec { argv: vec!["controlled".into()], timeout: 10_000 }),
            checkout_branch: Some("main".into()),
            ..IntegrationConfig::default()
        };
        let stopped = wait_for_integration(&core, &job, &config, |report| {
            report.state != IntegrationState::Pending
        }).await;
        assert_eq!(stopped.state, IntegrationState::NeedsUser);
        let cursor = stopped.events.last().unwrap().cursor;
        let bundle = stopped.bundle.unwrap();
        let candidate = &bundle.git.commit.0;

        super::git(&manual, &["config", "user.name", "Fixture"]);
        super::git(&manual, &["config", "user.email", "fixture@example.test"]);
        match method {
            "ancestor" => super::git(&manual, &["merge", "--ff-only", candidate]),
            "reverted" => {
                super::git(&manual, &["merge", "--ff-only", candidate]);
                super::git(&manual, &["revert", "--no-edit", candidate]);
            }
            "whitespace" => {
                fs::write(manual.join("candidate.txt"), "worker  change").unwrap();
                super::git(&manual, &["add", "candidate.txt"]);
                super::git(&manual, &["commit", "-qm", "Add different whitespace"]);
            }
            "cherry-pick" => {
                super::git(&manual, &["commit", "--allow-empty", "-qm", "Advance main"]);
                super::git(&manual, &["cherry-pick", candidate]);
                assert_ne!(git_text(&manual, &["rev-parse", "HEAD"]), candidate.as_str());
            }
            _ => {
                fs::write(manual.join("candidate.txt"), "edited worker change").unwrap();
                super::git(&manual, &["add", "candidate.txt"]);
                super::git(&manual, &["commit", "-qm", "Integrate with edits"]);
                let marker = format!("refs/toryo/manual-integrations/{}", job.0);
                super::git(&manual, &["update-ref", &marker, candidate]);
                assert_eq!(core.integration_status(&owner(), &job, cursor).unwrap().state, IntegrationState::NeedsUser);
                super::git(&manual, &["update-ref", &marker, &bundle.base.0]);
                assert_eq!(core.integration_status(&owner(), &job, cursor).unwrap().state, IntegrationState::NeedsUser);
                super::git(&manual, &["update-ref", &marker, "HEAD"]);
            }
        }
        let head = git_text(&manual, &["rev-parse", "HEAD"]);
        if matches!(method, "reverted" | "whitespace") {
            let status = core.integration_status(&owner(), &job, cursor).unwrap();
            assert_eq!(status.state, IntegrationState::NeedsUser, "{method}");
            assert!(status.events.is_empty());
            core.shutdown().unwrap();
            continue;
        }
        let promoted = if method == "cherry-pick" {
            core.retry_integration(&owner(), &job, cursor, cursor).unwrap()
        } else {
            core.integration_status(&owner(), &job, cursor).unwrap()
        };
        assert_eq!(promoted.state, IntegrationState::Promoted, "{method}");
        assert_eq!(promoted.events.len(), 1);
        assert_eq!(promoted.events[0].summary, "Result is already integrated.");
        assert_eq!(core.retry_integration(&owner(), &job, cursor, cursor).unwrap(), promoted);
        assert_eq!(git_text(&manual, &["rev-parse", "HEAD"]), head);
        core.shutdown().unwrap();
    }
}

fn git_text(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git").current_dir(root).args(args).output().unwrap();
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim_end().to_owned()
}

async fn exercise_managed_integration(test_result: RunOutcome, expected: IntegrationState) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let management = temp.path().join("management");
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    super::git(&root, &["branch", "-f", "staging", "HEAD"]);
    super::git(&root, &["branch", "-M", "main"]);
    super::git(&root, &["switch", "--detach"]);
    let ws = input.workspace.clone();
    let session = CommandSession::new(core.clone(), owner());
    input.instruction = "report integration result".into();
    let job = session.submit_agent("managed-result".into(), input.clone()).await.unwrap().accepted.id;
    let result = timeout(WAIT, session.agent_result(job.clone())).await.unwrap().unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0));
    assert_eq!(result.job.worker_reports.outcome.unwrap().outcome, WorkerOutcomeKind::Succeeded);

    // A second result reaches the same queue while the first one waits for restart.
    let later = session.submit_agent("later-result".into(), input).await.unwrap().accepted.id;
    timeout(WAIT, session.agent_result(later.clone())).await.unwrap().unwrap();

    let config = IntegrationConfig {
        test: Some(TestSpec { argv: vec!["controlled".into()], timeout: 10_000 }),
        branch: Some("staging".into()),
        checkout_branch: None,
        protected_paths: vec![],
    };
    let protected = IntegrationConfig { protected_paths: vec!["candidate.txt".into()], ..config.clone() };
    core.close_workspace(&owner(), &"close-managed".into(), &ws).unwrap();
    let queued = core.integration(&owner(), &job, config.clone(), 0).unwrap();
    assert_eq!(queued.state, IntegrationState::Pending);
    let later_queued = core.integration(&owner(), &later, protected.clone(), 0).unwrap();
    assert_ne!(later_queued.id, queued.id);
    let bundle = queued.bundle.unwrap();
    let publication = core.agent_git_result(&owner(), &job).unwrap();
    let directory = publication.reference.split('/').nth(3).unwrap();
    let artifact = management.join("jobs").join(directory).join("result.bundle");
    assert!(artifact.is_file());
    assert!(bundle.id.starts_with("sha256:"));
    core.shutdown().unwrap();
    drop(session);
    drop(core);

    let (core, builds) = super::core(&management);
    open(&core, &ws, "reopen-managed");
    assert_eq!(core.integration(&owner(), &later, protected.clone(), 1).unwrap().events.len(), 0);
    let first = builds.recv_timeout(WAIT).unwrap();
    assert_eq!(first.job, job);
    assert_eq!(first.input, "original");
    assert_eq!(core.integration(&owner(), &job, config.clone(), 1).unwrap().id, queued.id);
    assert!(builds.try_recv().is_err());

    fs::write(root.join("source.txt"), "external change").unwrap();
    super::git(&root, &["-c", "user.name=Fixture", "-c", "user.email=fixture@localhost", "commit", "-qam", "advance main concurrently"]);
    super::git(&root, &["update-ref", "refs/heads/main", "HEAD"]);
    first.finish.send(RunOutcome::Exit(0)).unwrap();
    let stale = wait_for_integration(&core, &job, &config, |report| {
        report.events.iter().any(|event| event.outcome.as_deref() == Some("tests_passed"))
    }).await;
    assert_eq!(stale.state, IntegrationState::Pending);
    super::git(&root, &["diff", "--exit-code", "HEAD", "main"]);
    let second = builds.recv_timeout(WAIT).unwrap();
    assert_eq!(second.input, "external change");
    second.finish.send(test_result).unwrap();
    let done = wait_for_integration(&core, &job, &config, |report| report.state != IntegrationState::Pending).await;
    assert_eq!(done.state, expected);
    let terminal = done.events.last().unwrap();
    assert_eq!(terminal.attempt, 2);
    assert_eq!(terminal.bundle_id.as_ref(), Some(&bundle.id));
    assert!(management.join(terminal.test_log.as_ref().unwrap()).join("stdout").is_file());
    if expected == IntegrationState::Promoted {
        assert!(!artifact.exists());
        super::git(&root, &["merge-base", "--is-ancestor", "HEAD", "main"]);
        super::git(&root, &["merge-base", "--is-ancestor", &publication.commit.0, "main"]);
        super::git(&root, &["diff", "--exit-code", "main", "staging"]);
    } else {
        assert!(artifact.is_file());
        super::git(&root, &["bundle", "verify", artifact.to_str().unwrap()]);
        super::git(&root, &["cat-file", "-e", &publication.reference]);
        super::git(&root, &["diff", "--exit-code", "HEAD", "main"]);
        super::git(&root, &["diff", "--exit-code", &bundle.base.0, "staging"]);
    }
    let stopped = wait_for_integration(&core, &later, &protected, |report| report.state != IntegrationState::Pending).await;
    assert_eq!(stopped.state, IntegrationState::NeedsUser);
    assert_eq!(stopped.events.last().unwrap().summary, "Candidate changes a protected path.");
    assert!(builds.try_recv().is_err());
    let duplicate = core.integration(&owner(), &job, config.clone(), terminal.cursor).unwrap();
    assert_eq!(duplicate.id, done.id);
    assert!(duplicate.events.is_empty());
    if expected == IntegrationState::TestsFailed {
        let queued = core.retry_integration(&owner(), &job, terminal.cursor, terminal.cursor).unwrap();
        assert_eq!(queued.state, IntegrationState::Pending);
        let rerun = builds.recv_timeout(WAIT).unwrap();
        assert_eq!(rerun.input, "external change");
        rerun.finish.send(RunOutcome::Exit(0)).unwrap();
        let retried = wait_for_integration(&core, &job, &config, |report| {
            report.state == IntegrationState::Promoted
        }).await;
        assert_eq!(retried.events.last().unwrap().attempt, 3);
    }
    core.shutdown().unwrap();
    drop(core);

    if expected == IntegrationState::Promoted {
        // Simulate a crash after Git committed the refs and before Toryo saved
        // the terminal outcome. Another writer has since moved main again.
        let state_file = management.join("state.json");
        let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
        let report = &mut state["integrations"][&done.id]["report"];
        report["state"] = "pending".into();
        report["events"].as_array_mut().unwrap().retain(|event| {
            !matches!(event["outcome"].as_str(), Some("integrated" | "promoted"))
        });
        super::git(&root, &["switch", "--detach", "main"]);
        super::git(&root, &["-c", "user.name=Fixture", "-c", "user.email=fixture@localhost", "commit", "--allow-empty", "-qm", "advance after promotion"]);
        super::git(&root, &["update-ref", "refs/heads/main", "HEAD"]);
        for removed in [false, true] {
            // The transaction marker is conclusive even if main was deleted.
            if removed {
                super::git(&root, &["branch", "-d", "main"]);
            }
            fs::write(&state_file, serde_json::to_vec(&state).unwrap()).unwrap();
            let (core, builds) = super::core(&management);
            open(&core, &ws, "recover-promotion");
            let recovered = wait_for_integration(&core, &job, &config, |report| report.state != IntegrationState::Pending).await;
            assert_eq!(recovered, done);
            assert!(builds.try_recv().is_err());
            assert!(!artifact.exists());
            if removed {
                assert_eq!(git_text(&root, &["branch", "--list", "main"]), "");
            } else {
                super::git(&root, &["diff", "--exit-code", "HEAD", "main"]);
            }
            core.shutdown().unwrap();
        }
    }
}

#[tokio::test]
async fn integration_preserves_excluded_links_and_submodule_contents() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let management = temp.path().join("management");
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
    let ws = input.workspace.clone();
    super::git(&root, &["branch", "-M", "main"]);
    let base = git_text(&root, &["rev-parse", "HEAD"]);
    fs::create_dir(root.join("dep")).unwrap();
    fs::write(root.join("dep/local"), "local changes").unwrap();
    fs::write(temp.path().join("outside"), "private").unwrap();
    symlink("source.txt", root.join("link")).unwrap();
    symlink("../outside", root.join("escape")).unwrap();
    super::git(&root, &["add", "link", "escape"]);
    super::git(
        &root,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{base},dep"),
        ],
    );
    super::git(&root, &["commit", "-qm", "links"]);
    let entries = |revision: &str| git_text(&root, &["ls-tree", revision, "dep", "escape", "link"]);
    let original = entries("HEAD");
    let observed = core.observe_workspace(&owner(), &ws).unwrap();
    let expected = vec![
        ExcludedInput {
            path: "dep".into(),
            kind: InputKind::Gitlink,
        },
        ExcludedInput {
            path: "escape".into(),
            kind: InputKind::Symlink,
        },
    ];
    assert_eq!(observed.excluded_inputs, expected);
    let committed = core
        .observe_commit(&owner(), &ws, observed.base_commit.as_ref().unwrap())
        .unwrap();
    assert_eq!(committed.excluded_inputs, expected);

    input.snapshot = observed.id;
    input.instruction = "report integration result".into();
    let session = CommandSession::new(core.clone(), owner());
    let job = session
        .submit_agent("links".into(), input)
        .await
        .unwrap()
        .accepted;
    assert_eq!(job.input.excluded_inputs, expected);
    let result = timeout(WAIT, session.agent_result(job.id.clone()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.job.end, JobEnd::Exit(0));
    assert_eq!(result.job.excluded_inputs, expected);
    let directory = super::job_dir(&management, &job.id);
    for copy in ["input", "output"] {
        let copy = directory.join(copy);
        assert_eq!(
            fs::read_link(copy.join("link")).unwrap(),
            Path::new("source.txt")
        );
        for name in ["dep", "escape"] {
            assert_eq!(
                fs::symlink_metadata(copy.join(name)).unwrap_err().kind(),
                std::io::ErrorKind::NotFound
            );
        }
    }
    let published = core.agent_git_result(&owner(), &job.id).unwrap();
    assert_eq!(published.changed_paths, ["candidate.txt"]);
    assert_eq!(entries(&published.commit.0), original);

    let config = IntegrationConfig {
        test: Some(TestSpec {
            argv: vec!["controlled".into()],
            timeout: 10_000,
        }),
        checkout_branch: Some("main".into()),
        ..IntegrationConfig::default()
    };
    core.close_workspace(&owner(), &"close-links".into(), &ws)
        .unwrap();
    core.integration(&owner(), &job.id, config.clone(), 0)
        .unwrap();
    core.shutdown().unwrap();
    drop(session);
    drop(core);

    let (core, builds) = super::core(&management);
    open(&core, &ws, "reopen-links");
    builds
        .recv_timeout(WAIT)
        .unwrap()
        .finish
        .send(RunOutcome::Exit(0))
        .unwrap();
    let done = wait_for_integration(&core, &job.id, &config, |report| {
        report.state != IntegrationState::Pending
    })
    .await;
    assert_eq!(done.state, IntegrationState::Promoted, "{:?}", done.events);
    assert_eq!(entries("HEAD"), original);
    assert_eq!(
        fs::read_to_string(root.join("candidate.txt")).unwrap(),
        "worker change"
    );
    assert_eq!(
        fs::read_to_string(root.join("dep/local")).unwrap(),
        "local changes"
    );
    assert_eq!(
        fs::read_link(root.join("escape")).unwrap(),
        Path::new("../outside")
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("outside")).unwrap(),
        "private"
    );
}
