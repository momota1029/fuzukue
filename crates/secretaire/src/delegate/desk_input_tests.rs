use axum::{
    Json, body::to_bytes, extract::{Query, State}, http::{HeaderMap, StatusCode, header},
};
use serde_json::Value;
use tokio::process::Command;

use super::*;
use crate::front_desk::TurnKind;

#[derive(Clone, Copy, Debug)]
enum Scenario {
    Keep,
    User,
    Digest,
    Nudge,
    Watch,
    ExternalInput,
    Marked,
    GitHub,
    NonFullAccess,
    Plan,
    Revoked,
    WithoutExec,
    CrossThread,
}

async fn call(
    app: &Arc<App>, session: &str, job: Option<&str>, backend: Option<AgentBackend>, name: &str, arguments: Value,
) -> Result<Value> {
    let key = if job.is_some() {
        Some("synthetic-worker-key")
    } else if backend == Some(AgentBackend::Codex) {
        Some("synthetic-desk-key")
    } else {
        None
    };
    mcp_call(app, session, job, backend, key, name, arguments).await
}

async fn mcp_call(
    app: &Arc<App>, session: &str, job: Option<&str>, backend: Option<AgentBackend>,
    key: Option<&str>, name: &str, arguments: Value,
) -> Result<Value> {
    let mut headers = HeaderMap::new();
    if let Some(key) = key {
        headers.insert(header::AUTHORIZATION, format!("Bearer {key}").parse()?);
    }
    let response = crate::mcp::handler(
        State(app.clone()),
        Query(crate::mcp::McpQuery { session: session.into(), job: job.map(str::to_owned), workspace: None, backend }),
        headers,
        Json(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}})),
    ).await;
    assert_eq!(response.status(), StatusCode::OK);
    let response: Value = serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
    Ok(response["result"].clone())
}

impl Scenario {
    fn kind(self) -> Result<TurnKind> {
        Ok(match self {
            Self::User => TurnKind::UserConversation,
            Self::Digest => TurnKind::WorkerDigest,
            Self::Nudge => TurnKind::Nudge,
            Self::Watch => TurnKind::WatchWake(serde_json::from_value(json!(1))?),
            Self::ExternalInput => TurnKind::ExternalInput,
            _ => TurnKind::Conversation,
        })
    }

    fn apply_restriction(self, app: &App, session: &str) -> Result<()> {
        match self {
            Self::Marked => {
                app.hub.mark_external_approval_input(session);
                assert!(app.hub.external_approval_input(session));
            }
            Self::GitHub => app.issue_threads.test_start_automatic_turn(session, fuzukue_proto::GitHubPolicy::Allow),
            Self::NonFullAccess => app.hub.edit_threads(|store| store.set_partner_permission(session, PermissionMode::Auto))?,
            Self::Plan => app.hub.edit_threads(|store| store.set_partner_permission(session, PermissionMode::Plan))?,
            _ => {}
        }
        Ok(())
    }
}

async fn start_desk(
    app: &Arc<App>, root: &Path, session: &str, backend: AgentBackend, kind: TurnKind,
) -> Result<Option<tokio::task::JoinHandle<Result<String>>>> {
    if backend == AgentBackend::Codex {
        use crate::codex::{Codex, PartnerOptions};
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex");
        let codex = Codex::spawn_command(
            Command::new(fixture), root, app.hub.clone(), app.usage.clone(), app.session_stats.clone(),
        ).await?;
        let (thread, _) = codex.open_partner(session, None, PartnerOptions {
            settings: ChatSettings { permission_mode: PermissionMode::AllowAll, ..Default::default() },
            context: String::new(),
            mcp_url: "http://127.0.0.1:1/mcp".into(),
            mcp_key: "synthetic-desk-key".into(),
            agent_settings: Default::default(),
            mail_enabled: false,
        }).await?;
        app.codex.lock().await.replace(codex.clone());
        app.hub.publish_partner_turn_started_with_origin(session, None, false, None, kind.has_external_input());
        let (submitted, ready) = oneshot::channel();
        let run = tokio::spawn(async move {
            codex.run_turn_with_images(&thread, "private-memory turn fixture", &[], kind, None, None,
                || Ok(()), || { let _ = submitted.send(()); }).await
        });
        tokio::time::timeout(Duration::from_secs(5), ready).await??;
        Ok(Some(run))
    } else {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "while IFS= read -r line; do :; done"]);
        let desk = crate::ClaudeSession::spawn_command(cmd, session.into(), root.into(), app, Box::new(|_| {}))?;
        assert!(desk.try_background_prompt("Synthetic automatic turn".into(), kind, None, Default::default()).await?);
        app.sessions.lock().await.insert(session.into(), desk);
        Ok(None)
    }
}

async fn finish_desk(root: &Path, run: Option<tokio::task::JoinHandle<Result<String>>>) -> Result<()> {
    if let Some(run) = run {
        std::fs::write(root.join("release-private-memory-turn"), "")?;
        tokio::time::timeout(Duration::from_secs(5), run).await???;
    }
    Ok(())
}

async fn check_worker_exec_after_desk_input(scenario: Scenario, answer: bool, backend: AgentBackend) -> Result<()> {
    let project = tempfile::tempdir()?;
    let root = project.path().canonicalize()?;
    let app = Arc::new(App::new(root.clone(), "127.0.0.1:0".into(), root.join("state"), Arc::new(crate::Hub::new())));
    let session = app.hub.edit_threads(|store| store.create(None))?;
    let target = if matches!(scenario, Scenario::CrossThread) {
        app.hub.edit_threads(|store| store.create(None))?
    } else {
        session.clone()
    };
    app.hub.edit_threads(|store| store.set_partner_permission(&session, PermissionMode::AllowAll))?;
    app.hub.edit_threads(|store| store.set_partner_permission(&target, PermissionMode::AllowAll))?;

    let job = "delegate:synthetic";
    let cancel = Arc::new(Cancellation::default());
    let exec_cancel = Arc::new(Cancellation::default());
    let (input, mut messages) = mpsc::unbounded_channel();
    let (reply, mut answer_rx) = oneshot::channel();
    app.delegates.running.lock().unwrap().insert(job.into(), Arc::new(RunningJob {
        session: target.clone(),
        key: "synthetic-worker-key".into(),
        tools: vec!["exec".into()].into(),
        help_context: Default::default(),
        external_approval: false,
        external_message: Default::default(),
        approach: Default::default(),
        summary: Default::default(),
        retry: Default::default(),
        input: Mutex::new(Some(input)),
        cancel: cancel.clone(),
        toryo_state: None,
        started: true.into(),
        drain_notice: Default::default(),
        capture_scope: Default::default(),
        exec: Mutex::new((!matches!(scenario, Scenario::WithoutExec)).then(|| crate::mcp::exec::Worker {
            cwd: root.clone(),
            scratch: root.clone(),
            backend: AgentBackend::Claude,
            cancel: exec_cancel.clone(),
            job_cancel: cancel,
            attempt_cancel: Default::default(),
            processes: Default::default(),
            turn: "synthetic-assignment".into(),
        })),
        exec_revoked: false.into(),
        workspace_read_scope: Default::default(),
        workspace_write_scope: Default::default(),
    }));
    app.delegates.jobs.insert(jobs::Job {
        id: job.into(),
        session: target.clone(),
        title: "Synthetic job".into(),
        display: Default::default(),
        agent: "worker".into(),
        isolation: None,
        prompt: "Test worker input".into(),
        worktree: root.clone(),
        declared: None,
        effective: fuzukue_proto::DelegateFileObservation {
            source: fuzukue_proto::DelegateWriteSetSource::Unknown,
            touches: None,
            changed_files: None,
        },
        selection: AgentSelection::summary_default(),
        tier: fuzukue_proto::Tier::Standard,
        queued_at: 0,
        started_at: Some(0),
        wait: None,
        routing_note: None,
        routing_history: None,
        cancel_reason: None,
        final_report: None,
        start_error: None,
        finish_error: None,
        finished_at: None,
        activity: Default::default(),
    });
    app.delegates.questions.lock().unwrap().insert("question".into(), Question { session: target.clone(), job: job.into(), reply });

    // An empty command reaches argument validation only after the MCP authority checks.
    let exec = || call(&app, &target, Some(job), None, "exec", json!({"command": ""}));
    if !matches!(scenario, Scenario::WithoutExec) {
        let result = exec().await?;
        assert!(result["content"][0]["text"].as_str().unwrap().contains("exec command must contain"), "{result}");
    }
    if matches!(scenario, Scenario::Revoked) {
        app.delegates.revoke_exec(job);
    }

    let codex_run = start_desk(&app, &root, &session, backend, scenario.kind()?).await?;
    scenario.apply_restriction(&app, &session)?;

    let text = "Synthetic follow-up";
    let result = if answer {
        call(&app, &session, None, Some(backend), "answer_worker", json!({"question_id": "question", "answer": text})).await?
    } else {
        call(&app, &session, None, Some(backend), "message_worker", json!({"job": job, "text": text})).await?
    };
    finish_desk(&root, codex_run).await?;
    let delivered = !matches!(scenario, Scenario::Plan) && !(answer && matches!(scenario, Scenario::CrossThread));
    assert_eq!(result["isError"], !delivered, "{scenario:?}, answer={answer}: {result}");
    if answer {
        assert_eq!(answer_rx.try_recv().ok().as_deref(), delivered.then_some(text));
    } else {
        assert_eq!(messages.try_recv().ok().as_deref(), delivered.then_some(text));
    }
    if matches!(scenario, Scenario::Plan) {
        let reason = result["content"][0]["text"].as_str().unwrap();
        assert!(reason.starts_with("Plan mode permits read-only tools"), "{result}");
    }

    let keeps_exec = matches!(scenario, Scenario::Keep | Scenario::Plan)
        || answer && matches!(scenario, Scenario::CrossThread);
    if matches!(scenario, Scenario::Keep) {
        let result = exec().await?;
        assert!(result["content"][0]["text"].as_str().unwrap().contains("exec command must contain"), "{result}");
    }
    assert_eq!(app.delegates.exec_scope(job).is_ok(), keeps_exec, "{scenario:?}, answer={answer}");
    assert_eq!(exec_cancel.check().is_ok(), keeps_exec || matches!(scenario, Scenario::WithoutExec));
    assert_eq!(app.delegates.worker_approval_trusted(&target, job),
        !matches!(scenario, Scenario::ExternalInput | Scenario::Watch | Scenario::Marked | Scenario::GitHub),
        "{backend:?} {scenario:?}, answer={answer}");
    Ok(())
}

#[tokio::test]
async fn automatic_full_access_answer_worker_preserves_exec() -> Result<()> {
    for backend in [AgentBackend::Claude, AgentBackend::Codex] {
        check_worker_exec_after_desk_input(Scenario::Keep, true, backend).await?;
    }
    Ok(())
}

#[tokio::test]
async fn automatic_full_access_message_worker_preserves_exec() -> Result<()> {
    for backend in [AgentBackend::Claude, AgentBackend::Codex] {
        check_worker_exec_after_desk_input(Scenario::Keep, false, backend).await?;
    }
    Ok(())
}

#[tokio::test]
async fn automatic_worker_input_preserves_existing_restrictions() -> Result<()> {
    for scenario in [
        Scenario::ExternalInput, Scenario::Watch, Scenario::Marked, Scenario::GitHub, Scenario::NonFullAccess,
        Scenario::Plan, Scenario::Revoked, Scenario::WithoutExec, Scenario::CrossThread,
    ] {
        for backend in [AgentBackend::Claude, AgentBackend::Codex] {
            for answer in [true, false] {
                check_worker_exec_after_desk_input(scenario, answer, backend).await?;
            }
        }
    }
    Ok(())
}

async fn check_desk_exec_and_delegation(scenario: Scenario, backend: AgentBackend, allowed: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let project = tempfile::tempdir()?;
    let root = project.path().canonicalize()?;
    let worker = root.join("fixture-worker");
    std::fs::write(&worker, "#!/bin/sh\nwhile IFS= read -r line; do :; done\n")?;
    std::fs::set_permissions(&worker, std::fs::Permissions::from_mode(0o700))?;
    let mut app = App::new(root.clone(), "127.0.0.1:0".into(), root.join("state"), Arc::new(crate::Hub::new()));
    app.claude_program = Some(worker);
    let app = Arc::new(app);
    let session = app.hub.edit_threads(|store| {
        let session = store.create(None)?;
        store.set_partner_permission(&session, PermissionMode::AllowAll)?;
        store.set_roles(&session, None, Some(fuzukue_proto::DelegateSettings {
            model: "claude-sonnet-5-5".into(), effort: "medium".into(),
        }))?;
        Ok(session)
    })?;
    let run = start_desk(&app, &root, &session, backend, scenario.kind()?).await?;
    scenario.apply_restriction(&app, &session)?;

    let call = |name, arguments| call(&app, &session, None, Some(backend), name, arguments);
    let result = call("exec", json!({"command": "printf synthetic"})).await?;
    assert_eq!(result["isError"], !allowed, "{backend:?} {scenario:?}: {result}");
    if allowed {
        assert_eq!(result["structuredContent"]["exit_code"], 0);
        assert_eq!(result["structuredContent"]["stdout"]["text"], "synthetic");
    }

    let _hold = if allowed { None } else { Some(app.worker_admission().hold_all_slots().await) };
    let mut events = app.hub.subscribe(u64::MAX).1;
    let approve_delegation = async {
        if matches!(scenario, Scenario::ExternalInput | Scenario::Watch | Scenario::Marked | Scenario::GitHub) {
            loop {
                if let ServerEvent::ApprovalRequested { request_id, summary, .. } = events.recv().await?.event {
                    assert!(summary.starts_with("MCP delegate:"), "{summary}");
                    crate::resolve_approval(&app, request_id, "accept".into(), false).await?;
                    break;
                }
            }
        }
        Ok(())
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(call("delegate", json!({"prompt": "Check synthetic data"})), approve_delegation)
    }).await.with_context(|| format!("{backend:?} {scenario:?}: delegation did not return"))??;
    if matches!(scenario, Scenario::Plan) {
        assert_eq!(result["isError"], true, "{backend:?} {scenario:?}: {result}");
    } else {
        let id = result["structuredContent"]["job"].as_str()
            .with_context(|| format!("{backend:?} {scenario:?}: {result}"))?;
        if allowed {
            let job = app.delegates.running.lock().unwrap().get(id).cloned().context("Missing fixture worker")?;
            tokio::time::timeout(Duration::from_secs(10), async {
                while app.delegates.exec_scope(id).is_err() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }).await.with_context(|| format!("{backend:?} {scenario:?}: worker received no exec scope"))?;
            let commands = mcp_call(&app, &session, Some(id), None, Some(&job.key), "exec", json!({"command": "printf worker"})).await?;
            assert_eq!(commands["structuredContent"]["stdout"]["text"], "worker", "{backend:?} {scenario:?}: {commands}");
        } else {
            let record = app.drain.records(&app.state_dir)?.into_iter().find(|record| record.id == id)
                .context("Missing queued delegation")?;
            let Work::Delegate(assignment) = record.work else { panic!("Expected a delegated assignment"); };
            assert!(!assignment.exec_trusted, "{backend:?} {scenario:?}");
        }
        app.delegates.cancel_job(id, "Fixture completed")?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while app.delegates.is_running(&session) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await?;
    }
    finish_desk(&root, run).await
}

#[tokio::test]
async fn exec_and_delegation_follow_front_desk_turn_authority() -> Result<()> {
    for backend in [AgentBackend::Claude, AgentBackend::Codex] {
        for (scenario, allowed) in [
            (Scenario::User, true),
            (Scenario::Keep, true),
            (Scenario::Digest, true),
            (Scenario::Nudge, true),
            (Scenario::ExternalInput, false),
            (Scenario::Watch, false),
            (Scenario::Marked, false),
            (Scenario::GitHub, false),
            (Scenario::NonFullAccess, false),
            (Scenario::Plan, false),
        ] {
            check_desk_exec_and_delegation(scenario, backend, allowed).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn automatic_approval_outcome_exec_still_queues_protected_commands() -> Result<()> {
    use crate::full_approval::guard::Reason::{Administrator, Credentials, DestructiveGit, ExternalWrite};
    use fuzukue_proto::{ApprovalRisk, ApprovalState};

    for backend in [AgentBackend::Claude, AgentBackend::Codex] {
        for kind in [TurnKind::UserConversation, TurnKind::Conversation] {
            let project = tempfile::tempdir()?;
            let root = project.path().canonicalize()?;
            let app = Arc::new(App::new(root.clone(), "127.0.0.1:0".into(), root.join("state"), Arc::new(crate::Hub::new())));
            let session = app.hub.edit_threads(|store| store.create(None))?;
            app.hub.edit_threads(|store| store.set_partner_permission(&session, PermissionMode::AllowAll))?;
            // Approval outcomes are delivered as Conversation turns carrying result data.
            let run = start_desk(&app, &root, &session, backend, kind).await?;
            for (command, reason) in [
                ("git -C missing-repository push", ExternalWrite),
                ("curl -X POST --version", ExternalWrite),
                ("git -C missing-repository reset --hard HEAD", DestructiveGit),
                ("sudo --help", Administrator),
                ("git credential -h", Credentials),
            ] {
                let result = call(&app, &session, None, Some(backend), "exec", json!({"command": command})).await?;
                let data = &result["structuredContent"];
                assert_eq!(data["status"], "pending", "{backend:?} {command}: {result}");
                let id = data["approval_id"].as_str().context("Missing approval ID")?;
                let (card, action) = app.hub.approval_record(id)?.context("Missing approval card")?;
                assert_eq!(card.state, ApprovalState::Pending);
                assert_eq!(card.risk, ApprovalRisk::High);
                assert!(card.reason.contains(reason.describe()), "{command}: {}", card.reason);
                assert_eq!(action.tool, "exec");
            }
            finish_desk(&root, run).await?;
        }
    }
    Ok(())
}
