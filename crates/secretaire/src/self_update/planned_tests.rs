use super::super::{drain, drain_tests::load, *};
use crate::{App, Workspace};
use fuzukue_proto::{Actor, GitHubPolicy, ServerEvent};

fn set_running(workspace: &Workspace, session: &str, running: bool) {
    workspace.hub.publish(ServerEvent::TurnActivity {
        session: session.into(),
        running,
    });
}

fn start_requester(workspace: &Workspace, session: &str) -> RequestingTurn {
    let proof = crate::mail::session_key();
    workspace.hub.publish_partner_turn_started(session, None, false, Some(proof.clone()));
    RequestingTurn::capture(workspace, session, &proof).unwrap()
}

#[tokio::test]
async fn a_lean_sweep_yields_to_a_planned_shutdown_and_resumes_after_cancel() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let package = desk.project_dir.join("lean/A");
    fs::create_dir_all(desk.project_dir.join("cards"))?;
    fs::create_dir_all(&package)?;
    fs::write(desk.project_dir.join("deck.toml"), "title = 'Synthetic deck'\n")?;
    fs::write(desk.project_dir.join("cards/example.md"),
        "---\nid: example\nkind: definition\nlean: [A.x]\n---\n")?;
    fs::write(package.join("lakefile.toml"), "name = 'A'\n")?;
    // The first audit hangs. Later audits finish at once.
    let tools = tempfile::tempdir()?;
    let lake = tools.path().join("lake");
    fs::write(&lake, r#"ctl=$(dirname "$0")
[ "$1" = build ] && exit 0
cat >/dev/null
if [ ! -f "$ctl/child" ]; then
  sleep 300 & echo $! > "$ctl/pid"; mv "$ctl/pid" "$ctl/child"; wait
fi
echo "'A.x' does not depend on any axioms"
echo 'fuzukue audit complete'
"#)?;
    assert!(desk.lean.lake.set(vec!["/bin/sh".into(), lake.into()]).is_ok());

    let sweep = desk.check_lean(desk.front.default_folder(), crate::lean::Run::Open);
    let child = tools.path().join("child");
    tokio::time::timeout(Duration::from_secs(20), async {
        while !child.is_file() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await?;
    update.check_planned(&app, None).await.expect("a Lean sweep must not count as active work");
    update.begin_planned_wait(&app, DrainReason::Shutdown, None).await?;
    let decls = tokio::time::timeout(Duration::from_secs(10), sweep).await???;
    assert!(decls.iter().any(|(name, _)| name == "(lean)"), "{decls:?}");
    let pid = fs::read_to_string(&child)?;
    tokio::time::timeout(Duration::from_secs(10), async {
        while fs::read_to_string(format!("/proc/{}/stat", pid.trim()))
            .is_ok_and(|stat| stat.rsplit_once(") ").is_some_and(|(_, tail)| !tail.starts_with(['Z', 'X'])))
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await?;

    // Reopen admission, as a cancelled drain does.
    *update.wait_control.lock().unwrap() = WaitControl::Closed;
    tokio::time::timeout(Duration::from_secs(20), async {
        while !desk.lean_status.lock().unwrap().contains(&("A.x".into(), "proved".into())) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await?;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn planned_cutoff_retries_busy_sessions_with_admission_open() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let sessions = desk.sessions.lock().await;
    let cutoff = update.begin_planned_wait(&app, DrainReason::Shutdown, None);
    tokio::pin!(cutoff);
    assert!(futures_util::poll!(&mut cutoff).is_pending());
    drop(update.admit("Work during preflight")?);
    assert!(update.subscribe_drain().borrow().is_none());

    drop(sessions);
    cutoff.await?;
    assert!(!update.admission_open());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn planned_preflight_refuses_persistently_busy_sessions() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let _sessions = desk.sessions.lock().await;
    let error = update.check_planned(&app, None).await.unwrap_err();
    assert!(error.to_string().contains("activity unknown: Claude sessions registry"), "{error:#}");
    assert!(update.admission_open());
    assert!(update.subscribe_drain().borrow().is_none());
    assert!(!*update.swapping.borrow());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn planned_drain_retries_busy_codex_and_requires_an_idle_scan() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let reason = DrainReason::Update;
    let id = update.begin_planned_wait(&app, reason, None).await?;
    let wait = WaitGuard { control: &update.wait_control, id, reason };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);

    let codex = desk.codex.try_lock().unwrap();
    let drained = update.wait_for_planned(&app, &wait, None, deadline);
    tokio::pin!(drained);
    assert!(futures_util::poll!(&mut drained).is_pending());
    assert!(update.admit("Work during cutoff").is_err());
    drop(codex);
    assert!(matches!(drained.await?, WaitOutcome::Ready(_)));
    Ok(())
}

#[test]
fn planned_drain_rechecks_contention_during_the_final_scan() -> Result<()> {
    tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(1).build()?
        .block_on(async {
            let dir = tempfile::tempdir()?;
            let (app, update, desk) = load(dir.path())?;
            let reason = DrainReason::Update;
            let id = update.begin_planned_wait(&app, reason, None).await?;
            let wait = WaitGuard { control: &update.wait_control, id, reason };
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);

            // Queue the transcript flush behind a blocking job so the first scan
            // completes before Codex becomes unavailable to the final scan.
            let (release, blocked) = std::sync::mpsc::channel();
            let job = tokio::task::spawn_blocking(move || blocked.recv());
            let drained = update.wait_for_planned(&app, &wait, None, deadline);
            tokio::pin!(drained);
            assert!(futures_util::poll!(&mut drained).is_pending());
            assert!(update.gate.try_write().is_err());
            let codex = desk.codex.try_lock().unwrap();
            release.send(())?;
            job.await??;

            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    assert!(futures_util::poll!(&mut drained).is_pending());
                    if update.gate.try_write().is_ok() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }).await?;
            drop(codex);
            assert!(matches!(drained.await?, WaitOutcome::Ready(_)));
            Ok(())
        })
}

#[tokio::test(start_paused = true)]
async fn planned_drain_refuses_persistently_busy_codex() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let reason = DrainReason::Update;
    let id = update.begin_planned_wait(&app, reason, None).await?;
    let wait = WaitGuard { control: &update.wait_control, id, reason };
    let _codex = desk.codex.try_lock().unwrap();
    let started = tokio::time::Instant::now();
    let deadline = started + Duration::from_secs(10);

    let Err(error) = update.wait_for_planned(&app, &wait, None, deadline).await else {
        panic!("a busy Codex registry must prevent readiness");
    };
    assert!(error.to_string().contains("activity unknown: Codex registry"), "{error:#}");
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_secs(2));
    assert!(elapsed < Duration::from_secs(3));
    assert!(!*update.swapping.borrow());
    drop(wait);
    assert!(update.admission_open());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn package_shutdown_retries_workspace_registry_contention() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, _) = load(dir.path())?;
    let registry = app.lock_workspace_registry_for_test();
    let error = update.shutdown_for_package(&app).await.unwrap_err();
    assert!(error.to_string().contains("activity unknown: workspace registry"), "{error:#}");
    assert!(update.admission_open());
    assert!(!*update.shutdown_ready.borrow());

    let shutdown = update.shutdown_for_package(&app);
    tokio::pin!(shutdown);
    assert!(futures_util::poll!(&mut shutdown).is_pending());
    assert!(!update.admission_open());
    drop(registry);
    shutdown.await?;
    assert!(*update.shutdown_ready.borrow());
    Ok(())
}

#[tokio::test]
async fn preflight_exempts_only_the_authenticated_requesting_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    let other_session = desk.hub.edit_threads(|store| store.create(None))?;
    let other_path = dir.path().join("other");
    fs::create_dir(&other_path)?;
    let other = app.select(Some(&app.register(other_path.to_str().unwrap())?))?;
    let other_workspace_session = other.hub.edit_threads(|store| store.create(None))?;

    // Simulate a server turn registered before the backend acknowledges start.
    let requester = start_requester(&desk, &session);
    assert!(update
        .check_planned(&app, None).await
        .unwrap_err()
        .to_string()
        .contains("1 active turns"));
    assert!(update.check_planned(&app, Some(&requester)).await.is_ok());

    set_running(&desk, &other_session, true);
    set_running(&other, &other_workspace_session, true);
    let error = update
        .start(app.clone(), false, None, Some(requester.clone())).await
        .unwrap_err();
    assert!(error.to_string().contains("2 active turns"), "{error:#}");
    assert!(!update.root.join("lock").exists());
    assert!(update.subscribe_drain().borrow().is_none());

    set_running(&desk, &other_session, false);
    set_running(&other, &other_workspace_session, false);
    let work = desk.admit_work("Idle plan review")?;
    assert!(update.check_planned(&app, Some(&requester)).await.is_ok());
    set_running(&other, &other_workspace_session, true);
    let error = update.check_planned(&app, Some(&requester)).await.unwrap_err();
    assert!(error.to_string().contains("Idle plan review"), "{error:#}");
    set_running(&other, &other_workspace_session, false);
    drop(work);

    // A new turn in the same thread cannot inherit the earlier request.
    set_running(&desk, &session, false);
    set_running(&desk, &session, true);
    assert!(update
        .check_planned(&app, Some(&requester)).await
        .unwrap_err()
        .to_string()
        .contains("1 active turns"));
    Ok(())
}

#[tokio::test]
async fn planned_update_waits_for_the_requester_and_closes_admission() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    let requester = start_requester(&desk, &session);
    let wait = begin(&app, &update, &requester).await?;
    assert!(desk.admit_work("Test work").is_err());
    assert!(update
        .begin_planned_wait(&app, DrainReason::Update, Some(&requester)).await
        .is_err());

    let mut status = update.subscribe_drain();
    let finish = async {
        status
            .wait_for(|status| {
                status
                    .as_ref()
                    .is_some_and(|status| status.jobs_running == 1)
            })
            .await?;
        assert!(!*update.swapping.borrow());
        // File changes and editor-close consistency checks can leave durable
        // work while the requester finishes and replay is suspended.
        desk.schedule_build("deck".into());
        desk.drain.enqueue(
            &desk.state_dir,
            "deck",
            "review".into(),
            drain::Work::HumanReview {
                root: desk.project_dir.join("deck"),
                baseline: Default::default(),
            },
        )?;
        set_running(&desk, &session, false);
        Ok::<_, anyhow::Error>(())
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let (result, ()) = tokio::try_join!(
        update.wait_for_planned(&app, &wait, Some(&requester), deadline),
        finish
    )?;
    assert!(matches!(result, WaitOutcome::Ready(_)));
    let records = desk.drain.records(&desk.state_dir)?;
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|record| !record.claimed));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn planned_update_waits_past_the_unknown_retry_limit_for_requester_state() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    let mut command = Command::new("sh");
    command.args(["-c", "while IFS= read -r _; do :; done"]);
    let claude = crate::ClaudeSession::spawn_command(
        command,
        session.clone(),
        desk.project_dir.clone(),
        &desk,
        Box::new(|_| {}),
    )?;
    desk.sessions.lock().await.insert(session.clone(), claude.clone());
    let requester = start_requester(&desk, &session);

    // Preflight still requires a readable state even for the authenticated requester.
    let state = claude.lock_turn_state_for_test().await;
    let error = update.check_planned(&app, Some(&requester)).await.unwrap_err();
    assert!(error.to_string().contains("activity unknown: Claude session state"), "{error:#}");
    assert!(update.admission_open());
    drop(state);

    let wait = begin(&app, &update, &requester).await?;
    let state = claude.lock_turn_state_for_test().await;
    set_running(&desk, &session, false);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let drained = update.wait_for_planned(&app, &wait, Some(&requester), deadline);
    tokio::pin!(drained);
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(3)) => {}
        result = &mut drained => {
            result?;
            panic!("the requester still held its state lock");
        }
    }
    let status = update.subscribe_drain();
    assert!(status.borrow().as_ref().unwrap().blocking.threads.iter().any(|thread| {
        thread.id == session && thread.checking && !thread.running
    }));
    assert!(!update.admission_open());
    drop(state);

    assert!(matches!(drained.await?, WaitOutcome::Ready(_)));
    assert!(tokio::time::Instant::now() < deadline);
    Ok(())
}

#[tokio::test]
async fn planned_update_waits_for_a_running_plan_review_and_can_cancel() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let script = dir.path().join("mock-claude");
    fs::write(script, r#"#!/bin/sh
case "$1" in --help) echo 'Claude'; exit 0;; esac
touch planner-started
while [ ! -f planner-release ]; do sleep 0.02; done
printf '%s\n' '{"status":"active","done_condition":"Verify behavior","next":[{"task":"Run tests","reason":"Verify behavior"}]}'
"#)?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    desk.agent_settings.lock().unwrap().overrides.insert("planner".into(),
        fuzukue_proto::AgentSelection::from_model(Some("claude-sonnet-5-5".into()), None));
    let plan = tokio::spawn({
        let desk = desk.clone();
        let session = session.clone();
        async move {
            crate::planner::start_plan(&desk, &session, "Verify behavior".into(), "Review fixture".into(),
                false, None, Default::default(), None).await
        }
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !desk.project_dir.join("planner-started").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }).await?;
    assert!(!desk.hub.thread_active(&session));

    let requester = start_requester(&desk, &session);
    let mut status = update.subscribe_drain();
    for cancel in [true, false] {
        let wait = begin(&app, &update, &requester).await?;
        assert!(desk.admit_idle_planner("Idle plan review").is_none());
        assert!(desk.admit_idle_planner("Idle plan dispatch").is_none());
        let observe = async {
            status.wait_for(|status| status.as_ref().is_some_and(|status|
                status.blocking.admitted_operations == ["Plan review"])).await?;
            if cancel {
                update.control_wait(wait.id, WaitAction::Cancel)?;
            } else {
                fs::write(desk.project_dir.join("planner-release"), "")?;
                set_running(&desk, &session, false);
            }
            Ok::<_, anyhow::Error>(())
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let (outcome, ()) = tokio::try_join!(
            update.wait_for_planned(&app, &wait, Some(&requester), deadline),
            observe,
        )?;
        assert_eq!(matches!(outcome, WaitOutcome::Cancelled), cancel);
        drop(outcome);
        drop(wait);
        assert!(desk.admit_idle_planner("Idle plan review").is_some());
    }
    plan.await??;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn planned_update_aborts_at_the_deadline_without_interrupting_the_requester() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    let requester = start_requester(&desk, &session);
    let wait = begin(&app, &update, &requester).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    let Err(error) = update
        .wait_for_planned(&app, &wait, Some(&requester), deadline)
        .await
    else {
        panic!("the requester was still running at the deadline");
    };
    assert!(error
        .to_string()
        .contains("requesting front-desk turn to finish"));
    assert!(desk.hub.thread_running(&session));
    assert_eq!(
        update.subscribe_drain().borrow().as_ref().unwrap().progress,
        DrainProgress::Draining
    );
    assert!(!*update.swapping.borrow());
    drop(wait);
    assert!(desk.admit_work("Test work").is_ok());
    Ok(())
}

async fn begin<'a>(app: &App, update: &'a Update, requester: &RequestingTurn) -> Result<WaitGuard<'a>> {
    let reason = DrainReason::Update;
    let id = update.begin_planned_wait(app, reason, Some(requester)).await?;
    Ok(WaitGuard {
        control: &update.wait_control,
        id,
        reason,
    })
}

#[tokio::test]
async fn active_queue_refuses_close_and_archived_github_and_held_input_do_not() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let (session, stale) = desk
        .hub
        .edit_threads(|store| Ok((store.create(None)?, store.create(None)?)))?;
    desk.hub.edit_threads(|store| {
        store.restore_github_after_rollback(
            &stale,
            &drain::GitHubHold {
                policy: GitHubPolicy::Allow,
                classes: None,
                pending: vec![],
                responses: vec![vec!["missing-github-event".into()]],
            },
        )
    })?;
    assert!(crate::issue_threads::queued_for_dispatch(&desk).is_empty());

    let event = fuzukue_proto::GitHubActivity {
        id: "comment".into(),
        link: fuzukue_proto::GitHubLink {
            repo: "owner/repo".into(),
            number: 1,
        },
        actor: "owner".into(),
        author: fuzukue_proto::GitHubAuthor::Owner,
        kind: fuzukue_proto::GitHubActivityKind::Comment,
        excerpt: "Queued comment".into(),
        body: None,
        url: "https://github.com/owner/repo/issues/1".into(),
        at: chrono::Utc::now().to_rfc3339(),
        review_comment: None,
        intake: false,
    };
    desk.hub.edit_threads(|store| {
        store.github_set_intake(&session, &event.link.repo, None)?;
        assert!(store
            .github_deliver(&session, &event.link, std::slice::from_ref(&event), true)?
            .is_some());
        store.github_request(&session, &[event.id], &[])
    })?;
    assert_eq!(
        crate::issue_threads::queued_for_dispatch(&desk),
        [session.clone()]
    );
    desk.drain.enqueue(
        &desk.state_dir,
        &session,
        "held".into(),
        drain::Work::Prompt {
            text: "queued input".into(),
            paths: vec![],
            reply_blocks: false,
            reply_interactions: false,
        },
    )?;
    assert!(update
        .request_shutdown(app.clone(), Duration::from_secs(5), false).await
        .unwrap_err()
        .to_string()
        .contains("1 queued work items or paused threads"));

    desk.hub.set_thread_archived(&session, true)?;
    assert!(crate::issue_threads::queued_for_dispatch(&desk).is_empty());
    assert!(desk
        .hub
        .read_threads(|store| store.github_response(&session))
        .is_some());
    assert_eq!(desk.drain.records(&desk.state_dir)?.len(), 1);
    update.request_shutdown(app, Duration::from_secs(5), false).await?;
    let mut ready = update.shutdown_ready.subscribe();
    tokio::time::timeout(Duration::from_secs(5), ready.wait_for(|ready| *ready)).await??;
    Ok(())
}

#[tokio::test]
async fn package_shutdown_refuses_work_and_closes_admission_before_exit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    let permit = update.admit("Fixture background work")?;
    assert!(update.shutdown_for_package(&app).await.is_err());
    drop(permit);
    set_running(&desk, &session, true);
    assert!(update.shutdown_for_package(&app).await.is_err());
    assert!(update.admission_open());
    assert!(!*update.shutdown_ready.borrow());
    set_running(&desk, &session, false);
    assert!(update.shutdown_for_package(&app).await.is_ok());
    assert!(*update.shutdown_ready.borrow());
    assert!(update.admit("Work after package cutoff").is_err());
    assert!(update.hold_input(|| Ok(())).is_err());
    Ok(())
}

#[tokio::test]
async fn archived_in_memory_desk_queue_refuses_planned_shutdown() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    crate::delegate::wake_for_update_result(&desk, &session, "fixture result".into());
    desk.hub.set_thread_archived(&session, true)?;
    assert!(desk.drain.records(&desk.state_dir)?.is_empty());
    let error = update.request_shutdown(app, Duration::from_secs(5), false).await.unwrap_err();
    assert!(error.to_string().contains("1 queued work items or paused threads"), "{error:#}");
    Ok(())
}

#[tokio::test]
async fn a_scheduled_deck_build_is_busy_without_a_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    desk.drain.enqueue(
        &desk.state_dir,
        "deck",
        "build".into(),
        drain::Work::Build {
            deck: "deck".into(),
        },
    )?;
    let error = update
        .request_shutdown(app, Duration::from_secs(5), false).await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("1 queued work items or paused threads"),
        "{error:#}"
    );
    Ok(())
}

#[tokio::test]
async fn approval_holding_a_mutation_guard_blocks_even_the_requesting_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    let requester = start_requester(&desk, &session);
    let (_, mut events) = desk.hub.subscribe(u64::MAX);
    let pending = tokio::spawn({
        let desk = desk.clone();
        let session = session.clone();
        async move {
            let change = crate::mutations::Mutation::new(&desk, &session, "pending write".into())?;
            change
                .approve(
                    "planned-close-test",
                    Actor::Claude,
                    fuzukue_proto::LocalizedMessage::new("planned_close_test", []),
                )
                .await
        }
    });
    let request_id = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ServerEvent::ApprovalRequested { request_id, .. } = events.recv().await?.event {
                return Ok::<_, anyhow::Error>(request_id);
            }
        }
    })
    .await??;
    let error = update
        .start(app.clone(), false, None, Some(requester.clone())).await
        .unwrap_err();
    assert!(error.to_string().contains("1 approvals"), "{error:#}");
    assert!(error.to_string().contains("1 mutations"));
    assert!(desk.hub.live_approval_threads().contains(&session));
    assert!(!pending.is_finished());
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    assert!(desk.hub.has_seen_approval(&request_id));
    assert!(update.check_planned(&app, Some(&requester)).await.is_ok());
    Ok(())
}

#[tokio::test]
async fn archived_claude_usage_pause_is_busy_after_turn_ended() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    let mut command = Command::new("sh");
    command.env("RESET_AT", (crate::usage::now() + 3600).to_string()).arg("-c").arg(r#"
IFS= read -r prompt || exit 1
printf '{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"status":"rejected","resetsAt":%s}}}}\n' "$RESET_AT"
IFS= read -r interrupt || exit 1
printf '%s\n' '{"type":"result","is_error":false}'
while IFS= read -r _; do :; done
"#);
    let (_, mut events) = desk.hub.subscribe(u64::MAX);
    let claude = crate::ClaudeSession::spawn_command(
        command,
        session.clone(),
        desk.project_dir.clone(),
        &desk,
        Box::new(|_| {}),
    )?;
    desk.sessions
        .lock()
        .await
        .insert(session.clone(), claude.clone());
    claude.prompt("start fixture turn").await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ServerEvent::TurnEnded { session: ended, .. } = events.recv().await?.event {
                if ended == session {
                    return Ok::<_, anyhow::Error>(());
                }
            }
        }
    })
    .await??;
    assert!(!desk.hub.thread_running(&session));
    tokio::time::timeout(Duration::from_secs(5), async {
        while claude.swap_activity() != Some((false, false, true)) {
            tokio::task::yield_now().await;
        }
    }).await?;
    desk.hub.set_thread_archived(&session, true)?;
    let error = update
        .request_shutdown(app, Duration::from_secs(5), false).await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("1 queued work items or paused threads"),
        "{error:#}"
    );
    Ok(())
}

#[tokio::test]
async fn tracked_background_command_remains_busy_after_its_turn() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    let mut command = Command::new("sh");
    command.arg("-c").arg(r#"
IFS= read -r prompt || exit 1
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_bg","name":"Bash","input":{"command":"true","run_in_background":true}}]}}'
printf '%s\n' '{"type":"system","subtype":"task_started","task_type":"local_bash","task_id":"bg","tool_use_id":"toolu_bg"}'
printf '%s\n' '{"type":"result","is_error":false}'
for i in $(seq 1 100); do [ -f finish ] && break; sleep .05; done
printf '%s\n' '{"type":"system","subtype":"task_notification","task_id":"bg","status":"completed"}'
while IFS= read -r _; do :; done
"#);
    let (_, mut events) = desk.hub.subscribe(u64::MAX);
    let claude = crate::ClaudeSession::spawn_command(
        command,
        session.clone(),
        desk.project_dir.clone(),
        &desk,
        Box::new(|_| {}),
    )?;
    desk.sessions
        .lock()
        .await
        .insert(session.clone(), claude.clone());
    claude.prompt("start fixture command").await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ServerEvent::TurnEnded { session: ended, .. } = events.recv().await?.event {
                if ended == session {
                    return Ok::<_, anyhow::Error>(());
                }
            }
        }
    })
    .await??;
    assert!(!desk.hub.thread_running(&session));
    assert_eq!(claude.background_commands().len(), 1);
    let error = update.start(app.clone(), false, None, None).await.unwrap_err();
    assert!(
        error.to_string().contains("1 background commands"),
        "{error:#}"
    );
    fs::write(desk.project_dir.join("finish"), "")?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !claude.background_commands().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?;
    assert!(update.check_planned(&app, None).await.is_ok());
    Ok(())
}

async fn blocked_claude(dir: &Path, desk: &Arc<Workspace>, session: &str) -> Result<Arc<crate::ClaudeSession>> {
    fs::write(dir.join("mock-claude"), r#"#!/bin/sh
turn=0
while IFS= read -r prompt; do
    turn=$((turn + 1))
    printf '%s\n' "$prompt" > "input-$turn"
    for i in $(seq 1 200); do [ -f "finish-$turn" ] && break; sleep .05; done
    echo '{"type":"result","is_error":false,"result":"done"}'
done
"#)?;
    let claude = crate::ClaudeSession::spawn(
        session.into(), desk.project_dir.clone(), "http://127.0.0.1:1/mcp",
        None, None, fuzukue_proto::ChatSettings::default(), Box::new(|_| {}), desk,
    ).await?;
    desk.sessions.lock().await.insert(session.into(), claude.clone());
    Ok(claude)
}

async fn fixture_proof(desk: &Workspace, turn: u8) -> Result<String> {
    let path = desk.project_dir.join(format!("input-{turn}"));
    let input = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(bytes) = fs::read(&path) {
                if let Ok(input) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    break input;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?;
    let marker = RequestingTurn::proof_instruction("PROOF_PLACEHOLDER");
    let (prefix, suffix) = marker.split_once("PROOF_PLACEHOLDER").unwrap();
    input["message"]["content"].as_array().unwrap().iter()
        .filter_map(|block| block["text"].as_str())
        .find_map(|text| text.split_once(prefix)?.1.strip_suffix(suffix))
        .map(str::to_owned)
        .context("fixture did not receive an update proof")
}

#[tokio::test]
async fn delayed_mcp_request_from_turn_a_is_rejected_during_turn_b() -> Result<()> {
    use axum::{extract::{Query, State}, http::{header, HeaderMap}, Json};
    use serde_json::{json, Value};

    let dir = tempfile::tempdir()?;
    let (_app, _update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|store| store.create(None))?;
    let claude = blocked_claude(dir.path(), &desk, &session).await?;
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, format!("Bearer {}", claude.mcp_key().unwrap()).parse()?);
    let request = |proof: Option<&str>| {
        let mut args = json!({"action": "start", "confirm": false});
        if let Some(proof) = proof {
            args["turn_proof"] = json!(proof);
        }
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "self_update", "arguments": args}})
    };
    let call = |request| async {
        let response = crate::mcp::handler(
            State(desk.clone()),
            Query(crate::mcp::McpQuery { session: session.clone(), backend: None, workspace: None, job: None }),
            headers.clone(),
            Json(request),
        ).await;
        let body: Value = serde_json::from_slice(&axum::body::to_bytes(response.into_body(), usize::MAX).await?)?;
        Ok::<_, anyhow::Error>(body.to_string())
    };

    claude.prompt("A").await?;
    let proof_a = fixture_proof(&desk, 1).await?;
    let delayed = request(Some(&proof_a));
    assert!(!call(delayed.clone()).await?.contains("could not be verified"));
    let (_, mut events) = desk.hub.subscribe(u64::MAX);
    fs::write(desk.project_dir.join("finish-1"), "")?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !matches!(events.recv().await?.event, ServerEvent::TurnEnded { session: ref ended, .. } if ended == &session) {}
        Ok::<_, anyhow::Error>(())
    }).await??;
    claude.prompt("B").await?;
    let proof_b = fixture_proof(&desk, 2).await?;
    assert_ne!(proof_a, proof_b);
    assert!(call(delayed).await?.contains("could not be verified"));
    assert!(call(request(None)).await?.contains("could not be verified"));
    let valid = call(request(Some(&proof_b))).await?;
    assert!(valid.contains("confirm=true"), "{valid}");
    fs::write(desk.project_dir.join("finish-2"), "")?;
    Ok(())
}

#[tokio::test]
async fn finishing_requester_only_defers_real_card_reviews() -> Result<()> {
    for changed in [false, true] {
        let dir = tempfile::tempdir()?;
        let (app, update, desk) = load(dir.path())?;
        let session = desk.hub.edit_threads(|store| store.create(None))?;
        assert!(Command::new("git").args(["init", "--quiet", "--template="])
            .current_dir(&desk.project_dir).status().await?.success());
        let deck = desk.project_dir.join("paper");
        fs::create_dir_all(deck.join("cards"))?;
        fs::write(deck.join("deck.toml"), "[review]\nauto = true\n")?;
        let card = deck.join("cards/main.md");
        fs::write(&card, "---\nid: main\n---\nBefore.\n")?;
        let expected = crate::auto_review::Snapshot::take(&desk.project_dir);
        let claude = blocked_claude(dir.path(), &desk, &session).await?;
        claude.prompt("start update").await?;
        let proof = fixture_proof(&desk, 1).await?;
        let requester = RequestingTurn::capture(&desk, &session, &proof).unwrap();
        let wait = begin(&app, &update, &requester).await?;
        if changed {
            fs::write(&card, "---\nid: main\n---\nAfter.\n")?;
        }
        fs::write(desk.project_dir.join("finish-1"), "")?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let outcome = update.wait_for_planned(&app, &wait, Some(&requester), deadline).await?;
        assert!(matches!(outcome, WaitOutcome::Ready(_)));
        let records = drain::Journal::default().records(&desk.state_dir)?;
        assert_eq!(records.len(), usize::from(changed));
        if changed {
            let drain::Work::AutomaticReview { project, before, .. } = &records[0].work else {
                panic!("expected a saved automatic review");
            };
            assert_eq!(project, &desk.project_dir);
            assert_eq!(serde_json::to_value(before)?, serde_json::to_value(&expected)?);
        }
        assert_eq!(desk.running_review_count(), 0);
    }
    Ok(())
}

#[tokio::test]
async fn durable_prompt_reconnects_through_planned_drain_and_trial() -> Result<()> {
    use axum::{extract::ConnectInfo, Extension};
    use futures_util::{SinkExt, StreamExt};
    use fuzukue_proto::{durable_prompt_now, ClientMsg, DurablePromptAction, DurablePromptState, Envelope, DURABLE_PROMPT_PROTOCOL};
    use tokio::io::DuplexStream;
    use tokio_tungstenite::{client_async, tungstenite::Message, WebSocketStream};

    type Socket = WebSocketStream<DuplexStream>;

    async fn send(socket: &mut Socket, message: &ClientMsg) -> Result<()> {
        socket.send(Message::Text(serde_json::to_string(message)?.into())).await?;
        Ok(())
    }

    async fn receipt(socket: &mut Socket, id: &str, workspace: &str) -> Result<DurablePromptState> {
        tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(frame) = socket.next().await {
                if let Message::Text(frame) = frame? {
                    let env: Envelope = serde_json::from_str(&frame)?;
                    if let ServerEvent::DurablePromptReceipt { id: actual, result, .. } = env.event {
                        if actual == id {
                            assert_eq!(env.workspace.as_deref(), Some(workspace));
                            return result.map(|(_, state)| state).map_err(anyhow::Error::msg);
                        }
                    }
                }
            }
            anyhow::bail!("No durable receipt")
        }).await?
    }

    async fn connect(
        incoming: &tokio::sync::mpsc::Sender<DuplexStream>, workspace: &str,
    ) -> Result<Socket> {
        let (client, server) = tokio::io::duplex(128 * 1024);
        incoming.send(server).await?;
        let (mut socket, _) = client_async("ws://localhost/ws", client).await?;
        let hello = serde_json::json!({
            "type": "hello", "protocol": DURABLE_PROMPT_PROTOCOL,
            "workspace": workspace, "platform": "linux-x86_64"
        });
        socket.send(Message::Text(hello.to_string().into())).await?;
        Ok(socket)
    }

    let dir = tempfile::tempdir()?;
    let (app, update, desk) = load(dir.path())?;
    let session = desk.hub.edit_threads(|threads| threads.create(None))?;
    let peer = "127.0.0.1:1234".parse::<std::net::SocketAddr>()?;
    let access = Arc::new(crate::remote::Access::new(&desk.state_dir, Default::default())?);
    let router = crate::router(app.clone(), access).layer(Extension(ConnectInfo(peer)));
    let (incoming, streams) = tokio::sync::mpsc::channel(4);
    let server = tokio::spawn(async move {
        axum::serve(crate::integration_tests::MemoryListener(streams), router).await
    });
    let make = |id: &str, text: &str, action| ClientMsg::InWorkspace {
        id: desk.id.clone(),
        request: Box::new(ClientMsg::DurablePrompt {
            id: id.into(), session: session.clone(), text: text.into(), epoch: 0, revision: 0, action,
        }),
    };
    let now = durable_prompt_now();
    let first = &format!("{now:012x}71118111111111111111");
    let second = &format!("{now:012x}72228222222222222222");
    let discarded = &format!("{now:012x}73338333333333333333");
    let reason = DrainReason::Update;
    let id = update.begin_planned_wait(&app, reason, None).await?;
    let wait = WaitGuard { control: &update.wait_control, id, reason };
    assert!(update.admit("Ordinary input").is_err());
    let mut socket = connect(&incoming, &desk.id).await?;
    // The UI can still see a live connection when the server starts its drain.
    send(&mut socket, &make(first, "first durable fixture", DurablePromptAction::Live)).await?;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !desk.durable_prompts.blocks_legacy(&desk.state_dir, &session) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await?;
    drop(socket); // The server saved the input, but the desktop never read the receipt.

    let mut reconnected = connect(&incoming, &desk.id).await?;
    send(&mut reconnected, &make(first, "first durable fixture", DurablePromptAction::Submit)).await?;
    assert_eq!(receipt(&mut reconnected, first, &desk.id).await?, DurablePromptState::Queued);
    send(&mut reconnected, &make(second, "second durable fixture", DurablePromptAction::Submit)).await?;
    assert_eq!(receipt(&mut reconnected, second, &desk.id).await?, DurablePromptState::Queued);
    send(&mut reconnected, &make(discarded, "discarded fixture", DurablePromptAction::Submit)).await?;
    assert_eq!(receipt(&mut reconnected, discarded, &desk.id).await?, DurablePromptState::Queued);
    send(&mut reconnected, &make(discarded, "discarded fixture", DurablePromptAction::Discard)).await?;
    assert_eq!(receipt(&mut reconnected, discarded, &desk.id).await?, DurablePromptState::Discarded);
    crate::replay_prompts(&desk).await;
    let output = desk.project_dir.join("prompts");
    assert!(!output.exists());

    *update.wait_control.lock().unwrap() = WaitControl::Ready(id, reason);
    assert!(update.hold_durable_prompt(|| Ok(())).is_err());
    drop(wait);
    update.trial_pending.store(true, std::sync::atomic::Ordering::Release);
    crate::replay_prompts(&desk).await;
    assert!(!output.exists());
    update.trial_pending.store(false, std::sync::atomic::Ordering::Release);

    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            crate::replay_prompts(&desk).await;
            if fs::read_to_string(&output).is_ok_and(|text| text.contains("second durable fixture")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }).await?;
    let prompts = fs::read_to_string(output)?;
    assert_eq!(prompts.matches("first durable fixture").count(), 1);
    assert_eq!(prompts.matches("second durable fixture").count(), 1);
    assert!(prompts.find("first durable fixture") < prompts.find("second durable fixture"));
    assert!(!prompts.contains("discarded fixture"));
    send(&mut reconnected, &make(first, "", DurablePromptAction::Check)).await?;
    assert_eq!(receipt(&mut reconnected, first, &desk.id).await?, DurablePromptState::Delivered);
    server.abort();
    Ok(())
}

#[test]
fn synthetic_handoff_measures_input_admission_and_reply_gaps() {
    use fuzukue_proto::update_timing::Phase::*;

    // The fixture clock advances only when its fake backend, supervisor or
    // listener completes a scheduled action. All durations are milliseconds.
    struct Fixture {
        now: u64,
        phases: Vec<(fuzukue_proto::update_timing::Phase, u64)>,
        accepting: bool,
        replying: bool,
        clients: Vec<Option<u64>>,
    }

    impl Fixture {
        fn mark(&mut self, phase: fuzukue_proto::update_timing::Phase) {
            self.phases.push((phase, self.now));
        }

        fn reconnect(&mut self, client: usize, at: u64) {
            self.now = at;
            assert!(self.accepting);
            self.clients[client] = Some(at);
            self.mark(ClientReconnect);
        }
    }

    // backend drain, listener exit, candidate boot, trial release, client polls.
    // A boot error includes the failing attempt and the rollback boot.
    let scenarios = [
        ("idle", 0, 50, Ok(70), 30, &[200][..]),
        ("normal", 200, 50, Ok(80), 30, &[400][..]),
        ("long turn", 30_000, 50, Ok(100), 100, &[30_500][..]),
        ("failed spawn and rollback", 300, 50, Err(170), 100, &[750][..]),
        ("failed health and rollback", 500, 50, Err(30_120), 100, &[31_000][..]),
        ("two clients", 800, 50, Ok(100), 100, &[1_100, 1_300][..]),
    ];
    let mut acceptance_gaps = Vec::new();
    let mut reply_gaps = Vec::new();
    let mut reconnect_gaps = Vec::new();

    for (name, backend, exit, boot, release, polls) in scenarios {
        let mut f = Fixture {
            now: 0, phases: Vec::new(), accepting: true, replying: true,
            clients: vec![None; polls.len()],
        };
        f.mark(DrainStart);
        f.mark(AdmissionStop);
        assert!(f.accepting && f.replying);
        f.now += backend;
        f.replying = false;
        f.accepting = false;
        f.mark(DurableAdmissionStop);
        f.now += exit;
        f.mark(OldExit);
        match boot {
            Ok(ms) => { f.now += ms; f.mark(CandidateReady); }
            Err(ms) => { f.now += ms; f.mark(RollbackReady); }
        }
        assert!(!f.accepting && !f.replying);
        f.now += release;
        f.accepting = true;
        f.replying = true;
        f.mark(AdmissionResume);
        let resumed = f.now;
        for (client, &poll) in polls.iter().enumerate() {
            assert!(poll >= resumed);
            f.reconnect(client, poll);
        }

        let at = |phase| f.phases.iter().find(|&&(event, _)| event == phase).unwrap().1;
        let input_gap = at(AdmissionResume) - at(DurableAdmissionStop);
        let reply_gap = at(AdmissionResume) - backend;
        acceptance_gaps.push(input_gap);
        reply_gaps.push(reply_gap);
        reconnect_gaps.extend(f.clients.iter().map(|at| at.unwrap() - resumed));
        assert_eq!(at(AdmissionStop), at(DrainStart));
        assert!(at(OldExit) <= resumed);
        eprintln!("{name}: {:?}; input gap={input_gap}ms; reply gap={reply_gap}ms", f.phases);
    }

    acceptance_gaps.sort_unstable();
    reply_gaps.sort_unstable();
    reconnect_gaps.sort_unstable();
    assert_eq!(acceptance_gaps, [150, 160, 250, 250, 320, 30_270]);
    assert_eq!(reply_gaps, acceptance_gaps);
    assert_eq!(reconnect_gaps, [40, 50, 50, 130, 230, 250, 250]);
}
