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
        developer_instructions: None,
        effort: None,
        mcp_tools: None,
        mcp_auto_approve: Vec::new(),
        plan: false,
        codex_approval: None,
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

#[tokio::test]
async fn codex_job_replays_and_applies_reduced_permissions_at_the_next_command() {
    let temp = tempfile::tempdir().unwrap();
    let (core, mut input) = setup(temp.path(), fixture(temp.path()), Retention::default());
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
        .send_agent_input(
            "followup".into(),
            job.clone(),
            AgentInput::Instruction {
                text: "check resumed permissions".into(),
            },
        )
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
        if !approve {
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
        assert_eq!(
            timeout(WAIT, session.agent_result(job.clone()))
                .await
                .unwrap()
                .unwrap()
                .job
                .end,
            JobEnd::Exit(0)
        );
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
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let mut stream = BufReader::new(tokio::net::UnixStream::connect(socket).await.unwrap());
    let mut greeting = String::new();
    stream.read_line(&mut greeting).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Response>(&greeting).unwrap(),
        Response::Authenticated
    );
    let mut message = serde_json::to_vec(&request).unwrap();
    message.push(b'\n');
    stream.write_all(&message).await.unwrap();
    stream.lines()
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
    let mut events = connect(
        &socket,
        call(AgentCall::Events {
            job: job.clone(),
            after: Some(progress.cursor),
        }),
    )
    .await;
    assert!(
        matches!(response(&mut events).await, Response::AgentProgress(p) if p.cursor.0 == progress.cursor.0 + 1)
    );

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
    let Response::AgentStatus(status) =
        response(&mut connect(&socket, call(AgentCall::Status { job: job.clone() })).await).await
    else {
        panic!("missing status");
    };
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
