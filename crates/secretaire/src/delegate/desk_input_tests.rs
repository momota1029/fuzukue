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
    let mut headers = HeaderMap::new();
    if job.is_some() {
        headers.insert(header::AUTHORIZATION, "Bearer synthetic-worker-key".parse()?);
    } else if backend == Some(AgentBackend::Codex) {
        headers.insert(header::AUTHORIZATION, "Bearer synthetic-desk-key".parse()?);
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

    let kind = if matches!(scenario, Scenario::ExternalInput) { TurnKind::ExternalInput } else { TurnKind::Conversation };
    let codex_run = if backend == AgentBackend::Codex {
        use crate::codex::{Codex, PartnerOptions};
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/shots/codex");
        let codex = Codex::spawn_command(
            Command::new(fixture), &root, app.hub.clone(), app.usage.clone(), app.session_stats.clone(),
        ).await?;
        let (thread, _) = codex.open_partner(&session, None, PartnerOptions {
            settings: ChatSettings { permission_mode: PermissionMode::AllowAll, ..Default::default() },
            context: String::new(),
            mcp_url: "http://127.0.0.1:1/mcp".into(),
            mcp_key: "synthetic-desk-key".into(),
            agent_settings: Default::default(),
            mail_enabled: false,
        }).await?;
        app.codex.lock().await.replace(codex.clone());
        let (submitted, ready) = oneshot::channel();
        let run = tokio::spawn(async move {
            codex.run_turn_with_images(&thread, "private-memory turn fixture", &[], kind, None, None,
                || Ok(()), || { let _ = submitted.send(()); }).await
        });
        tokio::time::timeout(Duration::from_secs(5), ready).await??;
        Some(run)
    } else {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "while IFS= read -r line; do :; done"]);
        let desk = crate::ClaudeSession::spawn_command(cmd, session.clone(), root.clone(), &app, Box::new(|_| {}))?;
        assert!(desk.try_background_prompt("Synthetic automatic turn".into(), kind, None, Default::default()).await?);
        app.sessions.lock().await.insert(session.clone(), desk);
        None
    };
    match scenario {
        Scenario::Marked => app.hub.mark_external_approval_input(&session),
        Scenario::GitHub => app.issue_threads.test_start_automatic_turn(&session, fuzukue_proto::GitHubPolicy::Allow),
        Scenario::NonFullAccess => app.hub.edit_threads(|store| store.set_partner_permission(&session, PermissionMode::Auto))?,
        Scenario::Plan => app.hub.edit_threads(|store| store.set_partner_permission(&session, PermissionMode::Plan))?,
        _ => {}
    }

    let text = "Synthetic follow-up";
    let result = if answer {
        call(&app, &session, None, Some(backend), "answer_worker", json!({"question_id": "question", "answer": text})).await?
    } else {
        call(&app, &session, None, Some(backend), "message_worker", json!({"job": job, "text": text})).await?
    };
    if let Some(run) = codex_run {
        std::fs::write(root.join("release-private-memory-turn"), "")?;
        tokio::time::timeout(Duration::from_secs(5), run).await???;
    }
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
    assert_eq!(app.delegates.worker_approval_trusted(&target, job), !matches!(scenario, Scenario::ExternalInput | Scenario::Marked | Scenario::GitHub));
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
        Scenario::ExternalInput, Scenario::Marked, Scenario::GitHub, Scenario::NonFullAccess, Scenario::Plan,
        Scenario::Revoked, Scenario::WithoutExec, Scenario::CrossThread,
    ] {
        for answer in [true, false] {
            check_worker_exec_after_desk_input(scenario, answer, AgentBackend::Claude).await?;
        }
    }
    Ok(())
}
