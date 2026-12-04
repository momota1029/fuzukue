use std::sync::{Barrier, mpsc};
use std::thread;

use serde_json::json;

use super::*;
use crate::{Hub, test_support::TestDir};

// Exercise the exact on-disk shape deserialized by a rollback binary.
#[derive(Serialize, Deserialize)]
struct LegacyStore {
    records: Vec<Record>,
    #[serde(default)]
    full_mode: Option<ModeState>,
    #[serde(default)]
    folder_sweep: Vec<FolderGrant>,
}

fn legacy_read(queue: &Queue) -> Result<LegacyStore> {
    Ok(serde_json::from_reader(fs::File::open(queue.dir.join(FILE))?)?)
}

#[test]
fn streaming_threshold_preserves_completed_record_offsets() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let at = now();
    let mut first = queue.new_record("first".into(), request(), at);
    first.summary.state = ApprovalState::Denied;
    first.summary.reason = "文字列 with escaped \"}]\"".into();
    first.audit(at, "desktop", Some("reason".into()), AuditEvent::Denied);
    let mut second = queue.new_record("second".into(), request(), at);
    second.grant_automatic(at, FULL_MODE_PRINCIPAL, "mode");
    second.consume(at);
    let path = dir.path().join(FILE);
    crate::durable::json(&path, &LegacyStore {
        records: vec![first, second], full_mode: None, folder_sweep: Vec::new(),
    })?;
    let length = fs::metadata(&path)?.len();
    let buffered = disk::load_with_limit(&path, "workspace", length)?;
    let streamed = disk::load_with_limit(&path, "workspace", length - 1)?;
    assert_eq!(buffered.records.index.len(), 2);
    assert_eq!(streamed.records.index.len(), 2);
    for index in 0..2 {
        assert_eq!(
            serde_json::to_value(&*buffered.records.get(index)?)?,
            serde_json::to_value(&*streamed.records.get(index)?)?,
        );
    }
    Ok(())
}

#[test]
fn legacy_history_survives_range_updates_and_rollback() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let at = now();
    let mut pending = queue.new_record("pending".into(), request(), at);
    pending.summary.reason = "文字列 containing \"escaped braces } ]\"".into();
    let mut granted = queue.new_record("granted".into(), request(), at);
    granted.grant_automatic(at, FULL_MODE_PRINCIPAL, "mode");
    granted.consume(at);
    // Older queue files may have the automatic marker only in the audit history.
    granted.summary.automatic = false;
    let mut denied = queue.new_record("denied".into(), request(), at);
    denied.summary.state = ApprovalState::Denied;
    denied.audit(at, "desktop", Some("保留".into()), AuditEvent::Denied);
    let legacy = LegacyStore {
        records: vec![pending, granted, denied],
        full_mode: None,
        folder_sweep: Vec::new(),
    };
    crate::durable::json(&dir.path().join(FILE), &legacy)?;
    let queue = Queue::open("workspace".into(), dir.path())?;
    assert!(queue.lookup("granted")?.unwrap().0.automatic);
    assert_eq!(queue.lookup("denied")?.unwrap().0.state, ApprovalState::Denied);
    queue.decide("pending", ApprovalDecision::Deny, "desktop", Some("longer decision".repeat(16)))?;
    assert!(queue.lookup("granted")?.unwrap().0.automatic);
    assert_eq!(queue.lookup("denied")?.unwrap().0.state, ApprovalState::Denied);
    assert_eq!(queue.full_settings(None)?.audit[0].approval_id, "granted");
    assert_eq!(queue.pending()?.0.len(), 0);

    let mut rollback = legacy_read(&queue)?;
    assert_eq!(rollback.records.len(), 3);
    assert_eq!(rollback.records[0].summary.state, ApprovalState::Denied);
    assert_eq!(rollback.records[1].summary.consumed_at, Some(at));
    assert_eq!(rollback.records[1].history.len(), 3);
    assert_eq!(rollback.records[2].history[1].reason.as_deref(), Some("保留"));
    assert!(rollback.records.iter().all(|record| !record.unstarted()));
    drop(queue);
    let queue = Queue::open("workspace".into(), dir.path())?;
    let request = request();
    assert!(!queue.consume_once("granted", &request.owner, &request.action)?);
    assert_eq!(queue.authorize_full(request.clone())?, FullAuthorization::AlreadyConsumed);
    // Simulate a subsequent write by the rollback binary. Upgrade rebuilds its index.
    let rollback_record = queue.new_record("from-rollback".into(), request, at);
    rollback.records.push(rollback_record);
    crate::durable::json(&dir.path().join(FILE), &rollback)?;
    let reopened = Queue::open("workspace".into(), dir.path())?;
    assert_eq!(reopened.pending()?.0[0].approval_id, "from-rollback");
    assert_eq!(reopened.full_settings(None)?.audit[0].approval_id, "granted");
    Ok(())
}

#[test]
fn approval_queue_opens_before_the_first_decision_and_preserves_consumption() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    queue.set_full_mode(ENABLE_FULL, "desktop", vec![], vec![])?;
    let used = request();
    assert_eq!(queue.authorize_full(used.clone())?, FullAuthorization::Granted);
    let mut pending = request();
    pending.action.args["operation"] = json!("pending");
    let id = queue.register_deferred(pending, "binding".into())?;
    drop(queue);

    let hub = Hub::new();
    hub.init_approval_queue("workspace".into(), dir.path())?;
    assert_eq!(hub.approval_binding(&id)?.as_deref(), Some("binding"));
    assert_eq!(hub.authorize_full_approval(used)?, FullAuthorization::AlreadyConsumed);
    hub.decide_approval(&id, ApprovalDecision::Deny, "desktop", None)?;
    let reopened = Queue::open("workspace".into(), dir.path())?;
    assert_eq!(reopened.lookup(&id)?.unwrap().0.state, ApprovalState::Denied);
    Ok(())
}

#[test]
fn invalid_approval_index_prevents_workspace_admission() -> Result<()> {
    let home = TestDir::new();
    let project = home.path().join("project");
    fs::create_dir(&project)?;
    let state = TestDir::new();
    let app = crate::workspaces::App::with_delegate_config(
        home.path().to_owned(), project, state.path().to_owned(),
        String::new(), None, Default::default(), Default::default(),
    )?;
    let file = state.path().join(FILE);
    fs::write(&file, b"invalid approval queue")?;
    let error = app.select(None).err().expect("invalid approvals must block admission");
    assert!(format!("{error:#}").contains("could not decode the approval queue"));
    assert_eq!(fs::read(&file)?, b"invalid approval queue");
    fs::remove_file(&file)?;
    assert!(app.select(None).is_ok());
    Ok(())
}


#[test]
fn approval_write_failure_keeps_the_last_durable_decision() -> Result<()> {
    let dir = TestDir::new();
    let state = dir.path().join("state");
    let backup = dir.path().join("state-before-failure");
    let queue = Queue::open("workspace".into(), &state)?;
    let request = request();
    let id = queue.register(request.clone())?;
    queue.decide(&id, GRANT_ONCE, "desktop", None)?;
    let (_, mut updates) = queue.pending()?;

    fs::rename(&state, &backup)?;
    fs::write(&state, "a file prevents creation of the temporary queue")?;
    let failed = queue.consume_once(&id, &request.owner, &request.action);
    fs::remove_file(&state)?;
    fs::rename(&backup, &state)?;

    assert!(failed.is_err());
    assert!(updates.try_recv().is_err());
    assert_eq!(legacy_read(&queue)?.records[0].summary.consumed_at, None);
    assert!(queue.consume_once(&id, &request.owner, &request.action)?);
    assert!(updates.try_recv()?.consumed_at.is_some());
    assert!(!queue.consume_once(&id, &request.owner, &request.action)?);
    Ok(())
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn approval_memory_kib() -> (u64, u64) {
    // This test process owns the synthetic allocations being measured.
    unsafe { libc::malloc_trim(0) };
    let rollup = fs::read_to_string("/proc/self/smaps_rollup").unwrap();
    let kib = |field| rollup.lines().find_map(|line| line.strip_prefix(field))
        .unwrap().split_whitespace().next().unwrap().parse().unwrap();
    (kib("Rss:"), kib("Pss:"))
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
#[ignore = "synthetic 60k-record memory and mutation measurement"]
fn synthetic_approval_memory() -> Result<()> {
    let dir = TestDir::new();
    let fixture = Queue::open("workspace".into(), dir.path())?;
    let file = dir.path().join(FILE);
    let at = now();
    crate::durable::write(&file, |output| {
        output.write_all(br#"{"records":["#)?;
        for index in 0..60_377 {
            if index > 0 {
                output.write_all(b",")?;
            }
            let mut registration = request();
            registration.action.args["payload"] = Value::String("x".repeat(150));
            let mut record = fixture.new_record(format!("apr_{index:032x}"), registration, at);
            if index < 60_371 {
                record.grant_automatic(at - 25 * HOUR_MS, FULL_MODE_PRINCIPAL, "synthetic-mode");
                record.consume(at);
            }
            serde_json::to_writer(&mut *output, &record)?;
        }
        output.write_all(b"]}")?;
        Ok(())
    })?;
    drop(fixture);
    let before = approval_memory_kib();
    let start = Instant::now();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let load_ms = start.elapsed().as_millis();
    assert_eq!(queue.pending()?.0.len(), 6);
    let loaded = approval_memory_kib();
    let (records, estimated_bytes) = queue.try_cache_size().unwrap();
    let start = Instant::now();
    queue.decide(&format!("apr_{:032x}", 60_376), ApprovalDecision::Deny, "synthetic", None)?;
    let decision_ms = start.elapsed().as_millis();
    let after = approval_memory_kib();
    eprintln!("synthetic approvals records={records} file_bytes={} estimated_bytes={estimated_bytes} baseline_rss_pss_kib={before:?} loaded_rss_pss_kib={loaded:?} after_rss_pss_kib={after:?} load_ms={load_ms} decision_ms={decision_ms}", file.metadata()?.len());
    eprintln!("synthetic approvals records={records} file_bytes={} estimated_bytes={estimated_bytes} baseline_rss_pss_kib={before:?} loaded_rss_pss_kib={loaded:?} after_rss_pss_kib={after:?} load_ms={load_ms} decision_ms={decision_ms}", file.metadata()?.len());
    Ok(())
}


fn request() -> Registration {
    Registration {
        thread_auto: false,
        tool_item: None,
        anchor_item: None,
        owner: ApprovalOwner {
            thread: "thread-1".into(),
            job: "job-1".into(),
            requester: "worker-1".into(),
        },
        risk: ApprovalRisk::Mid,
        unattended: ApprovalUnattended::DeferAndContinue,
        reason: "Edit requested".into(),
        expires_at: now() + 60_000,
        action: Action {
            tool: "fixture_write".into(),
            args: json!({"secret": "fixture-secret", "path": "chapter.md"}),
            scope: json!({"checkout": "work-1", "before": "abc"}),
        },
        display_args: json!({"secret": "[redacted]", "path": "chapter.md"}),
        display_scope: json!({"checkout": "work-1"}),
    }
}

fn hub(dir: &Path) -> Hub {
    let hub = Hub::new();
    hub.init_approval_queue("workspace".into(), dir).unwrap();
    hub
}

#[test]
fn full_approval_grants_one_claim_and_masks_its_history() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let request = || {
        let mut request = request();
        request.action.tool = "fs_write".into();
        request
    };
    assert_eq!(queue.authorize_full(request())?, FullAuthorization::Human);

    let change = FullApprovalChange::Full {
        duration: FullApprovalDuration::OneHour,
    };
    let enabled = queue.set_full_mode(change, "test-user", vec![], vec![])?.0.unwrap();
    assert_eq!(enabled.expires_at, Some(enabled.enabled_at + HOUR_MS));
    assert_eq!(queue.authorize_full(request())?, FullAuthorization::Granted);
    assert_eq!(queue.authorize_full(request())?, FullAuthorization::AlreadyConsumed);

    let mut push = request();
    push.action.tool = "git push".into();
    push.unattended = ApprovalUnattended::NeverUnattended;
    let mut desk_push = request();
    desk_push.owner = crate::full_approval::desk_owner("thread-1");
    desk_push.action.tool = "git push".into();
    desk_push.unattended = ApprovalUnattended::NeverUnattended;
    assert_eq!(queue.authorize_full(push)?, FullAuthorization::Human);
    let pending = queue.register(desk_push)?;
    assert_eq!(queue.pending()?.0[0].approval_id, pending);
    let audit = queue.full_settings(None)?;
    assert_eq!(audit.audit.len(), 1);
    assert!(audit.audit.iter().all(|entry| entry.granted_by == "full_mode" && entry.action.args == json!("[redacted]")));
    assert_eq!(audit.last_24_hours_by_tool["fs_write"], 1);

    let mut unclaimed = request();
    unclaimed.action.args = json!({"other": "contents"});
    let owner = unclaimed.owner.clone();
    let action = unclaimed.action.clone();
    let id = queue.register(unclaimed)?;
    queue.set_full_mode(FullApprovalChange::Off, "test-user", vec![], vec![])?;
    assert!(queue.consume_once(&id, &owner, &action)?);
    assert!(!queue.consume_once(&id, &owner, &action)?);
    assert!(queue.full_settings(None)?.active.is_none());
    Ok(())
}

fn stored_mcp_approval(
    queue: &Queue, id: &str, job: &str, anchor: &str, tool: &str, input: &Value,
) -> Record {
    let at = now();
    let mut request = crate::full_approval::desk_registration("thread", "claude", tool, id, input);
    request.owner.job = job.into();
    request.anchor_item = Some(anchor.into());
    let mut record = queue.new_record(id.into(), request, at);
    record.grant_automatic(at, FULL_MODE_PRINCIPAL, "fixture");
    record.consume(at);
    record
}

#[test]
fn mcp_binding_skips_unrelated_jobs_and_anchors_before_reading_records() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let file = dir.path().join(FILE);
    let input = json!({"limit": 2});
    let records = vec![
        stored_mcp_approval(&queue, "other-job", "other", "anchor", "mcp/git_log", &input),
        stored_mcp_approval(&queue, "other-anchor", "job", "old", "mcp/git_log", &input),
    ];
    queue.write_json(FILE, &LegacyStore { records, full_mode: None, folder_sweep: vec![] })?;

    let queue = Queue::open("workspace".into(), dir.path())?;
    // Make disk reads fail after opening the index so an unnecessary decode fails the test.
    fs::OpenOptions::new().write(true).truncate(true).open(file)?;
    assert!(queue.lookup("other-job").is_err());
    queue.bind_mcp_tool("thread", "job", "mcp__fuzukue__git_log", &input, "tool", "anchor")?;
    Ok(())
}

#[test]
fn mcp_binding_preserves_exact_matching_order_and_durability() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let input = json!({"limit": 2});
    let stored = |id, tool, input: &Value| {
        stored_mcp_approval(&queue, id, "job", "anchor", tool, input)
    };
    let records = vec![
        stored("other-input", "mcp/git_log", &json!({"limit": 4})),
        stored("other-tool", "mcp/git_status", &input),
        stored("first", "mcp/git_log", &input),
        stored("second", "mcp/git_log", &input),
    ];
    queue.write_json(FILE, &LegacyStore { records, full_mode: None, folder_sweep: vec![] })?;

    let queue = Queue::open("workspace".into(), dir.path())?;
    let bind = |queue: &Queue, item| {
        queue.bind_mcp_tool("thread", "job", "mcp__fuzukue__git_log", &input, item, "anchor")
    };
    bind(&queue, "first-call")?;

    let reopened = Queue::open("workspace".into(), dir.path())?;
    bind(&reopened, "first-call")?;
    assert!(reopened.lookup("second")?.unwrap().0.tool_item.is_none());
    bind(&reopened, "second-call")?;
    let legacy = legacy_read(&reopened)?;
    assert!(legacy.records[0].summary.tool_item.is_none());
    assert!(legacy.records[1].summary.tool_item.is_none());
    assert_eq!(legacy.records[2].summary.tool_item.as_deref(), Some("first-call"));
    assert_eq!(legacy.records[3].summary.tool_item.as_deref(), Some("second-call"));
    Ok(())
}

#[test]
fn approval_receipts_follow_their_tool_and_job_across_restart() -> Result<()> {
    use fuzukue_proto::{Actor, ApprovalReceipt, ServerEvent};

    fn receipts(events: &[ServerEvent]) -> Vec<ApprovalReceipt> {
        events.iter().filter_map(|event| match event {
            ServerEvent::LocalNotice { localized: Some(message), .. } => ApprovalReceipt::from_message(message),
            _ => None,
        }).collect()
    }

    let temp = TestDir::new();
    let session = "thread-1";
    let job = "delegate:fixture";
    let hub = hub(temp.path());
    hub.approval_queue.get().unwrap().set_full_mode(ENABLE_FULL, "fixture", vec![], vec![])?;
    let prompt = ServerEvent::UserPrompt {
        session: session.into(), item: "prompt".into(), text: "Fixture".into(),
        paths: vec![], to_worker: false,
    };
    hub.publish(prompt.clone());

    let call = |item: &str, actor, name: &str, input| ServerEvent::ToolCall {
        session: session.into(), item: item.into(), actor, name: name.into(), input,
    };
    let log = call("log", Actor::Claude, "mcp__fuzukue__git_log", json!({"limit": 2}));
    assert_eq!(hub.authorize_full_approval(crate::full_approval::desk_registration(
        session, "claude", "mcp/git_log", "before-log", &json!({"limit": 2}),
    ))?, FullAuthorization::Granted);
    drop(hub);

    let hub = self::hub(temp.path());
    hub.publish(prompt);
    hub.publish(log.clone());
    let persisted = legacy_read(hub.approval_queue.get().unwrap())?;
    assert_eq!(persisted.records[0].summary.tool_item.as_deref(), Some("log"));

    let later = call("later", Actor::Claude, "mcp__fuzukue__git_log", json!({"limit": 4}));
    hub.publish(later.clone());
    assert_eq!(hub.authorize_full_approval(crate::full_approval::desk_registration(
        session, "claude", "mcp/git_log", "after-log", &json!({"limit": 4}),
    ))?, FullAuthorization::Granted);

    let mut worker = crate::full_approval::worker_registration(
        session, job, "claude", "Bash", "worker-rpc", &json!({"command": "true"}),
    );
    worker.tool_item = Some(format!("{job}:tool"));
    assert_eq!(hub.authorize_full_approval(worker)?, FullAuthorization::Granted);
    let worker = call(&format!("{job}:tool"), Actor::System, "Bash", json!({"command": "true"}));

    let mut pending = request();
    pending.owner = crate::full_approval::desk_owner(session);
    let denied = hub.register_approval(pending)?;
    hub.decide_approval(&denied, ApprovalDecision::Deny, "fixture", None)?;

    let tail = call("tail", Actor::Claude, "Read", json!({}));
    let page = || vec![log.clone(), later.clone(), worker.clone()];
    let shown = receipts(&hub.history_with_approval_receipts(session, page())?);
    assert_eq!(shown.len(), 4);
    assert_eq!(shown[0].tool_item.as_deref(), Some("log"));
    assert_eq!(shown[1].tool_item.as_deref(), Some("later"));
    assert_eq!(shown[2].state, ApprovalState::Denied);
    assert_eq!(shown[2].anchor_item.as_deref(), Some("later"));
    assert_eq!(shown[3].job(), Some(job));
    assert!(receipts(&hub.history_with_approval_receipts(session, vec![tail.clone()])?).is_empty());
    assert!(hub.pending_approvals()?.0.is_empty());
    drop(hub);

    let restarted = self::hub(temp.path());
    assert_eq!(receipts(&restarted.history_with_approval_receipts(session, page())?), shown);
    assert!(receipts(&restarted.history_with_approval_receipts(session, vec![tail])?).is_empty());
    let (pending, mut updates) = restarted.pending_approvals()?;
    assert!(pending.is_empty());
    assert!(matches!(updates.try_recv(), Err(broadcast::error::TryRecvError::Empty)));
    Ok(())
}

#[test]
fn full_approval_expiry_and_until_disabled() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let change = FullApprovalChange::Full {
        duration: FullApprovalDuration::EightHours,
    };
    queue.set_full_mode_at(change, "test-user", || 0, vec![], vec![], |_| true)?;
    queue.with_store(|| 8 * HOUR_MS - 1, |store, now| {
        assert!(store.active_mode(now).is_some());
        assert!(store.active_mode(now + 1).is_none());
        Ok(())
    })?;

    let until_disabled = queue.set_full_mode(FullApprovalChange::Full {
        duration: FullApprovalDuration::UntilDisabled,
    }, "test-user", vec![], vec![])?.0.unwrap();
    assert_eq!(until_disabled.expires_at, None);
    assert!(crate::full_approval::command(&hub(dir.path()), "8h", None).is_err());
    assert!(queue.full_settings(None)?.active.is_some());
    Ok(())
}

const GRANT_ONCE: ApprovalDecision = ApprovalDecision::Grant {
    scope: ApprovalGrantScope::Once,
};
const ENABLE_FULL: FullApprovalChange = FullApprovalChange::Full {
    duration: FullApprovalDuration::UntilDisabled,
};

#[test]
fn deferred_recovery_selects_only_unstarted_bound_requests_after_reload() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let registration = |tool: &str, sequence: u64| {
        let mut registration = request();
        registration.action.tool = tool.into();
        registration.action.args = json!(sequence);
        registration
    };
    let deferred = |tool, sequence| {
        queue.register_deferred(registration(tool, sequence), format!("digest-{sequence}"))
    };

    let pending = deferred("exec", 1)?;
    let granted = deferred("run_tests", 2)?;
    queue.decide(&granted, GRANT_ONCE, "desktop", None)?;
    let denied = deferred("exec", 3)?;
    queue.decide(&denied, ApprovalDecision::Deny, "desktop", None)?;
    let consumed = deferred("exec", 4)?;
    queue.decide(&consumed, GRANT_ONCE, "desktop", None)?;
    let claim = registration("exec", 4);
    assert!(queue.consume_once(&consumed, &claim.owner, &claim.action)?);
    queue.register(registration("exec", 5))?;
    deferred("other", 6)?;

    let reopened = Queue::open("workspace".into(), dir.path())?;
    assert_eq!(reopened.deferred_recovery_ids(&["run_tests", "exec"])?, [pending, granted]);
    Ok(())
}

#[test]
fn full_sweep_and_human_decision_record_one_winner() -> Result<()> {
    for _ in 0..8 {
        let dir = TestDir::new();
        let queue = Queue::open("workspace".into(), dir.path())?;
        let registration = request();
        let (owner, action) = (registration.owner.clone(), registration.action.clone());
        let id = queue.register(registration)?;
        let (_, mut updates) = queue.pending()?;
        let barrier = Barrier::new(2);

        let denied = thread::scope(|scope| -> Result<_> {
            let human = scope.spawn(|| {
                barrier.wait();
                queue.decide(&id, ApprovalDecision::Deny, "desktop", None)
            });
            barrier.wait();
            queue.set_full_mode(ENABLE_FULL, "desktop", vec![], vec![])?;
            Ok(human.join().unwrap().is_ok())
        })?;
        let decision = updates.try_recv()?;
        assert_eq!(decision.approval_id, id);
        assert!(updates.try_recv().is_err());
        assert!(queue.pending()?.0.is_empty());
        if denied {
            assert_eq!(decision.state, ApprovalState::Denied);
            assert!(queue.full_settings(None)?.audit.is_empty());
            assert!(!queue.consume_once(&id, &owner, &action)?);
        } else {
            assert_eq!(decision.state, ApprovalState::Granted);
            assert_eq!(queue.full_settings(None)?.audit[0].approval_id, id);
            assert!(queue.consume_once(&id, &owner, &action)?);
            assert!(!queue.consume_once(&id, &owner, &action)?);
        }
        let saved = legacy_read(&queue)?;
        assert_eq!(saved.records[0].history.iter().filter(|entry| {
            matches!(entry.event, AuditEvent::Granted { .. } | AuditEvent::Denied)
        }).count(), 1);
    }
    Ok(())
}

#[test]
fn full_approval_preserves_an_active_legacy_lease() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let eligible = queue.register(request())?;
    let mut control_plane = request();
    control_plane.owner = crate::full_approval::desk_owner("thread-1");
    control_plane.action.tool = "self_update".into();
    let human = queue.register(control_plane)?;
    queue.write_json("full-approval-mode.json", &Some(ActiveMode {
        id: "saved-mode".into(),
        settings: FullApprovalMode {
            duration: FullApprovalDuration::UntilDisabled,
            enabled_at: now(),
            expires_at: None,
            enabled_by: "desktop".into(),
        },
    }))?;
    drop(queue);

    let restarted = hub(dir.path());
    restarted.restore_full_approval()?;
    let settings = restarted.full_approval_settings(None)?;
    assert_eq!(settings.active.unwrap().enabled_by, "desktop");
    assert_eq!(settings.audit.len(), 1);
    assert_eq!(settings.audit[0].approval_id, eligible);
    let pending = restarted.pending_approvals()?.0;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].approval_id, human);
    let request = request();
    assert!(restarted.consume_once_approval(&eligible, &request.owner, &request.action)?);
    Ok(())
}

#[test]
fn consumed_full_approval_is_idempotent_across_toggles_and_restart() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    queue.set_full_mode(ENABLE_FULL, "desktop", vec![], vec![])?;
    let id = queue.register(request())?;
    assert_eq!(queue.authorize_full(request())?, FullAuthorization::Granted);
    queue.set_full_mode(FullApprovalChange::Off, "desktop", vec![], vec![])?;
    assert_eq!(queue.authorize_full(request())?, FullAuthorization::AlreadyConsumed);
    queue.set_full_mode(ENABLE_FULL, "desktop", vec![], vec![])?;
    assert_eq!(queue.authorize_full(request())?, FullAuthorization::AlreadyConsumed);
    drop(queue);

    let queue = Queue::open("workspace".into(), dir.path())?;
    assert!(queue.full_settings(None)?.active.is_some());
    assert_eq!(queue.register(request())?, id);
    assert_eq!(queue.authorize_full(request())?, FullAuthorization::AlreadyConsumed);
    let store = legacy_read(&queue)?;
    assert_eq!(store.records.len(), 1);
    let events = &store.records[0].history;
    assert_eq!(events.iter().filter(|entry| matches!(entry.event, AuditEvent::Granted { .. })).count(), 1);
    assert_eq!(events.iter().filter(|entry| matches!(entry.event, AuditEvent::Consumed)).count(), 1);
    assert_eq!(queue.full_settings(None)?.audit[0].approval_id, id);
    Ok(())
}

#[test]
fn deferred_requests_wait_for_a_person_and_never_return_a_decided_record() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    queue.set_full_mode(ENABLE_FULL, "desktop", vec![], vec![])?;
    // The same operation was already granted by full mode and consumed.
    let earlier = queue.register(request())?;
    assert_eq!(queue.authorize_full(request())?, FullAuthorization::Granted);

    let first = queue.register_deferred(request(), "digest".into())?;
    assert_ne!(first, earlier);
    let state = |queue: &Queue, id: &str| queue.lookup(id).unwrap().unwrap().0;
    assert_eq!(state(&queue, &first).state, ApprovalState::Pending);
    assert_eq!(state(&queue, &first).unattended, ApprovalUnattended::NeverUnattended);
    assert_eq!(queue.binding(&first)?.as_deref(), Some("digest"));

    // Enabling the mode again and loading the saved queue leave it to a person.
    queue.set_full_mode(ENABLE_FULL, "desktop", vec![], vec![])?;
    drop(queue);
    let queue = Queue::open("workspace".into(), dir.path())?;
    assert_eq!(state(&queue, &first).state, ApprovalState::Pending);

    let owner = request().owner;
    queue.decide(&first, ApprovalDecision::Grant { scope: ApprovalGrantScope::Once }, "desktop", None)?;
    assert!(!queue.withdraw_pending(&first, &owner, "too late")?);
    let second = queue.register_deferred(request(), "digest".into())?;
    assert_ne!(second, first);
    assert!(queue.consume_once(&first, &owner, &request().action)?);
    assert!(!queue.consume_once(&first, &owner, &request().action)?);
    assert!(queue.withdraw_pending(&second, &owner, "superseded")?);
    assert_ne!(queue.register_deferred(request(), "digest".into())?, second);
    Ok(())
}

#[test]
fn earlier_leases_with_duplicate_full_grants_cannot_run_twice() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    queue.set_full_mode(ENABLE_FULL, "desktop", vec![], vec![])?;
    let first = queue.register(request())?;
    let replay = "legacy-duplicate";
    queue.with_store(now, |store, at| {
        let mut next = Changes::default();
        let mut duplicate = queue.new_record(replay.into(), request(), at);
        duplicate.grant_full(at, store.active_mode(at).unwrap());
        duplicate.consume(at);
        next.added.push(duplicate);
        queue.commit(store, next, [])
    })?;
    drop(queue);

    let queue = Queue::open("workspace".into(), dir.path())?;
    let request = request();
    assert!(!queue.consume_once(&first, &request.owner, &request.action)?);
    assert!(!queue.consume_once(replay, &request.owner, &request.action)?);
    assert_eq!(queue.authorize_full(request)?, FullAuthorization::AlreadyConsumed);
    Ok(())
}

#[test]
fn concurrent_registration_deduplicates_and_notifies_once() -> Result<()> {
    let dir = TestDir::new();
    let hub = hub(dir.path());
    let (pending, mut updates) = hub.pending_approvals()?;
    assert!(pending.is_empty());
    let barrier = Barrier::new(8);

    let ids = thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|i| {
                let (hub, barrier) = (&hub, &barrier);
                scope.spawn(move || {
                    let mut registration = request();
                    if i % 2 == 0 {
                        registration.action.args = serde_json::from_str(
                            r#"{ "path": "chapter.md", "secret": "fixture-secret" }"#,
                        )?;
                    }
                    barrier.wait();
                    hub.register_approval(registration)
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Result<Vec<_>>>()
    })?;

    let first = updates.try_recv()?;
    assert!(first.approval_id.starts_with("apr_"));
    assert!(ids.iter().all(|id| *id == first.approval_id));
    assert_eq!(first.action.args["secret"], "[redacted]");
    assert!(!serde_json::to_string(&first)?.contains("fixture-secret"));
    assert!(matches!(
        updates.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    assert_eq!(hub.pending_approvals()?.0, [first]);

    let mut changed = request();
    changed.action.scope["before"] = json!("new-hash");
    assert_ne!(hub.register_approval(changed)?, ids[0]);
    let mut changed = request();
    changed.owner.job = "job-2".into();
    assert_ne!(hub.register_approval(changed)?, ids[0]);
    let saved: LegacyStore = serde_json::from_slice(&fs::read(dir.path().join(FILE))?)?;
    assert_eq!(saved.records[0].history.len(), ids.len());
    assert!(matches!(
        saved.records[0].history[0].event,
        AuditEvent::Registered
    ));
    assert!(
        saved.records[0].history[1..]
            .iter()
            .all(|entry| matches!(entry.event, AuditEvent::Deduplicated))
    );
    Ok(())
}

#[test]
fn only_one_matching_retry_consumes_a_once_grant() -> Result<()> {
    let dir = TestDir::new();
    let hub = hub(dir.path());
    let registration = request();
    let owner = registration.owner.clone();
    let action = registration.action.clone();
    let id = hub.register_approval(registration)?;
    assert!(!hub.consume_once_approval(&id, &owner, &action)?);
    hub.decide_approval(&id, GRANT_ONCE, "desktop", None)?;
    let mut different = action.clone();
    different.args["path"] = json!("another.md");
    assert!(!hub.consume_once_approval(&id, &owner, &different)?);
    let mut other = owner.clone();
    other.requester = "different-worker".into();
    assert!(!hub.consume_once_approval(&id, &other, &action)?);

    let barrier = Barrier::new(8);
    let successes = thread::scope(|scope| {
        let jobs: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    hub.consume_once_approval(&id, &owner, &action)
                })
            })
            .collect();
        jobs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Result<Vec<_>>>()
    })?;
    assert_eq!(
        successes.into_iter().filter(|consumed| *consumed).count(),
        1
    );
    assert!(
        hub.decide_approval(&id, ApprovalDecision::Withdraw, "android", None)
            .is_err()
    );
    Ok(())
}

#[test]
fn expiry_and_consumption_are_serialized_at_the_deadline() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let request = request();
    let (owner, action, deadline) = (
        request.owner.clone(),
        request.action.clone(),
        request.expires_at,
    );
    let id = queue.register(request)?;
    queue.decide(&id, GRANT_ONCE, "desktop", None)?;
    let (_, mut updates) = queue.pending()?;

    // Pause a successful claim under the queue lock while expiry tries to acquire it.
    let (locked, lock_acquired) = mpsc::sync_channel(0);
    let (expiring, expiry_started) = mpsc::sync_channel(0);
    thread::scope(|scope| -> Result<()> {
        let consume = scope.spawn(|| {
            queue.consume_once_at(&id, &owner, &action, move || {
                locked.send(()).unwrap();
                expiry_started.recv().unwrap();
                deadline - 1
            })
        });
        lock_acquired.recv()?;
        let expire = scope.spawn(|| {
            expiring.send(()).unwrap();
            queue.expire_at(|| deadline)
        });
        assert!(consume.join().unwrap()?);
        expire.join().unwrap()
    })?;
    let consumed = updates.try_recv()?;
    assert_eq!(consumed.state, ApprovalState::Granted);
    assert_eq!(consumed.consumed_at, Some(deadline - 1));
    assert!(matches!(
        updates.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));

    // At the deadline, either racing call can expire the request, and neither can claim it.
    let mut registration = self::request();
    registration.expires_at = deadline;
    let id = queue.register(registration)?;
    queue.decide(&id, GRANT_ONCE, "desktop", None)?;
    let (_, mut updates) = queue.pending()?;
    let barrier = Barrier::new(2);
    thread::scope(|scope| -> Result<()> {
        let consume = scope.spawn(|| {
            barrier.wait();
            queue.consume_once_at(&id, &owner, &action, || deadline)
        });
        barrier.wait();
        queue.expire_at(|| deadline)?;
        assert!(!consume.join().unwrap()?);
        Ok(())
    })?;
    let expired = updates.try_recv()?;
    assert_eq!(expired.state, ApprovalState::Expired);
    assert_eq!(expired.consumed_at, None);
    assert!(matches!(
        updates.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    Ok(())
}

#[test]
fn restart_preserves_pending_decisions_and_consumption() -> Result<()> {
    let dir = TestDir::new();
    let first = hub(dir.path());
    let registration = request();
    let (owner, action) = (registration.owner.clone(), registration.action.clone());
    let used = first.register_approval(registration)?;
    first.decide_approval(&used, GRANT_ONCE, "device:desktop", Some("reviewed".into()))?;
    assert!(first.consume_once_approval(&used, &owner, &action)?);
    let pending = first.register_approval(request())?;
    drop(first);

    let restarted = hub(dir.path());
    let (snapshot, _) = restarted.pending_approvals()?;
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].approval_id, pending);
    assert_eq!(restarted.register_approval(request())?, pending);
    assert!(!restarted.consume_once_approval(&used, &owner, &action)?);
    assert!(
        restarted
            .decide_approval(&used, GRANT_ONCE, "device:android", None)
            .is_err()
    );

    let saved: LegacyStore = serde_json::from_slice(&fs::read(dir.path().join(FILE))?)?;
    let history = &saved.records[0].history;
    assert_eq!(history.len(), 3);
    assert!(matches!(
        history[1].event,
        AuditEvent::Granted {
            scope: ApprovalGrantScope::Once,
            full_mode_id: None,
        }
    ));
    assert_eq!(history[1].principal, "device:desktop");
    assert_eq!(history[1].reason.as_deref(), Some("reviewed"));
    assert!(matches!(history[2].event, AuditEvent::Consumed));
    Ok(())
}

#[test]
fn denied_withdrawn_and_expired_requests_cannot_be_granted_or_consumed() -> Result<()> {
    let dir = TestDir::new();
    let hub = hub(dir.path());
    let template = request();
    let (owner, action, deadline) = (
        template.owner.clone(),
        template.action.clone(),
        template.expires_at,
    );
    let denied = hub.register_approval(template)?;
    assert_eq!(
        hub.decide_approval(&denied, ApprovalDecision::Deny, "android", None)?
            .state,
        ApprovalState::Denied
    );
    let withdrawn = hub.register_approval(request())?;
    hub.decide_approval(&withdrawn, GRANT_ONCE, "desktop", None)?;
    let mut different_owner = owner.clone();
    different_owner.job = "another-job".into();
    assert!(
        hub.withdraw_own_approval(&withdrawn, &different_owner, None)
            .is_err()
    );
    assert_eq!(
        hub.withdraw_own_approval(&withdrawn, &owner, None)?.state,
        ApprovalState::Withdrawn
    );
    let expired = hub.register_approval(request())?;
    hub.approval_queue
        .get()
        .unwrap()
        .expire_at(|| deadline + 60_000)?;

    for id in [denied, withdrawn, expired] {
        assert!(
            hub.decide_approval(&id, GRANT_ONCE, "desktop", None)
                .is_err()
        );
        assert!(!hub.consume_once_approval(&id, &owner, &action)?);
    }
    assert!(hub.pending_approvals()?.0.is_empty());
    Ok(())
}

#[test]
fn scoped_and_time_limited_decisions_use_their_explicit_deadlines() -> Result<()> {
    let dir = TestDir::new();
    let queue = Queue::open("workspace".into(), dir.path())?;
    let deadline = now() + 120_000;
    for scope in [
        ApprovalGrantScope::Scoped {
            expires_at: deadline,
        },
        ApprovalGrantScope::TimeLimited {
            expires_at: deadline,
        },
    ] {
        let registration = request();
        let (owner, action) = (registration.owner.clone(), registration.action.clone());
        let id = queue.register(registration)?;
        assert_eq!(
            queue
                .decide(&id, ApprovalDecision::Grant { scope }, "android", None)?
                .grant_scope,
            Some(scope)
        );
        assert!(!queue.consume_once(&id, &owner, &action)?);
    }
    let (_, mut updates) = queue.pending()?;
    queue.expire_at(|| deadline - 1)?;
    assert!(matches!(
        updates.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));
    queue.expire_at(|| deadline)?;
    for _ in 0..2 {
        assert_eq!(updates.try_recv()?.state, ApprovalState::Expired);
    }
    Ok(())
}
