use super::*;
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use toryo_core::{
    local::{AgentCall, Request, Response}, ActorId, AgentEvent, AgentProgress, AgentRequest,
    AgentResult, EventCursor, Job, JobEnd, JobId, JobResult, JobState, Placement, Receipt, RepoId,
    RunSettings, SavedOutput, SnapshotId, Source, Time, Version, Workspace, WorkspaceId, WorkspaceState,
    ExecutionPolicy, IsolationCapabilities, WorkspaceExecution,
};

#[derive(Default)]
struct Fake {
    input: Mutex<Option<AgentRequest>>,
    inputs: Mutex<Vec<toryo_core::AgentInput>>,
    requests: Mutex<Vec<String>>,
    cancelled: AtomicBool,
    waiting: AtomicBool,
    fail_cancel: AtomicBool,
    lose_submit: AtomicBool,
    complete_on_cancel: AtomicBool,
}

async fn reply(stream: &mut UnixStream, response: Response) -> Result<()> {
    let mut bytes = serde_json::to_vec(&response)?;
    bytes.push(b'\n');
    stream.write_all(&bytes).await?;
    Ok(())
}

fn version() -> Version {
    Version {
        id: SnapshotId("snapshot".into()), ws: WorkspaceId("workspace".into()),
        source: Source::Registered, base_commit: None, expires_at: Time(u64::MAX),
    }
}

fn job(state: JobState) -> Job {
    Job {
        id: JobId("agent-fixture".into()), ws: WorkspaceId("workspace".into()),
        actor: ActorId("fixture".into()), input: version(), placement: Placement::Auto,
        slot: None, state,
    }
}

async fn connection(mut stream: UnixStream, root: PathBuf, fake: Arc<Fake>) -> Result<()> {
    reply(&mut stream, Response::Authenticated).await?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    let request: Request = serde_json::from_str(&line)?;
    let mut stream = reader.into_inner();
    let response = match request {
        Request::OwnerCommand { command, .. } => match *command {
            Request::GetWorkspace { .. } => Response::WorkspaceInfo(Workspace {
                id: WorkspaceId("workspace".into()), repo: RepoId("repo".into()), root,
                settings: RunSettings::default(), state: WorkspaceState::Open,
            }),
            Request::ObserveWorkspace { .. } => Response::Version(version()),
            Request::WorkspaceExecution { workspace, mode } => Response::WorkspaceExecution(WorkspaceExecution {
                policy: ExecutionPolicy {
                    workspace, host: "fixture".into(), backend: "fixture".into(), runner: "fixture".into(),
                    revision: 1, mode, allow_network: false, allow_local_connections: false,
                    capabilities: IsolationCapabilities::default(), controls: Vec::new(), unavailable: None,
                },
                approval_required: false, approved: false,
            }),
            _ => anyhow::bail!("unexpected owner request"),
        },
        Request::Agent { call, .. } => match call {
            AgentCall::CheckSettings { model, .. } if model == "unsupported-model" =>
                Response::Error(toryo_core::Error::AgentSettings("unsupported fixture model".into())),
            AgentCall::CheckSettings { model, .. } => Response::AgentModel(model),
            AgentCall::SubmitScoped { request, input, .. } => {
                *fake.input.lock().unwrap() = Some(input);
                let mut ids = fake.requests.lock().unwrap();
                ids.push(request.0.clone());
                let first = ids.len() == 1;
                drop(ids);
                if first || fake.lose_submit.load(Ordering::Acquire) { return Ok(()); }
                Response::Accepted(Receipt { id: request, accepted: job(JobState::Queued), expires_at: Time(u64::MAX) })
            }
            AgentCall::Events { after, .. } => {
                let n = after.map_or(0, |cursor| cursor.0);
                let event = match n {
                    0 => AgentEvent::State { state: JobState::Running, slot: None },
                    1 => AgentEvent::Native {
                        command: toryo_core::AgentInputId(1),
                        method: "item/plan/delta".into(),
                        details: serde_json::json!({"itemId":"message","delta":"fixture progress"}),
                    },
                    2 => AgentEvent::Native {
                        command: toryo_core::AgentInputId(1),
                        method: "item/completed".into(),
                        details: serde_json::json!({"item":{"id":"message","type":"plan","text":"fixture final plan"}}),
                    },
                    _ => {
                        if fake.waiting.load(Ordering::Acquire) {
                            while !fake.cancelled.load(Ordering::Acquire) {
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                        }
                        AgentEvent::State {
                            state: if fake.cancelled.load(Ordering::Acquire) { JobState::Cancelled } else { JobState::Succeeded },
                            slot: None,
                        }
                    }
                };
                Response::AgentProgress(AgentProgress { cursor: EventCursor(n + 1), event })
            }
            AgentCall::Input { request, input, .. } => {
                fake.inputs.lock().unwrap().push(input);
                Response::AgentInput(Receipt {
                    id: request,
                    accepted: toryo_core::AgentInputReceipt {
                        job: JobId("agent-fixture".into()), input: toryo_core::AgentInputId(9),
                    },
                    expires_at: Time(u64::MAX),
                })
            }
            AgentCall::Cancel { request, .. } => {
                if fake.fail_cancel.load(Ordering::Acquire) {
                    Response::Error(toryo_core::Error::Unavailable)
                } else {
                    fake.cancelled.store(true, Ordering::Release);
                    Response::Accepted(Receipt { id: request, accepted: job(JobState::Cancelling), expires_at: Time(u64::MAX) })
                }
            }
            AgentCall::Result { .. } => Response::AgentResult(AgentResult {
                job: JobResult {
                    job: JobId("agent-fixture".into()),
                    end: if fake.cancelled.load(Ordering::Acquire) && !fake.complete_on_cancel.load(Ordering::Acquire) { JobEnd::Cancelled } else { JobEnd::Exit(0) },
                    output: SavedOutput::None, artifacts: Vec::new(), execution: None,
                    expires_at: Time(u64::MAX),
                },
                requested: fake.input.lock().unwrap().clone().context("missing fake input")?,
                commands: Vec::new(),
            }),
            _ => anyhow::bail!("unexpected agent request"),
        },
        _ => anyhow::bail!("unexpected request"),
    };
    reply(&mut stream, response).await
}

async fn exercise(waiting: bool, fail_cancel: bool, lose_submit: bool, complete_on_cancel: bool) -> Result<()> {
    let project = tempfile::tempdir()?;
    let state = tempfile::tempdir()?;
    let socket_dir = tempfile::tempdir()?;
    let root = project.path().canonicalize()?;
    let socket = socket_dir.path().join("toryo.sock");
    let listener = UnixListener::bind(&socket)?;
    let fake = Arc::new(Fake::default());
    fake.waiting.store(waiting, Ordering::Release);
    fake.fail_cancel.store(fail_cancel, Ordering::Release);
    fake.lose_submit.store(lose_submit, Ordering::Release);
    fake.complete_on_cancel.store(complete_on_cancel, Ordering::Release);
    let server_fake = fake.clone();
    let server_root = root.clone();
    let server = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { break };
            let fake = server_fake.clone();
            let root = server_root.clone();
            tokio::spawn(async move { let _ = connection(stream, root, fake).await; });
        }
    });

    std::env::set_var("FUZUKUE_DELEGATE_BACKEND", "toryo");
    std::env::set_var("FUZUKUE_TORYO_SOCKET", &socket);
    std::env::set_var("FUZUKUE_TORYO_OWNER_KEY", "fixture-owner");
    std::env::set_var("FUZUKUE_TORYO_WORKSPACE", "workspace");
    let app = Arc::new(App::new(root.clone(), "127.0.0.1:1234".into(), state.path().into(), Arc::new(crate::Hub::new())));
    assert!(app.worker_codex_command.set(Box::new(|| tokio::process::Command::new("/bin/false"))).is_ok());
    let session = app.hub.edit_threads(|threads| {
        let session = threads.create(None)?;
        threads.set_partner_permission(&session, PermissionMode::Plan)?;
        Ok(session)
    })?;
    let selection = AgentSelection { backend: AgentBackend::Codex, model: Some("fixture-model".into()), effort: None };
    let hold = hold_all_slots(&app).await;
    app.hub.edit_threads(|threads| threads.set_partner_permission(&session, PermissionMode::Auto))?;
    let (legacy, legacy_run) = launch(&app, &session, "unsupported".into(), None, Some(root.clone()), None,
        Some(selection.clone()), None, None, Default::default(), None).await?;
    let status = app.delegates.job_status(&app, &legacy, Default::default())?;
    assert_eq!(status["execution_backend"], "existing");
    assert!(status["execution_backend_reason"].as_str().unwrap().contains("プラン以外"));
    app.delegates.cancel_job(&legacy, "fixture")?;
    let _ = tokio::time::timeout(Duration::from_secs(10), legacy_run).await??;
    assert!(fake.requests.lock().unwrap().is_empty());
    let assignment = Assignment {
        prompt: "inspect fixture".into(), title: None, label: None, worktree: Some(root.clone()),
        agent: None, selection: Some(selection), caller: None, adopted: None, routing: Default::default(),
        touches: Some(Vec::new()), issue: None, isolation: None, blind_input: None, folder_grants: Vec::new(),
        exec_trusted: false, read_only: true, personal_preferences: None, memory_items: Vec::new(),
    };
    let (delegate, run) = launch_assignment(
        &app, &session, format!("{DELEGATE_JOB}{}", mail::session_key()), assignment, false,
    ).await?;
    assert!(delegate.starts_with("delegate:"));
    assert_eq!(app.delegates.job_status(&app, &delegate, Default::default())?["state"], "queued");
    assert!(fake.requests.lock().unwrap().is_empty());
    drop(hold);

    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if fake.requests.lock().unwrap().len() >= 2 { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?;
    let ids = fake.requests.lock().unwrap().clone();
    assert_eq!(ids[0], ids[1]);
    assert_eq!(ids[0], format!("{delegate}:submit"));
    {
        let input = fake.input.lock().unwrap();
        let input = input.as_ref().unwrap();
        assert!(input.plan);
        assert_eq!(input.permissions.mode, toryo_core::Mode::ReadOnly);
        assert!(!input.permissions.allow_network);
    }
    if lose_submit {
        let error = tokio::time::timeout(Duration::from_secs(10), run).await??.unwrap_err();
        assert!(format!("{error:#}").contains("submission outcome is uncertain"));
        let record = super::toryo::load(&app.state_dir, &delegate)?.context("missing uncertain request")?;
        assert!(record.job.is_none());
        let status = app.delegates.job_status(&app, &delegate, Default::default())?;
        assert_eq!(status["execution_backend"], "toryo");
        app.hub.edit_threads(|threads| threads.set_partner_permission(&session, PermissionMode::Auto))?;
        let request = Assignment {
            prompt: "inspect fixture".into(), title: None, label: None, worktree: Some(root),
            agent: None, selection: None, caller: None, adopted: None, routing: Default::default(),
            touches: None, issue: None, isolation: None, blind_input: None, folder_grants: Vec::new(),
            exec_trusted: false, read_only: false, personal_preferences: None, memory_items: Vec::new(),
        };
        assert!(launch_assignment(&app, &session, delegate, request, true).await.is_err());
        server.abort();
        return Ok(());
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if super::toryo::load(&app.state_dir, &delegate).ok().flatten()
                .is_some_and(|record| record.job == Some(JobId("agent-fixture".into()))) { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?;

    if waiting {
        message_worker(&app, &session, &delegate, "follow-up fixture", false)?;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if fake.inputs.lock().unwrap().iter().any(|input|
                    matches!(input, toryo_core::AgentInput::Instruction { text } if text == "follow-up fixture")) { break; }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
        app.delegates.cancel_job(&delegate, "fixture cancel")?;
        let error = tokio::time::timeout(Duration::from_secs(10), run).await??.unwrap_err();
        if fail_cancel {
            assert!(error.to_string().contains("Toryo cancellation was not confirmed"));
            assert!(!fake.cancelled.load(Ordering::Acquire));
        } else {
            assert!(fake.cancelled.load(Ordering::Acquire));
            if complete_on_cancel {
                assert!(error.to_string().contains("Exit(0)"));
            }
        }
    } else {
        let text = tokio::time::timeout(Duration::from_secs(10), run).await???;
        assert!(text.starts_with("fixture final plan\n\n"), "{text:?}");
        let status = app.delegates.job_status(&app, &delegate, Default::default())?;
        assert_eq!(status["id"], delegate);
        assert_eq!(status["state"], "finished");
        assert_eq!(status["execution_backend"], "toryo");
        assert!(status["execution_backend_reason"].as_str().unwrap().contains("Codex"));

        app.hub.edit_threads(|threads| threads.set_partner_permission(&session, PermissionMode::Plan))?;
        let before = fake.requests.lock().unwrap().len();
        let unsupported = AgentSelection { backend: AgentBackend::Codex, model: Some("unsupported-model".into()), effort: None };
        let (legacy, legacy_run) = launch(&app, &session, "unsupported model fixture".into(), None, Some(root), None,
            Some(unsupported), None, None, Default::default(), None).await?;
        let _ = tokio::time::timeout(Duration::from_secs(10), legacy_run).await??;
        let status = app.delegates.job_status(&app, &legacy, Default::default())?;
        assert_eq!(status["execution_backend"], "existing");
        assert!(status["execution_backend_reason"].as_str().unwrap().contains("モデル"));
        assert_eq!(status["model"], "unsupported-model");
        assert_eq!(fake.requests.lock().unwrap().len(), before);
    }
    server.abort();
    Ok(())
}

#[test]
fn toryo_route_admission_retry_view_and_cancellation() {
    const MARKER: &str = "FUZUKUE_TORYO_ROUTE_TEST_CHILD";
    if std::env::var_os(MARKER).is_some() {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            exercise(false, false, false, false).await.unwrap();
            exercise(true, false, false, false).await.unwrap();
            exercise(true, true, false, false).await.unwrap();
            exercise(true, false, false, true).await.unwrap();
            exercise(false, false, true, false).await.unwrap();
        });
    } else {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "delegate::toryo_route_tests::toryo_route_admission_retry_view_and_cancellation", "--nocapture"])
            .env(MARKER, "1").status().unwrap();
        assert!(status.success());
    }
}
