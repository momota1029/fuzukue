use super::*;
use crate::store::{Action, Admission, Store};
use fuzukue_server_protocol::EventBody;
use std::{fs, os::unix::fs::PermissionsExt};

const APP_SERVER: &str = r#"#!/usr/bin/env python3
import json
import sys
from pathlib import Path

mode = Path("mode").read_text()
thread, turn = "backend-thread", "backend-turn"
scope = {"threadId": thread, "turnId": turn}
steers = []
starts = 0

def emit(**frame):
    print(json.dumps(frame), flush=True)

def answer(text, status="completed"):
    if text is not None:
        emit(method="item/completed", params=dict(scope, item={
            "type": "agentMessage", "id": "reply", "text": text}))
    emit(method="turn/completed", params=dict(scope, turn={"id": turn, "status": status}))

for line in sys.stdin:
    frame = json.loads(line)
    method, request, params = frame.get("method"), frame.get("id"), frame.get("params", {})
    if method == "initialized":
        continue
    with Path("native-requests").open("a") as log:
        print(json.dumps(frame), file=log)
    if method == "initialize":
        emit(id=request, result={"userAgent": "steering-fixture"})
    elif method == "account/rateLimits/read":
        if mode == "slow-quota":
            quota_request = request
            continue
        emit(id=request, result={})
    elif method == "turn/start":
        assert params["threadId"] == thread
        starts += 1
        if mode == "slow-quota":
            emit(id=quota_request, error={"code": -32601, "message": "Unavailable"})
            emit(id=request, result={"turn": {"id": turn, "status": "inProgress"}})
            answer("Ready")
            continue
        if mode.startswith("recover-"):
            if starts == 2:
                assert params["input"] == [{"type":"text", "text": "Continue the interrupted work in this conversation. Check what already completed before taking any action; do not repeat tools or changes. Report the result or a blocking uncertainty.", "text_elements":[]}]
                if mode == "recover-steer":
                    turn = "recovery-turn"
                    scope = {"threadId": thread, "turnId": turn}
                    emit(id=request, result={"turn": {"id": turn, "status": "inProgress"}})
                    emit(method="item/agentMessage/delta", params=dict(scope, itemId="retry", delta="Recovering"))
                    continue
                emit(id=request, result={"turn": {"id": turn, "status": "inProgress"}})
                answer("Reconciled")
                continue
            assert starts == 1
        emit(id=request, result={"turn": {"id": turn, "status": "inProgress"}})
        if mode.startswith("recover-"):
            if mode == "recover-tool":
                emit(method="item/started", params=dict(scope, item={"id":"pending","type":"mcpToolCall"}))
            emit(method="item/agentMessage/delta", params=dict(scope, itemId="draft", delta="Ready"))
            continue
        if mode == "success":
            emit(method="turn/plan/updated", params=dict(scope, explanation="PRIVATE-PROMPT", plan=[
                {"step": "Check the examples", "status": "inProgress", "extra": "PRIVATE-ANALYSIS"},
                {"step": "Update the examples", "status": "inProgress"},
                {"step": "Review the result", "status": "pending"},
                {"step": "/private/example", "status": "pending"},
            ]))
            emit(method="turn/plan/updated", params=dict(scope, turnId="stale", plan=[
                {"step": "STALE-TURN", "status": "completed"}]))
            emit(method="turn/plan/updated", params=dict(scope, threadId="other", plan=[
                {"step": "OTHER-CHAT", "status": "completed"}]))
            emit(method="item/started", params=dict(scope, item={
                "id": "cmd", "type": "commandExecution", "command": "PRIVATE-COMMAND"}))
            emit(method="item/started", params=dict(scope, item={
                "id": "edit", "type": "fileChange", "changes": [{"path": "PRIVATE-PATH"}]}))
            emit(method="item/completed", params=dict(scope, item={
                "id": "cmd", "type": "commandExecution", "aggregatedOutput": "PRIVATE-OUTPUT"}))
            emit(method="item/completed", params=dict(scope, item={
                "id": "reason", "type": "reasoning", "summary": ["PRIVATE-REASONING"]}))
        emit(method="item/agentMessage/delta", params=dict(scope, itemId="draft", delta="Working"))
        if mode == "approval":
            emit(id="approval", method="item/commandExecution/requestApproval",
                 params=dict(scope, command="fixture"))
    elif method == "turn/steer":
        assert params["threadId"] == thread and params["expectedTurnId"] == turn
        client = params["clientUserMessageId"]
        text, = params["input"]
        assert text["type"] == "text"
        assert client not in [key for key, _ in steers]
        steers.append((client, text["text"]))
        if mode == "disconnect":
            sys.exit()
        if mode == "unsupported":
            emit(id=request, error={"code": -32601, "message": "Method not found"})
            answer("Original completed")
            continue
        if mode == "race":
            answer("Original completed")
            emit(id=request, error={"code": -32600, "message": "no active turn to steer"})
            continue
        item = {"type": "userMessage", "id": "item-" + client, "clientId": client, "content": [text]}
        if mode == "wrong-item":
            emit(method="item/completed", params=dict(scope, turnId="other-turn", item=item))
            emit(method="item/completed", params=dict(scope, threadId="other-thread", item=item))
        elif mode != "ack-only":
            emit(method="item/completed", params=dict(scope, item=item))
        emit(id=request, result={"turnId": "other-turn" if mode == "wrong-reply" else turn})
        if (mode == "success" and len(steers) == 2) or mode.startswith("wrong-") or mode in ("ack-only", "recover-steer"):
            answer("Using " + steers[-1][1])
    elif method == "turn/interrupt":
        assert (mode == "cancel" or mode.startswith("recover-")) and params == scope
        if mode == "recover-drain":
            emit(method="item/started", params=dict(scope, item={"id":"in-flight","type":"mcpToolCall"}))
        if mode == "recover-approval":
            emit(id="late-approval", method="item/commandExecution/requestApproval",
                 params=dict(scope, command="late command"))
        emit(id=request, result={})
        answer("Racing success" if mode == "recover-race" else None,
               "failed" if mode == "recover-failed" else "completed" if mode == "recover-race" else "interrupted")
    elif request == "approval":
        assert mode == "approval" and frame["result"]["decision"] == "decline"
        answer("Approval declined")
    else:
        raise RuntimeError(frame)
"#;

struct Fixture {
    home: tempfile::TempDir,
    server: Arc<Server>,
    connection: Connection,
    driver: JoinHandle<Result<()>>,
    id: String,
}

impl Fixture {
    async fn new(mode: &str) -> Result<Self> {
        let home = tempfile::tempdir()?;
        fs::write(home.path().join("mode"), mode)?;
        let executable = home.path().join("fake-codex");
        fs::write(&executable, APP_SERVER)?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
        let server = Arc::new(crate::service::test_fixture(home.path())?);
        let id = server.store.create("Steering fixture")?.id;
        server.store.admit(&id, "original", "Start work")?;
        server.store.set_conversation(&id, &conversation())?;
        let mut rpc = CodexTransport::start_resident(executable.as_os_str(), home.path())
            .map_err(anyhow::Error::msg)?;
        rpc.initialize_as("steering-test")
            .await
            .map_err(anyhow::Error::msg)?;
        let (commands, incoming) = mpsc::channel(64);
        let idle = IdleThreads::default();
        let driver = tokio::spawn(drive(rpc, incoming, idle.clone(), Default::default()));
        let connection = Connection {
            commands,
            idle,
            disabled_mcp: Arc::new(Map::new()),
        };
        Ok(Self {
            home,
            server,
            connection,
            driver,
            id,
        })
    }

    fn start(&self) -> JoinHandle<Result<Option<String>>> {
        let server = self.server.clone();
        let connection = self.connection.clone();
        let id = self.id.clone();
        tokio::spawn(async move {
            let turn = server
                .store
                .active_turn(&id)?
                .context("missing fixture turn")?;
            connection
                .turn(
                    &Opened { text_only: false, conversation: conversation(), resumed: true, effort_changed: false },
                    turn.text.clone(),
                    &server,
                    &turn,
                    Some(&BTreeMap::new()),
                    true,
                    true,
                )
                .await
        })
    }

    fn worker_completion(&self) -> Result<Turn> {
        let db = &self.server.store;
        db.delegate(&self.id, "project", &json!({"instruction":"Check the draft"}), 4)?;
        self.finish("completed")?;
        let job = db.active_workers()?.pop().context("missing fixture job")?;
        db.finish_worker(&job, "completed", "Synthetic report", None, None, None)?;
        assert!(db.admit_external_events()?);
        let turn = db.active_turn(&self.id)?.context("missing worker turn")?;
        assert_eq!(turn.source(), "worker_event");
        Ok(turn)
    }

    async fn wait_for(&self, predicate: impl Fn(&EventBody) -> bool) -> Result<()> {
        let mut changed = self.server.subscribe_changes();
        timeout(Duration::from_secs(5), async {
            loop {
                if self.events()?.iter().any(|event| predicate(&event.body)) {
                    return Ok::<_, anyhow::Error>(());
                }
                changed.changed().await?;
            }
        })
        .await?
    }

    fn events(&self) -> Result<Vec<fuzukue_server_protocol::Event>> {
        self.server.store.events_after(&self.id, 0)
    }

    fn post(&self, id: &str, text: &str) -> Result<Admission> {
        self.server
            .store
            .admit_message(&self.id, id, text, &[], true)
    }

    fn finish(&self, outcome: &str) -> Result<()> {
        let turn = self
            .server
            .store
            .active_turn(&self.id)?
            .context("missing original turn")?;
        self.server.checkpoint(
            &turn,
            None,
            None,
            &[EventBody::TurnFinished {
                outcome: outcome.into(),
            }],
        )
    }

    async fn check_requests(self, methods: &[&str]) -> Result<()> {
        drop(self.connection);
        let _ = timeout(Duration::from_secs(5), self.driver).await??;
        let requests = fs::read_to_string(self.home.path().join("native-requests"))?;
        let methods_seen: Vec<String> = requests
            .lines()
            .filter_map(|line| {
                serde_json::from_str::<Value>(line).unwrap()["method"]
                    .as_str()
                    .map(str::to_owned)
            })
            .filter(|method| method.starts_with("turn/"))
            .collect();
        assert_eq!(methods_seen, methods);
        Ok(())
    }
}

fn conversation() -> Conversation {
    Conversation {
        fast: false,
        id: "backend-thread".into(),
        runtime: RUNTIME.into(),
        model_provider: None,
        model: Some("fixture".into()),
        effort: None,
    }
}

async fn reply(task: JoinHandle<Result<Option<String>>>) -> Result<Option<String>> {
    timeout(Duration::from_secs(5), task).await??
}

#[tokio::test]
async fn an_unanswered_quota_probe_does_not_delay_the_first_turn() -> Result<()> {
    let f = Fixture::new("slow-quota").await?;
    let reply = timeout(Duration::from_millis(800), f.start()).await???;
    assert_eq!(reply.as_deref(), Some("Ready"));
    f.check_requests(&["turn/start"]).await
}

#[tokio::test]
async fn queued_previews_share_checkpoints_without_merging_items() -> Result<()> {
    let f = Fixture::new("preview").await?;
    let turn = f.server.store.active_turn(&f.id)?.unwrap();
    let servers = BTreeMap::new();
    let approval = McpApproval {
        connection: &f.connection,
        server: &f.server,
        turn: &turn,
        mcp_servers: Some(&servers),
    };
    let (tx, mut events) = mpsc::unbounded_channel();
    let delta = |item: &str, text: &str| json!({"method":"item/agentMessage/delta", "params":{
        "threadId":"desk", "turnId":"turn", "itemId":item, "delta":text
    }});
    tx.send(delta("draft", "準"))?;
    tx.send(delta("draft", "備"))?;
    tx.send(delta("draft", "中"))?;
    tx.send(delta("final", "答"))?;
    for _ in 0..65 {
        tx.send(delta("final", "え"))?;
    }
    tx.send(json!({"method":"turn/completed", "params":{
        "threadId":"desk", "turn":{"id":"turn", "status":"completed"}
    }}))?;
    let reply = follow(&mut events, "desk", "turn", false, &|| Ok(false),
        Some(&approval), RPC_TIMEOUT, &mut ContextUsage::default(), None).await?;
    assert_eq!(reply.unwrap(), format!("答{}", "え".repeat(65)));
    let previews = f.events()?.into_iter().filter_map(|event| match event.body {
        EventBody::ReplyPreview { text, replace } => Some((text, replace)),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(previews, [
        ("準".into(), true), ("備中".into(), false), ("答".into(), true),
        ("え".repeat(32), false), ("え".repeat(32), false), ("え".into(), false)
    ]);
    f.check_requests(&[]).await
}

#[tokio::test]
async fn idle_recovery_sends_one_cue_only_after_confirmed_interrupt() -> Result<()> {
    for (mode, worker, changed, expected, methods) in [
        ("recover-interrupted", false, false, Some("Reconciled"), vec!["turn/start", "turn/interrupt", "turn/start"]),
        ("recover-interrupted", true, false, Some("Reconciled"), vec!["turn/start", "turn/interrupt", "turn/start"]),
        ("recover-interrupted", false, true, None, vec!["turn/start", "turn/interrupt"]),
        ("recover-race", false, false, Some("Racing success"), vec!["turn/start", "turn/interrupt"]),
        ("recover-failed", false, false, None, vec!["turn/start", "turn/interrupt"]),
        ("recover-drain", false, false, None, vec!["turn/start", "turn/interrupt"]),
        ("recover-approval", false, false, None, vec!["turn/start", "turn/interrupt"]),
        ("recover-tool", false, false, None, vec!["turn/start", "turn/interrupt"]),
    ] {
        let f = Fixture::new(mode).await?;
        if worker {
            f.worker_completion()?;
        }
        let task = f.start();
        f.wait_for(|event| matches!(event, EventBody::ReplyPreview { .. })).await?;
        tokio::time::pause();
        if changed {
            let mut changed_conversation = conversation();
            changed_conversation.model = Some("other-model".into());
            f.server.store.set_conversation(&f.id, &changed_conversation)?;
        }
        if mode == "recover-tool" {
            tokio::time::advance(TURN_TIMEOUT + Duration::from_secs(1)).await;
            assert!(!task.is_finished());
            tokio::time::advance(ACTIVE_WORK_TIMEOUT - TURN_TIMEOUT).await;
        } else {
            tokio::time::advance(TURN_TIMEOUT + Duration::from_secs(1)).await;
        }
        tokio::time::resume();
        let result = reply(task).await;
        if let Some(expected) = expected {
            assert_eq!(result?.as_deref(), Some(expected));
        } else {
            assert!(result.is_err(), "{mode} unexpectedly resumed: {result:?}");
        }
        f.check_requests(&methods).await?;
    }
    Ok(())
}

#[tokio::test]
async fn steering_during_worker_completion_preserves_origin_permissions_and_order() -> Result<()> {
    let f = Fixture::new("success").await?;
    let worker = f.worker_completion()?;
    // The first follow-up predates turn/start. The second arrives while
    // the desk is still verifying the worker's result.
    assert_eq!(f.post("hold", "Hold the merge")?, Admission::Queued);
    let task = f.start();
    f.wait_for(|event| matches!(event, EventBody::UserMessage {
        client_request_id, steering: Some(s), ..
    } if client_request_id == "hold" && s.confirmed && s.turn_cursor == worker.cursor as u64)).await?;
    assert!(!task.is_finished());
    let db = &f.server.store;
    let current = db.active_turn(&f.id)?.unwrap();
    assert_eq!(current.source(), "worker_event");
    assert_eq!(current.permission_mode, worker.permission_mode);
    assert_eq!(current.text, worker.text);
    assert_eq!(db.set_permission_mode(&f.id, PermissionMode::AllowAll)?, Action::Conflict);
    assert!(db.has_chat_followup(&worker)?);
    assert!(matches!(f.post("hold", "Hold the merge")?, Admission::Replay(_)));
    assert_eq!(f.post("clarify", "Check tests only")?, Admission::Queued);
    assert_eq!(reply(task).await?.as_deref(), Some("Using Check tests only"));
    f.finish("completed")?;
    assert!(db.active_turn(&f.id)?.is_none());
    assert!(!db.admit_external_events()?);
    let confirmed: Vec<_> = f.events()?.into_iter().filter_map(|event| match event.body {
        EventBody::UserMessage { client_request_id, steering: Some(s), .. }
            if s.confirmed && s.turn_cursor == worker.cursor as u64 => Some(client_request_id),
        _ => None,
    }).collect();
    assert_eq!(confirmed, ["hold", "clarify"]);
    let trace = f.server.home.join("diagnostics/codex-desk-turns.json");
    if fuzukue_server_protocol::trace_ms() {
        let records: Value = serde_json::from_slice(&fs::read(trace)?)?;
        let row = &records[0];
        assert_eq!(row["steers_submitted"], 2);
        assert_eq!(row["steers_confirmed"], 2);
        assert!(row["max_steer_confirm_ms"].is_u64());
        assert!(!row.to_string().contains("Hold the merge"));
    } else {
        assert!(!trace.exists());
    }
    f.check_requests(&["turn/start", "turn/steer", "turn/steer"]).await
}

#[tokio::test]
async fn steering_reaches_the_current_recovery_turn_without_replaying_initial_input() -> Result<()> {
    let f = Fixture::new("recover-steer").await?;
    f.worker_completion()?;
    let task = f.start();
    f.wait_for(|event| matches!(event, EventBody::ReplyPreview { .. })).await?;
    tokio::time::pause();
    tokio::time::advance(TURN_TIMEOUT + Duration::from_secs(1)).await;
    tokio::time::resume();
    f.wait_for(|event| matches!(event, EventBody::ReplyPreview { text, .. } if text == "Recovering")).await?;
    assert_eq!(f.post("late", "Do not merge")?, Admission::Queued);
    assert_eq!(reply(task).await?.as_deref(), Some("Using Do not merge"));
    f.finish("completed")?;
    assert!(f.server.store.active_turn(&f.id)?.is_none());
    f.check_requests(&["turn/start", "turn/interrupt", "turn/start", "turn/steer"]).await
}

#[tokio::test]
async fn steering_preexisting_attachment_prevents_automatic_worker_recovery() -> Result<()> {
    let f = Fixture::new("recover-interrupted").await?;
    let worker = f.worker_completion()?;
    let db = &f.server.store;
    let file = fuzukue_server_protocol::Attachment {
        id: db.new_attachment_id()?, thread_id: f.id.clone(), name: "notes.txt".into(),
        media_type: "text/plain".into(), size: 4, uploaded_at: 1,
    };
    db.insert_attachment(&file)?;
    assert_eq!(db.admit_message(&f.id, "attachment", "", &[file.id], true)?, Admission::Queued);
    assert!(db.has_chat_followup(&worker)?);
    let task = f.start();
    f.wait_for(|event| matches!(event, EventBody::ReplyPreview { .. })).await?;
    tokio::time::pause();
    tokio::time::advance(TURN_TIMEOUT + Duration::from_secs(1)).await;
    tokio::time::resume();
    assert!(reply(task).await.is_err());
    f.finish("failed")?;
    assert_eq!(db.active_turn(&f.id)?.unwrap().request_id, "attachment");
    f.check_requests(&["turn/start", "turn/interrupt"]).await
}

#[tokio::test]
async fn steering_resumes_when_transport_capacity_returns_without_another_post() -> Result<()> {
    let f = Fixture::new("success").await?;
    let worker = f.worker_completion()?;
    let (commands, mut rx) = mpsc::channel(1);
    let connection = Connection { commands, ..f.connection.clone() };
    let permit = connection.commands.reserve().await?;
    let mut steering = Steering::new(&f.server, &worker, &connection, "backend-thread", "backend-turn",
        f.server.store.subscribe_chat_posts());
    assert_eq!(f.post("urgent", "Stop edits")?, Admission::Queued);
    assert!(timeout(Duration::from_millis(10), Steering::ready(&mut Some(&mut steering))).await.is_err());
    assert!(!steering.has_pending());
    drop(permit);
    let ready = timeout(Duration::from_secs(1), Steering::ready(&mut Some(&mut steering))).await?;
    steering.process(ready, &mut ContextUsage::default())?;
    assert!(matches!(rx.try_recv(), Ok(Command::Call {method: "turn/steer", params, ..})
        if params["clientUserMessageId"] == "urgent" && params["expectedTurnId"] == "backend-turn"));
    Ok(())
}

#[tokio::test]
async fn steering_delivers_before_completion_and_deduplicates() -> Result<()> {
    let f = Fixture::new("success").await?;
    let task = f.start();
    f.wait_for(|event| matches!(event, EventBody::ReplyPreview { .. }))
        .await?;
    let snapshot = f.server.store.open_work(&f.id)?;
    let desk = &snapshot["desk"];
    assert_eq!(desk["request_id"], "original");
    assert_eq!(desk["tasks"], json!({
        "plan": [
            {"step": "Check the examples", "status": "inProgress"},
            {"step": "Update the examples", "status": "inProgress"},
            {"step": "Review the result", "status": "pending"},
        ],
        "activities": [["edit", 1]],
    }));
    assert!(!task.is_finished());
    assert!(!snapshot.to_string().contains("PRIVATE"));
    assert!(!serde_json::to_string(&f.events()?)?.contains("Check the examples"));
    let text = "  訂正\nKeep this exact.  ";
    assert_eq!(f.post("correction", text)?, Admission::Queued);
    f.wait_for(|event| {
        matches!(event, EventBody::UserMessage {
        client_request_id, steering: Some(steering), ..
    } if client_request_id == "correction" && steering.confirmed)
    })
    .await?;
    assert!(!task.is_finished());
    let other = f.server.store.create("Other conversation")?.id;
    assert!(matches!(
        f.server
            .store
            .admit_message(&other, "correction", text, &[], true)?,
        Admission::New(_)
    ));
    let first = f.events()?.pop().unwrap();
    assert!(matches!(&first.body, EventBody::UserMessage { text: saved, .. } if saved == text));
    assert_eq!(f.post("correction", text)?, Admission::Replay(first.cursor));
    assert_eq!(f.post("correction", "different")?, Admission::Conflict);
    assert_eq!(
        f.post("supplement", "use the new draft")?,
        Admission::Queued
    );
    assert_eq!(
        f.post("supplement", "use the new draft")?,
        Admission::Queued
    );
    assert_eq!(
        reply(task).await?.as_deref(),
        Some("Using use the new draft")
    );
    f.finish("completed")?;
    assert!(f.server.store.open_work(&f.id)?["desk"].is_null());
    assert!(!f.server.store.get(&f.id)?.unwrap().active);
    let reopened = Store::open(&f.home.path().join("conversations.sqlite3"))?;
    assert_eq!(
        reopened.admit_message(&f.id, "correction", text, &[], true)?,
        Admission::Replay(first.cursor)
    );
    f.check_requests(&["turn/start", "turn/steer", "turn/steer"])
        .await
}

#[tokio::test]
async fn steering_falls_back_when_rpc_is_unsupported() -> Result<()> {
    rejected("unsupported").await
}

#[tokio::test]
async fn steering_completion_race_promotes_exactly_once() -> Result<()> {
    rejected("race").await
}

async fn rejected(mode: &str) -> Result<()> {
    let f = Fixture::new(mode).await?;
    let task = f.start();
    f.wait_for(|event| matches!(event, EventBody::ReplyPreview { .. }))
        .await?;
    assert_eq!(f.post("queued", "Follow up")?, Admission::Queued);
    assert_eq!(reply(task).await?.as_deref(), Some("Original completed"));
    f.finish("completed")?;
    let events = f.events()?;
    assert!(matches!(
        events[events.len() - 2].body,
        EventBody::TurnFinished { .. }
    ));
    assert!(
        matches!(&events.last().unwrap().body, EventBody::UserMessage {
        client_request_id, steering: None, ..
    } if client_request_id == "queued")
    );
    assert_eq!(
        f.post("queued", "Follow up")?,
        Admission::Replay(events.last().unwrap().cursor)
    );
    f.check_requests(&["turn/start", "turn/steer"]).await
}

#[tokio::test]
async fn steering_preserves_the_separate_stop_request() -> Result<()> {
    let f = Fixture::new("cancel").await?;
    let task = f.start();
    f.wait_for(|event| matches!(event, EventBody::ReplyPreview { .. }))
        .await?;
    assert_eq!(f.post("steered", "Correction")?, Admission::Queued);
    f.wait_for(|event| {
        matches!(event, EventBody::UserMessage { steering: Some(steering), .. }
        if steering.confirmed)
    })
    .await?;
    assert!(matches!(
        f.server.store.cancel_turn(&f.id, Some(1))?,
        Action::Accepted(_)
    ));
    assert_eq!(f.post("after-stop", "Follow up")?, Admission::Queued);
    assert_eq!(reply(task).await?, None);
    f.finish("cancelled")?;
    assert_eq!(
        f.server.store.active_turn(&f.id)?.unwrap().request_id,
        "after-stop"
    );
    f.check_requests(&["turn/start", "turn/steer", "turn/interrupt"])
        .await
}

#[tokio::test]
async fn steering_stays_queued_during_approval() -> Result<()> {
    let f = Fixture::new("approval").await?;
    let task = f.start();
    f.wait_for(|event| matches!(event, EventBody::Approval { .. }))
        .await?;
    assert_eq!(f.post("queued", "This is chat text")?, Admission::Queued);
    let pending = f.server.store.get(&f.id)?.unwrap().pending.unwrap();
    assert!(matches!(
        f.server.store.approve(&f.id, &pending.id, false)?,
        Action::Accepted(_)
    ));
    f.server.announce_changes();
    assert_eq!(reply(task).await?.as_deref(), Some("Approval declined"));
    f.finish("completed")?;
    assert_eq!(
        f.server.store.active_turn(&f.id)?.unwrap().request_id,
        "queued"
    );
    f.check_requests(&["turn/start"]).await
}

#[tokio::test]
async fn steering_does_not_overtake_a_queued_attachment() -> Result<()> {
    use fuzukue_server_protocol::Attachment;

    let f = Fixture::new("cancel").await?;
    let task = f.start();
    f.wait_for(|event| matches!(event, EventBody::ReplyPreview { .. }))
        .await?;
    let file = Attachment {
        id: f.server.store.new_attachment_id()?,
        thread_id: f.id.clone(),
        name: "notes.txt".into(),
        media_type: "text/plain".into(),
        size: 4,
        uploaded_at: 1,
    };
    f.server.store.insert_attachment(&file)?;
    assert_eq!(
        f.server.store.admit_message(
            &f.id,
            "attachment",
            "",
            std::slice::from_ref(&file.id),
            true
        )?,
        Admission::Queued
    );
    assert_eq!(f.post("later", "Keep the order")?, Admission::Queued);
    assert!(matches!(
        f.server.store.cancel_turn(&f.id, Some(1))?,
        Action::Accepted(_)
    ));
    assert_eq!(reply(task).await?, None);
    f.finish("cancelled")?;
    let next = f.server.store.active_turn(&f.id)?.unwrap();
    assert_eq!(next.request_id, "attachment");
    assert_eq!(next.attachments, [file]);
    assert_eq!(
        f.server.store.open_work(&f.id)?["chat_followups"][0]["request_id"],
        "later"
    );
    f.check_requests(&["turn/start", "turn/interrupt"]).await
}

#[tokio::test]
async fn steering_disconnect_preserves_unconfirmed_text_without_resubmitting() -> Result<()> {
    unconfirmed("disconnect").await
}

#[tokio::test]
async fn steering_refuses_mismatched_rpc_and_item_scopes() -> Result<()> {
    unconfirmed("wrong-reply").await?;
    unconfirmed("wrong-item").await
}

#[tokio::test]
async fn steering_rpc_ack_without_user_item_is_unconfirmed() -> Result<()> {
    unconfirmed("ack-only").await
}

async fn unconfirmed(mode: &str) -> Result<()> {
    let f = Fixture::new(mode).await?;
    let task = f.start();
    f.wait_for(|event| matches!(event, EventBody::ReplyPreview { .. }))
        .await?;
    assert_eq!(f.post("uncertain", "Correction")?, Admission::Queued);
    assert_eq!(reply(task).await.is_err(), mode == "disconnect");
    let reopened = Store::open(&f.home.path().join("conversations.sqlite3"))?;
    let turn = reopened.active_turn(&f.id)?.unwrap();
    reopened.checkpoint(
        &turn,
        None,
        None,
        &[EventBody::TurnFinished {
            outcome: "failed".into(),
        }],
    )?;
    let events = f.events()?;
    let event = &events[events.len() - 2];
    assert!(
        matches!(&event.body, EventBody::UserMessage { steering: Some(steering), text, .. }
        if !steering.confirmed && text == "Correction")
    );
    assert_eq!(
        reopened.admit_message(&f.id, "uncertain", "Correction", &[], true)?,
        Admission::Replay(event.cursor)
    );
    assert!(!reopened.get(&f.id)?.unwrap().active);
    assert!(reopened.conversation(&f.id)?.is_none());
    f.check_requests(&["turn/start", "turn/steer"]).await
}
