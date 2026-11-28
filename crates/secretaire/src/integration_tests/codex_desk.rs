use super::*;
use fuzukue_proto::{AgentCaller, ChatSettings, DelegateReport, Tier, TierRequest};

const LUNA: &str = "gpt-6-luna";
const TERRA: &str = "gpt-6.1-terra";
const SOL: &str = "gpt-6.1-sol";

async fn setup(project: &TempProject, codex_only: bool) -> Result<(Arc<Workspace>, String, PathBuf)> {
    let root = project.path();
    let app = Arc::new(Workspace::new(root.into(), "127.0.0.1:7878".into(), root.join(".fuzukue"), Arc::new(Hub::new())));
    let session = app.hub.edit_threads(|store| store.create_titled(None, Some("Book chapter".into())))?;
    let log = project.path().join("desk-fixture-rpc.jsonl");
    stub_codex_with_catalog(&app, &log, None, codex_only).await?;
    Ok((app, session, log))
}

async fn prompt(app: &Arc<Workspace>, session: &str, text: &str) -> Result<()> {
    handle(app, ClientMsg::Prompt { session: session.into(), text: text.into() }).await
}

async fn worker(
    app: &Arc<Workspace>, session: &str, text: &str, tier: Tier, touches: Vec<String>,
) -> Result<(bool, DelegateReport)> {
    let (_, mut events) = app.hub.subscribe(u64::MAX);
    let job = crate::delegate::start(app, session, text.into(), None, None, AgentCaller::FrontDesk,
        TierRequest { tier: Some(tier), ..Default::default() }, Some(touches)).await?;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let ServerEvent::ToolResult { item, ok, output, .. } = events.recv().await?.event {
                if item == job {
                    return Ok((ok, serde_json::from_str(&output)?));
                }
            }
        }
    }).await?
}

fn requests(log: &Path, method: &str) -> Result<Vec<Value>> {
    Ok(fs::read_to_string(log)?.lines().map(serde_json::from_str::<Value>)
        .collect::<serde_json::Result<Vec<_>>>()?.into_iter()
        .filter(|request| request["method"] == method).collect())
}

#[tokio::test]
async fn codex_only_routes_the_desk_and_work_by_role() -> Result<()> {
    let project = TempProject::new()?;
    let (app, session, log) = setup(&project, true).await?;
    prompt(&app, &session, "Please discuss the chapter").await?;
    let starts = requests(&log, "thread/start")?;
    assert_eq!(starts[0]["params"]["model"], TERRA);
    let settings = app.prepare_partner_turn_settings(&session).await;
    assert_eq!(settings.effort.as_deref(), Some("medium"));
    assert_eq!(app.automatic_summary_model(false).model.as_deref(), Some(LUNA));
    assert_eq!(app.escalation_model(&session).await?.model.as_deref(), Some(SOL));

    for (tier, expected, effort) in [
        (Tier::Light, LUNA, "low"), (Tier::Standard, TERRA, "medium"), (Tier::Heavy, SOL, "high"),
    ] {
        let (ok, report) = worker(&app, &session, "Read the notes", tier, vec![]).await?;
        assert!(ok, "{}", report.text);
        let selection = &report.attempts[0].selection;
        assert_eq!(selection.model.as_deref(), Some(expected));
        assert_eq!(selection.effort.as_deref(), Some(effort));
    }

    let explicit = ChatSettings { model: Some(SOL.into()), effort: Some("low".into()), ..Default::default() };
    app.hub.edit_threads(|store| store.set_roles(&session, Some(explicit.clone()), None))?;
    let resolved = app.prepare_partner_turn_settings(&session).await;
    assert_eq!((resolved.model, resolved.effort), (explicit.model, explicit.effort));
    app.hub.edit_threads(|store| store.set_roles(&session, None, Some(fuzukue_proto::DelegateSettings {
        model: SOL.into(), effort: "high".into(),
    })))?;
    let (_, report) = worker(&app, &session, "Read the pinned notes", Tier::Light, vec![]).await?;
    assert_eq!(report.attempts[0].selection.model.as_deref(), Some(SOL));

    app.hub.edit_threads(|store| store.set_partner_model_inherited(&session))?;
    fs::write(app.state_dir.join("fuzukue.toml"), "[models.front_desk]\n")?;
    assert!(app.prepare_partner_turn_settings(&session).await.model.is_none());
    Ok(())
}

#[tokio::test]
async fn existing_claude_defaults_keep_the_old_routes() -> Result<()> {
    let project = TempProject::new()?;
    let (app, session, _) = setup(&project, false).await?;
    assert!(app.prepare_partner_turn_settings(&session).await.model.is_none());
    assert_eq!(app.automatic_summary_model(true), fuzukue_proto::AgentSelection::summary_default());
    Ok(())
}

#[tokio::test]
async fn bounded_edit_retries_with_the_failure_then_escalates_once() -> Result<()> {
    let project = TempProject::new()?;
    let (app, session, _) = setup(&project, true).await?;
    for (case, expected_ok, expected_models) in [
        ("repaired", true, &[LUNA, LUNA, TERRA][..]),
        ("stuck", false, &[LUNA, LUNA, TERRA][..]),
        ("backend-error", true, &[LUNA, LUNA][..]),
        ("needs-user", false, &[LUNA][..]),
    ] {
        let (_, mut events) = app.hub.subscribe(u64::MAX);
        let (ok, report) = worker(&app, &session, &format!("codex-desk-fixture:edit {case}"),
            Tier::Light, vec!["chapter.tex".into()]).await?;
        assert_eq!(ok, expected_ok, "{}", report.text);
        assert_eq!(report.attempts.iter().map(|attempt| attempt.selection.model.as_deref().unwrap())
            .collect::<Vec<_>>(), expected_models);
        if expected_models.len() == 3 {
            assert!(report.attempts[0].escalation_reason.is_none());
            assert!(report.attempts[1].escalation_reason.as_deref().unwrap().contains("undefined label"));
        }
        if !ok {
            let key = if case == "needs-user" { "server-bounded-edit-needs-user" } else { "server-bounded-edit-failed" };
            let notice = wait_notice(&mut events, key).await?;
            assert_eq!(notice.args["attempts"], expected_models.len().to_string());
            let detail = if case == "needs-user" { "Choose the chapter title." } else { "undefined label" };
            assert!(notice.args["detail"].contains(detail));
        }
    }
    Ok(())
}

async fn wait_notice(
    events: &mut tokio::sync::broadcast::Receiver<Envelope>, key: &str,
) -> Result<fuzukue_proto::LocalizedMessage> {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let ServerEvent::LocalNotice { localized: Some(message), .. } = events.recv().await?.event {
                if message.key == key {
                    return Ok(message);
                }
            }
        }
    }).await?
}

#[tokio::test]
async fn long_desk_offer_keeps_the_session_and_is_emitted_once() -> Result<()> {
    let project = TempProject::new()?;
    let (app, session, log) = setup(&project, true).await?;
    let (_, mut events) = app.hub.subscribe(u64::MAX);
    prompt(&app, &session, "codex-desk-fixture:long. Keep the chapter title chosen earlier.").await?;
    wait_notice(&mut events, "command-codex-rollover-review").await?;
    let id = app.session_records.lock().unwrap()[&session].codex_thread_id.clone();
    assert!(id.is_some());

    prompt(&app, &session, "codex-desk-fixture:long. Continue with the same decisions.").await?;
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if let ServerEvent::TurnEnded { session: id, actor: Actor::Codex { parent_tool_use: None, .. } } = events.recv().await?.event {
                if id == session {
                    return Ok::<_, anyhow::Error>(());
                }
            }
        }
    }).await??;
    let _boundary = app.prompt_start.lock().await;
    assert_eq!(app.session_records.lock().unwrap()[&session].codex_thread_id, id);
    assert!(requests(&log, "thread/compact/start")?.is_empty());
    assert_eq!(requests(&log, "thread/start")?.len(), 1);
    let (history, _) = app.hub.subscribe(0);
    assert_eq!(history.iter().filter(|envelope| matches!(&envelope.event,
        ServerEvent::LocalNotice { localized: Some(message), .. }
        if message.key == "command-codex-rollover-review")).count(), 1);
    Ok(())
}
