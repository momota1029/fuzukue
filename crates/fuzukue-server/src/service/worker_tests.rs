use super::{document_tests::fixture, *};
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt};

fn fake_server(home: &Path, reply: &str) -> Result<Server> {
    fake_server_with_config(home, reply, "", r#"echo '{"type":"authenticated"}'"#)
}

fn fake_server_with_config(home: &Path, reply: &str, config: &str, greeting: &str) -> Result<Server> {
    let mut server = fixture(home)?;
    let bridge = home.join("bridge");
    let key = home.join("owner");
    fs::write(&key, "fixture")?;
    fs::write(&bridge, format!(r#"#!/bin/sh
{greeting}
IFS= read -r request || exit 1
case "$request" in
    *'"op":"cancel"'*) echo cancel >> "$2" ;;
    *'"op":"reconcile_submission"'*) echo reconcile >> "$2" ;;
    *'"op":"events"'*) echo events >> "$2" ;;
esac
{reply}
"#))?;
    fs::set_permissions(&bridge, fs::Permissions::from_mode(0o700))?;
    let socket = home.join("calls");
    server.settings = toml::from_str(&format!(
        "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = 'developer'\nbridge = {bridge:?}\nsocket = {socket:?}\nowner_key_file = {key:?}\nproject_workspace = 'fixture'\nproject_model = 'fixture'\n{config}\n"
    ))?;
    Ok(server)
}

fn checkpoint(server: &Server, cancel: bool, extra: Value) -> Result<crate::store::WorkerJob> {
    let store = &server.store;
    let thread = store.create("Restart")?.id;
    store.admit(&thread, "request", "Delegate")?;
    let todo = store.todo_add(&thread, "Keep open")?;
    let spec = json!({"instruction":"Check the build", "closes":[todo]});
    store.delegate(&thread, "fixture", &spec, 1)?;
    let job = store.active_workers()?.pop().unwrap();
    let mut remote = json!({
        "host":"developer", "request":job.id, "input":{"workspace":"fixture"},
        "job":"agent-existing", "after":1, "output":"",
    });
    remote.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    store.checkpoint_worker(&job, Some(&remote.to_string()), &[])?;
    if cancel {
        store.cancel_worker(&thread, &job.id)?;
        store.cancel_worker(&thread, &job.id)?;
    }
    let turn = store.active_turn(&thread)?.unwrap();
    store.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
    Ok(store.active_workers()?.pop().unwrap())
}

async fn recover_after_restart(reply: &str, extra: Value, calls: &str, reason: &str) -> Result<()> {
    let home = tempfile::tempdir()?;
    let original = checkpoint(&fixture(home.path())?, true, extra)?;
    let server = Arc::new(fake_server(home.path(), reply)?);
    let store = &server.store;
    let mut workers = WorkerAttempts::default();
    let job = store.dispatchable_workers(&workers.claimed, 1)?.pop().unwrap();
    assert_eq!(job.id, original.id);
    assert_eq!(store.open_work(&job.thread_id)?["jobs"][0]["state"], "cancelling");
    let probe = home.path().join("fuzukue-server.probe");
    let nonce = format!("poll:{:032x}", 1);
    fs::write(&probe, &nonce)?;
    let pending = || store.pending_work(&HashSet::new(), &HashSet::new());
    workers.report_wait(Some(&probe), pending()?, true);
    assert_eq!(fs::read_to_string(probe.with_extension("busy"))?, format!("{nonce}\n{}", job.id));
    assert!(!probe.with_extension("clear").exists());
    let (pause, _) = watch::channel(false);
    workers.start(&server, job, &pause);
    assert!(!workers.drained(store, false)?);
    let (id, retry) = tokio::time::timeout(Duration::from_secs(15), workers.tasks.join_next()).await?.unwrap()?;
    assert!(!retry);
    workers.finished(&id, retry, None);
    assert!(workers.drained(store, false)?);
    assert_eq!(fs::read_to_string(home.path().join("calls"))?, calls);
    assert!(store.active_workers()?.is_empty());
    let thread = &original.thread_id;
    assert_eq!(store.open_work(thread)?["jobs"], json!([]));
    assert_eq!(store.todo_list(thread, true)?[0].state, "todo");
    workers.report_wait(Some(&probe), pending()?, true);
    assert!(workers.waiting_for.is_none());
    assert!(!probe.with_extension("clear").exists()); // Still owe the desk a completion notice.
    assert!(store.admit_external_events()?);
    let notice = store.active_turn(thread)?.unwrap();
    assert!(notice.text.contains(reason), "{}", notice.text);
    store.checkpoint(&notice, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
    assert_eq!(store.pending_work(&HashSet::new(), &workers.claimed)?, Default::default());
    workers.report_wait(Some(&probe), pending()?, true);
    assert_eq!(fs::read_to_string(probe.with_extension("clear"))?, nonce);
    drop(server);
    let reopened = fixture(home.path())?;
    assert!(reopened.store.active_workers()?.is_empty());
    let status = serde_json::to_value(reopened.store.worker_status(thread, Some(&id))?)?;
    assert_eq!(status[0]["status"], "cancelled");
    assert!(status[0]["cancellation_reason"].as_str().unwrap().contains(reason));
    Ok(())
}

#[tokio::test]
async fn cancelling_unknown_job_finalizes_on_first_reply_after_restart() -> Result<()> {
    recover_after_restart(
        r#"echo '{"type":"error","value":"NotFound"}'"#, json!({}), "cancel\n", "NotFound",
    ).await
}

#[tokio::test]
async fn only_toryo_can_confirm_a_live_job_is_missing() -> Result<()> {
    let home = tempfile::tempdir()?;
    let reply = r#"echo '{"type":"error","value":"NotFound"}'"#;
    let server = fake_server(home.path(), reply)?;
    let job = checkpoint(&server, false, json!({}))?;
    let bridge = home.path().join("bridge");
    let offline = home.path().join("offline");
    fs::rename(&bridge, &offline)?;
    let error = jobs::run_worker(&server, &job, watch::channel(false).1).await.unwrap_err();
    assert_eq!(error.downcast_ref::<std::io::Error>().unwrap().kind(), std::io::ErrorKind::NotFound);
    assert_eq!(server.store.active_workers()?[0].remote, job.remote);
    fs::rename(offline, bridge)?;
    jobs::run_worker(&server, &job, watch::channel(false).1).await?;
    assert!(server.store.active_workers()?.is_empty());
    assert_eq!(server.store.todo_list(&job.thread_id, true)?[0].state, "todo");
    let status = serde_json::to_value(server.store.worker_status(&job.thread_id, None)?)?;
    assert_eq!(status[0]["status"], "cancelled");
    assert!(status[0]["cancellation_reason"].as_str().unwrap().contains("NotFound"));
    Ok(())
}

#[tokio::test]
async fn cancelling_disconnected_job_stops_after_bounded_retries() -> Result<()> {
    recover_after_restart("", json!({}), &"cancel\n".repeat(4), "4 failed Toryo bridge attempts").await
}

#[tokio::test]
async fn cancelling_absent_submission_never_resubmits() -> Result<()> {
    recover_after_restart(
        r#"echo '{"type":"agent_submission","value":null}'"#,
        json!({"job":null}), "reconcile\n", "submission was absent",
    ).await
}

#[tokio::test]
async fn transient_cancel_disconnect_recovers_the_real_result() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = fake_server(home.path(), r#"
case "$request" in
    *'"op":"cancel"'*)
        if [ ! -f "$2.once" ]; then touch "$2.once"; exit 0; fi
        echo '{"type":"accepted"}' ;;
    *'"op":"events"'*) echo '{"type":"end"}' ;;
    *'"op":"status"'*) echo '{"type":"agent_status","value":{}}' ;;
    *'"op":"result"'*) echo '{"type":"agent_result","value":{"job":{"job":"agent-existing","end":"Cancelled"}}}' ;;
esac"#)?;
    let job = checkpoint(&server, true, json!({}))?;
    jobs::run_worker(&server, &job, watch::channel(false).1).await?;
    let calls = fs::read_to_string(home.path().join("calls"))?;
    assert_eq!(calls, "cancel\ncancel\nevents\n");
    let status = serde_json::to_value(server.store.worker_status(&job.thread_id, None)?)?;
    assert_eq!(status[0]["status"], "cancelled");
    assert!(status[0].get("cancellation_reason").is_none());
    Ok(())
}

#[tokio::test]
async fn disconnect_preserves_live_jobs_and_cancelling_integrations() -> Result<()> {
    for (cancel, extra) in [
        (false, json!({})),
        (true, json!({"integration":{"status":"pending","after":1,"config":{},"report":"work"}})),
        (true, json!({"integration_retry":true,"integration":{"status":"stopped","after":1}})),
    ] {
        let home = tempfile::tempdir()?;
        let server = fake_server(home.path(), "")?;
        let job = checkpoint(&server, cancel, extra)?;
        // Disconnect before the capability handshake on the integration paths.
        if cancel {
            fs::write(home.path().join("bridge"), "#!/bin/sh\nexit 0\n")?;
        }
        let error = jobs::run_worker(&server, &job, watch::channel(false).1).await.unwrap_err();
        assert!(error.to_string().contains("bridge closed"), "{error:#}");
        assert_eq!(server.store.active_workers()?[0].remote, job.remote);
        assert!(!WorkerAttempts::default().drained(&server.store, false)?);
    }
    Ok(())
}

#[tokio::test]
async fn reconnect_reconciles_submission_and_lost_input_receipt_without_resending() -> Result<()> {
    let home = tempfile::tempdir()?;
    let reply = r#"
case "$request" in
    *'"op":"reconcile_submission"'*)
        case "$request" in *'"cancel_pending":false'*) ;; *) exit 2 ;; esac
        echo '{"type":"agent_submission","value":{"accepted":{"id":"agent-existing"}}}' ;;
    *'"op":"submit"'*) echo submit >> "$2"; exit 2 ;;
    *'"op":"events"'*)
        if [ ! -f "$2.input" ]; then
            # The first reader detaches after losing the input reply.
            read -r unused || exit 0
        else
            echo '{"type":"end"}'
        fi ;;
    *'"op":"status"'*) echo '{"type":"agent_status","value":{"job":{"id":"agent-existing"}}}' ;;
    *'"op":"input"'*)
        echo input >> "$2"
        printf '%s' "$request" | python3 -c 'import json,sys; print(json.load(sys.stdin)["call"]["request"])' > "$2.input"
        exit 0 ;;
    *'"op":"result"'*)
        printf '{"type":"agent_result","value":{"job":{"job":"agent-existing","end":{"Exit":0},"worker_reports":{"outcome":{"outcome":"no_change"}}},"input_receipts":{"8":{"request":"%s","delivery":{"state":"delivered"},"outcome":"no_change"}}}}\n' "$(cat "$2.input")" ;;
    *) exit 2 ;;
esac"#;
    let server = fake_server(home.path(), reply)?;
    let job = checkpoint(&server, false, json!({"job":null}))?;
    let thread = &job.thread_id;
    server.store.admit(thread, "correct", "Change direction")?;
    let queued = jobs::tools::call(&server, thread, "message_worker",
        json!({"job_id":job.id, "text":"Check the corrected input"}), None)?;
    assert_eq!(queued["input"]["state"], "queued");
    let turn = server.store.active_turn(thread)?.unwrap();
    server.store.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
    let attempt = jobs::run_worker(&server, &job, watch::channel(false).1);
    let error = tokio::time::timeout(Duration::from_secs(10), attempt).await?.unwrap_err();
    assert!(error.to_string().contains("bridge closed"), "{error:#}");
    drop(server);

    let server = fake_server(home.path(), reply)?;
    let state = || jobs::tools::call(&server, thread, "job_status", json!({"job_id":job.id}), None);
    assert_eq!(state()?["inputs"][0]["state"], "unconfirmed");
    let resumed = server.store.active_workers()?.pop().unwrap();
    jobs::run_worker(&server, &resumed, watch::channel(false).1).await?;
    let status = state()?;
    assert_eq!(status["status"], "completed");
    assert_eq!(status["inputs"][0]["state"], "applied");
    assert_eq!(status["inputs"][0]["input_id"], 8);
    assert_eq!(status["inputs"][0]["message_id"], queued["input"]["message_id"]);
    assert_eq!(fs::read_to_string(home.path().join("calls"))?, "reconcile\nevents\ninput\nevents\n");
    assert!(server.store.admit_external_events()?);
    let notice = server.store.active_turn(thread)?.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&notice.text)?["inputs"], status["inputs"]);
    server.store.checkpoint(&notice, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
    drop(server);
    let server = fixture(home.path())?;
    assert!(!server.store.admit_external_events()?);
    assert!(server.store.active_workers()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn terminal_poll_recovers_a_running_checkpoint_without_stream_end() -> Result<()> {
    let home = tempfile::tempdir()?;
    let original = fixture(home.path())?;
    let job = checkpoint(&original, false, json!({"started":true,"output":"Saved answer"}))?;
    let thread = &job.thread_id;
    let todo = original.store.todo_list(thread, true)?[0].id;
    original.store.todo_edit(thread, todo, "Reviewed manually")?;
    original.store.todo_state(thread, todo, "done", Some("My evidence"))?;
    assert!(original.store.reserve_input(&job.id, "correction", "instruction", None)?);
    drop(original);

    let server = fake_server(home.path(), r#"
case "$request" in
    *'"op":"events"'*) read -r unused ;;
    *'"op":"status"'*)
        echo '{"type":"agent_status","value":{"job":{"id":"agent-existing","state":"Succeeded"},"questions":[],"cursor":4}}' ;;
    *'"op":"result"'*)
        echo result >> "$2"
        echo '{"type":"agent_result","value":{"outcome":"no_change","job":{"job":"agent-existing","end":{"Exit":0},"changed":false,"worker_reports":{"outcome":{"outcome":"no_change","summary":"Verified the correction","evidence":[{"kind":"test","id":"check"}]}}},"input_receipts":{"8":{"request":"correction","delivery":{"state":"delivered"},"outcome":"no_change"}}}}' ;;
    *) echo unexpected >> "$2"; exit 2 ;;
esac"#)?;
    let store = &server.store;
    let resumed = store.dispatchable_workers(&HashSet::new(), 1)?.pop().unwrap();
    assert_eq!(resumed.id, job.id);
    let status = || jobs::tools::call(&server, thread, "job_status", json!({"job_id":job.id}), None);
    assert_eq!(status()?["status"], "running");
    assert_eq!(status()?["prompts"], json!([]));
    tokio::time::timeout(Duration::from_secs(5), jobs::run_worker(&server, &resumed, watch::channel(false).1)).await??;
    let finished = status()?;
    assert_eq!(finished["status"], "completed");
    assert_eq!(finished["implementation"], "no_change");
    assert_eq!(finished["inputs"][0]["state"], "applied");
    assert_eq!(finished["inputs"][0]["input_id"], 8);
    let todos = store.todo_list(thread, true)?;
    assert_eq!(todos[0].text, "Reviewed manually");
    assert_eq!(todos[0].state, "done");
    assert_eq!(todos[0].evidence.as_deref(), Some("My evidence"));
    assert_eq!(fs::read_to_string(home.path().join("calls"))?, "events\nresult\n");
    assert!(store.admit_external_events()?);
    let notice = store.active_turn(thread)?.unwrap();
    let event: Value = serde_json::from_str(&notice.text)?;
    assert_eq!(event["worker_outcome"], "no_change");
    assert_eq!(event["inputs"], finished["inputs"]);
    assert!(event["completed_todo_ids"].is_null());
    assert!(notice.text.contains("Saved answer"));
    assert!(notice.text.contains("Verified the correction"));
    store.checkpoint(&notice, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
    drop(server);

    let reopened = fixture(home.path())?;
    assert!(reopened.store.active_workers()?.is_empty());
    assert!(!reopened.store.admit_external_events()?);
    let history = reopened.store.get(thread)?.unwrap();
    assert_eq!(history.events.iter().filter(|e| matches!(&e.body, EventBody::ResultLinked {
        job_id, result_id, .. } if job_id == "agent-existing" && result_id == &job.id)).count(), 1);
    assert_eq!(history.events.iter().filter(|e| matches!(&e.body, EventBody::Progress {
        worker_report: Some(fuzukue_server_protocol::WorkerReport::Outcome { outcome, evidence, .. }), ..
    } if outcome == "no_change" && evidence[0].id == "check")).count(), 1);
    Ok(())
}

#[tokio::test]
async fn terminal_progress_without_end_uses_the_worker_report() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = fake_server(home.path(), r#"
case "$request" in
    *'"op":"events"'*)
        echo '{"type":"agent_progress","value":{"cursor":2,"event":{"type":"state","state":"Succeeded"}}}'
        read -r unused ;;
    *'"op":"status"'*) echo '{"type":"error","value":"Unavailable"}' ;;
    *'"op":"result"'*)
        echo '{"type":"agent_result","value":{"job":{"job":"agent-existing","end":{"Exit":0},"worker_reports":{"outcome":{"outcome":"failed","reason":"Review failed"}}}}}' ;;
esac"#)?;
    let job = checkpoint(&server, false, json!({"started":true}))?;
    tokio::time::timeout(Duration::from_secs(5), jobs::run_worker(&server, &job, watch::channel(false).1)).await??;
    let status = jobs::tools::call(&server, &job.thread_id, "job_status", json!({"job_id":job.id}), None)?;
    assert_eq!(status["status"], "failed");
    assert_eq!(status["implementation"], "failed");
    Ok(())
}

#[tokio::test]
async fn disconnected_stream_probes_status_and_retries_only_the_pending_result() -> Result<()> {
    let home = tempfile::tempdir()?;
    let reply = r#"
case "$request" in
    *'"op":"events"'*) exit 0 ;;
    *'"op":"status"'*)
        echo '{"type":"agent_status","value":{"job":{"id":"agent-existing","state":"Succeeded"},"cursor":1,"questions":[],"worker_reports":{"outcome":{"outcome":"succeeded"}}}}' ;;
    *'"op":"result"'*)
        echo result >> "$2"
        if [ ! -f "$2.once" ]; then
            touch "$2.once"
            echo '{"type":"error","value":"Pending"}'
        else
            echo '{"type":"agent_result","value":{"outcome":"no_change","job":{"job":"agent-existing","end":{"Exit":0},"changed":false,"worker_reports":{"outcome":{"outcome":"no_change","summary":"Already correct"}}}}}'
        fi ;;
    *) echo unexpected >> "$2"; exit 2 ;;
esac"#;
    let server = fake_server(home.path(), reply)?;
    let job = checkpoint(&server, false, json!({"started":true}))?;
    let error = jobs::run_worker(&server, &job, watch::channel(false).1).await.unwrap_err();
    assert_eq!(error.downcast_ref::<crate::bridge::RemoteError>().unwrap().kind(), "Pending");
    assert_eq!(server.store.todo_list(&job.thread_id, true)?[0].state, "doing");
    assert!(!server.store.admit_external_events()?);
    drop(server);

    let server = fake_server(home.path(), reply)?;
    let resumed = server.store.active_workers()?.pop().unwrap();
    jobs::run_worker(&server, &resumed, watch::channel(false).1).await?;
    assert_eq!(fs::read_to_string(home.path().join("calls"))?, "events\nresult\nresult\n");
    let todos = server.store.todo_list(&job.thread_id, true)?;
    assert_eq!(todos[0].state, "done");
    assert!(todos[0].evidence.as_deref().unwrap().contains("Already correct"));
    assert!(server.store.admit_external_events()?);
    let notice = server.store.active_turn(&job.thread_id)?.unwrap();
    let event: Value = serde_json::from_str(&notice.text)?;
    assert_eq!(event["worker_outcome"], "no_change");
    assert_eq!(event["completed_todo_ids"], json!([todos[0].id]));
    Ok(())
}

#[tokio::test]
async fn restart_after_outcome_keeps_one_report_and_unconfirmed_input() -> Result<()> {
    use fuzukue_server_protocol::WorkerReport;

    let home = tempfile::tempdir()?;
    let original = fixture(home.path())?;
    let job = checkpoint(&original, false, json!({"started":true}))?;
    let thread = &job.thread_id;
    assert!(original.store.reserve_input(&job.id, "lost", "instruction", None)?);
    // An older server committed the report, but not the final transaction.
    let mut saved: Value = serde_json::from_str(job.remote.as_deref().unwrap())?;
    saved["reported_outcome"] = json!("no_change");
    original.store.checkpoint_worker(&job, Some(&saved.to_string()), &[EventBody::Progress {
        text: "Worker outcome: no_change".into(),
        worker_report: Some(WorkerReport::Outcome {
            job_id: job.id.clone(), outcome: "no_change".into(), summary: "Reviewed".into(),
            evidence: vec![], reason: None,
        }),
    }])?;
    drop(original);

    let server = fake_server(home.path(), r#"
case "$request" in
    *'"op":"result"'*)
        echo result >> "$2"
        echo '{"type":"agent_result","value":{"outcome":"no_change","job":{"job":"agent-existing","end":{"Exit":0},"changed":false,"worker_reports":{"outcome":{"outcome":"no_change","summary":"Reviewed"}}}}}' ;;
    *) echo unexpected >> "$2"; exit 2 ;;
esac"#)?;
    let store = &server.store;
    let resumed = store.active_workers()?.pop().unwrap();
    jobs::run_worker(&server, &resumed, watch::channel(false).1).await?;
    assert_eq!(fs::read_to_string(home.path().join("calls"))?, "result\n");
    let history = store.get(thread)?.unwrap();
    assert_eq!(history.events.iter().filter(|event| matches!(&event.body, EventBody::Progress {
        worker_report: Some(WorkerReport::Outcome { .. }), ..
    })).count(), 1);
    assert_eq!(store.todo_list(thread, true)?[0].state, "todo");
    assert!(store.admit_external_events()?);
    let notice: Value = serde_json::from_str(&store.active_turn(thread)?.unwrap().text)?;
    assert_eq!(notice["status"], "stale");
    assert_eq!(notice["worker_outcome"], "no_change");
    assert_eq!(notice["inputs"][0]["state"], "unconfirmed");
    Ok(())
}

#[tokio::test]
async fn disconnect_and_empty_activity_are_insufficient_to_fetch_a_result() -> Result<()> {
    for status in [
        json!({"job":{"id":"agent-existing","state":"Running"},"questions":[]}),
        json!({"job":{"id":"another","state":"Succeeded"},"questions":[]}),
        json!({"job":{"state":"Succeeded"},"questions":[]}),
        json!({"job":{"id":"agent-existing","state":"Succeeded"},"cursor":1}),
    ] {
        let home = tempfile::tempdir()?;
        let server = fake_server(home.path(), &format!(r#"
case "$request" in
    *'"op":"events"'*) exit 0 ;;
    *'"op":"status"'*) echo '{{"type":"agent_status","value":{status}}}' ;;
    *) echo unexpected >> "$2"; exit 2 ;;
esac"#))?;
        let job = checkpoint(&server, false, json!({"started":true,"after":2}))?;
        let error = jobs::run_worker(&server, &job, watch::channel(false).1).await.unwrap_err();
        assert!(error.to_string().contains("bridge closed"), "{error:#}");
        assert_eq!(fs::read_to_string(home.path().join("calls"))?, "events\n");
        assert_eq!(server.store.worker_status(&job.thread_id, None)?[0].status, "running");
        assert_eq!(server.store.todo_list(&job.thread_id, true)?[0].state, "doing");
        assert!(!server.store.admit_external_events()?);
    }
    Ok(())
}

#[tokio::test]
async fn expired_or_misdirected_result_never_completes_a_job() -> Result<()> {
    for reply in [
        r#"echo '{"type":"error","value":"ResultExpired"}'"#,
        r#"echo '{"type":"agent_result","value":{"job":{"end":{"Exit":0},"worker_reports":{"outcome":{"outcome":"succeeded"}}}}}'"#,
        r#"echo '{"type":"agent_result","value":{"job":{"job":"other","end":{"Exit":0},"worker_reports":{"outcome":{"outcome":"succeeded"}}}}}'"#,
    ] {
        let home = tempfile::tempdir()?;
        let script = format!(r#"
case "$request" in
    *'"op":"events"'*) echo '{{"type":"end"}}' ;;
    *'"op":"result"'*) {reply} ;;
    *) exit 2 ;;
esac"#);
        let server = fake_server(home.path(), &script)?;
        let job = checkpoint(&server, false, json!({}))?;
        jobs::run_worker(&server, &job, watch::channel(false).1).await?;
        let status = serde_json::to_value(server.store.worker_status(&job.thread_id, Some(&job.id))?)?;
        assert_eq!(status[0]["status"], "stale");
        assert!(server.store.active_workers()?.is_empty());
        assert_eq!(server.store.todo_list(&job.thread_id, true)?[0].state, "todo");
        assert!(!server.store.get(&job.thread_id)?.unwrap().events.iter().any(|event|
            matches!(event.body, EventBody::ResultLinked { .. })));
    }
    Ok(())
}

// Exercise both entry points against exactly the same writable project.
// The bridge records the request without contacting a model or running a command.
fn writable_project(home: &Path) -> Result<Server> {
    use fuzukue_server_protocol::negotiation::{Hello, INTEGRATION_PREFLIGHT};
    let offer = Hello::local(&[INTEGRATION_PREFLIGHT]);
    let ack = offer.negotiate(&offer).unwrap();
    let greeting = format!(
        "printf '%s\\n' '{}'\nIFS= read -r hello || exit 1\nprintf '%s\\n' '{}'",
        json!({"type":"authenticated","hello":offer}),
        json!({"type":"hello_ack","value":ack}),
    );
    fake_server_with_config(home, r#"
case "$request" in
    *'"op":"observe_workspace"'*) echo '{"type":"version","value":{"id":"base","base_commit":"unchanged"}}' ;;
    *'"op":"integration_preflight"'*)
        echo preflight >> "$2"
        echo '{"type":"integration_preflight","value":null}' ;;
    *'"op":"submit"'*|*'"op":"develop"'*)
        printf '%s\n' "$request" >> "$2.submissions"
        echo '{"type":"accepted","value":{"accepted":{"id":"coast-remote"}}}' ;;
    *'"op":"events"'*) echo '{"type":"end"}' ;;
    *'"op":"status"'*) echo '{"type":"agent_status","value":{}}' ;;
    *'"op":"result"'*) echo '{"type":"agent_result","value":{"job":{"job":"coast-remote","changed":false,"end":{"Exit":0},"worker_reports":{"outcome":{"outcome":"no_change","summary":"Tide table","evidence":[{"kind":"brief_sha256","id":"test"}]}}},"outcome":"no_change"}}' ;;
    *) exit 4 ;;
esac"#, r#"
writable = true
allow_network = true
test = { argv = ["synthetic-check"], timeout_ms = 1000 }
"#, &greeting)
}

#[tokio::test]
async fn ordinary_chat_delegates_one_thread_todo_with_its_project_permissions() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = writable_project(home.path())?;
    let store = &server.store;
    let thread = store.create_with_permission("Development", PermissionMode::AcceptEdits)?.id;
    let call = |name, args| jobs::tools::call(&server, &thread, name, args, None);
    let finish_turn = || -> Result<()> {
        let turn = store.active_turn(&thread)?.context("Missing chat turn")?;
        store.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])
    };

    store.admit(&thread, "record", "Keep the example and docs tasks for later.")?;
    let example = call("todo_add", json!({"text":"Check the example"}))?["id"].clone();
    let docs = call("todo_add", json!({"text":"Check the docs"}))?["id"].clone();
    finish_turn()?;
    store.admit(&thread, "discuss", "Could the table format change someday?")?;
    finish_turn()?;
    assert!(store.active_workers()?.is_empty());

    let request = "Go ahead with the checks. Use the tide table for the example.";
    store.admit(&thread, "work", request)?;
    call("todo_set_spec", json!({"id":example,"spec":"Verify the tide table","waiting":false}))?;
    let delegated = call("delegate", json!({"instruction":"Verify the tide table","closes":[example]}))?;
    finish_turn()?;
    let jobs = store.active_workers()?;
    assert_eq!(jobs.len(), 1);
    let job = &jobs[0];
    assert_eq!(delegated["job_id"], job.id);
    assert!(serde_json::from_str::<Value>(&job.spec)?.get("proposal").is_none());
    assert_eq!(store.todo_list(&thread, false)?[0].state, "doing");
    tokio::time::timeout(Duration::from_secs(10), jobs::run_worker(&server, job, watch::channel(false).1)).await??;

    let recorded: Value = serde_json::from_str(&fs::read_to_string(home.path().join("calls.submissions"))?)?;
    let job_call = &recorded["call"];
    assert_eq!(job_call["op"], "develop");
    assert_eq!(job_call["test"]["argv"], json!(["synthetic-check"]));
    assert_eq!(job_call["input"]["permissions"], json!({"mode":"Writable","allow_network":true}));
    let message: Value = serde_json::from_str(job_call["input"]["instruction"].as_str().unwrap())?;
    assert_eq!(message["original_request"], request);
    assert_eq!(message["command"], "Verify the tide table");
    assert!(fs::read_to_string(home.path().join("calls"))?.contains("preflight"));
    assert!(store.list_questions(&thread, "")?.unwrap().0.is_empty());
    let open = call("todo_list", json!({}))?;
    assert_eq!(open.as_array().unwrap().len(), 1);
    assert_eq!(open[0]["id"], docs);
    assert_eq!(open[0]["state"], "todo");
    assert!(store.admit_external_events()?);
    let event: Value = serde_json::from_str(&store.active_turn(&thread)?.unwrap().text)?;
    assert_eq!(event["completed_todo_ids"], json!([example]));
    assert!(store.active_workers()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn plan_dispatch_reaches_real_worker_and_result_path_without_grants_or_follow_on_turns() -> Result<()> {
    use fuzukue_server_protocol::research_desk::PlanDispatch;
    let home = tempfile::tempdir()?;
    let server = writable_project(home.path())?;
    let thread = server.store.create("Synthetic readings")?.id;
    server.store.set_permission_mode(&thread, PermissionMode::AllowAll)?;
    let action = |action| server.dispatch(Request::ResearchDesk {thread_id:thread.clone(),action});
    let Response::PlanDestination { destination,.. } = action(ResearchAction::PlanDestination {
        role: fuzukue_server_protocol::WorkRole::Heavy,
    })? else { anyhow::bail!("Missing route") };
    let dispatch = PlanDispatch {
        request_id: format!("plan-{}", "1".repeat(32)), destination,
        instruction:"Use only the two selected lines".into(),
    };
    assert!(server.store.active_workers()?.is_empty());
    let mut changed = dispatch.clone();
    changed.destination.project = "another project".into();
    assert!(matches!(action(ResearchAction::DispatchStep {dispatch:changed})?,Response::Error{..}));
    let mut accepted = None;
    for _ in 0..2 {
        let response = action(ResearchAction::DispatchStep { dispatch: dispatch.clone() })?;
        let Response::Accepted {cursor,..} = response else { anyhow::bail!("Unexpected receipt {response:?}") };
        assert_eq!(*accepted.get_or_insert(cursor),cursor);
    }
    let jobs = server.store.active_workers()?;
    assert_eq!(jobs.len(),1);
    let job = &jobs[0];
    tokio::time::timeout(Duration::from_secs(10),jobs::run_worker(&server,job,watch::channel(false).1)).await??;
    let request: Value = serde_json::from_str(&fs::read_to_string(home.path().join("calls.submissions"))?)?;
    assert_eq!(request["call"]["op"], "submit");
    assert!(request["call"].get("test").is_none());
    assert!(!fs::read_to_string(home.path().join("calls"))?.contains("preflight"));
    let input = &request["call"]["input"];
    assert_eq!(input["permissions"],json!({"mode":"ReadOnly","allow_network":false}));
    assert!(input["attachments"].is_null());
    assert_eq!(serde_json::from_str::<Value>(input["instruction"].as_str().unwrap())?,
        json!({"command": dispatch.instruction}));
    assert_eq!(server.store.result_link(&thread,&job.id)?,Some(("developer".into(),"coast-remote".into())));
    assert!(!server.store.admit_external_events()?);
    let (_,events,_) = server.store.get_question(&thread,&dispatch.request_id,0)?.unwrap();
    assert!(events.iter().any(|e|e.job_id.as_ref()==Some(&job.id) &&
        matches!(&e.event.body,EventBody::WorkerStatus{status,..} if status=="completed")));
    Ok(())
}
