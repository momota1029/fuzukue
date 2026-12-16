use super::{document_tests::fixture, *};
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt};

fn fake_server(home: &Path, reply: &str) -> Result<Server> {
    let mut server = fixture(home)?;
    let bridge = home.join("bridge");
    let key = home.join("owner");
    fs::write(&key, "fixture")?;
    fs::write(&bridge, format!(r#"#!/bin/sh
echo '{{"type":"authenticated"}}'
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
        "port = 0\n[models]\nfront = 'fixture'\n[toryo]\nhost = 'developer'\nbridge = {bridge:?}\nsocket = {socket:?}\nowner_key_file = {key:?}\nproject_workspace = 'fixture'\nproject_model = 'fixture'\n"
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
    *'"op":"result"'*) echo '{"type":"agent_result","value":{"job":{"end":"Cancelled"}}}' ;;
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
async fn expired_or_misdirected_result_never_completes_a_job() -> Result<()> {
    for reply in [
        r#"echo '{"type":"error","value":"ResultExpired"}'"#,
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
