//! Durable per-job input delivery. Reserve before crossing the bridge. A lost
//! reply is reconciled by request ID, never by position in the event stream.
use super::*;
use toryo_core::{AgentInputStatus, InputDelivery, WorkerOutcomeKind};

pub(crate) fn init(tx: &Transaction<'_>) -> Result<()> {
    // Keep worker_messages and its sent bit usable by the previous Dev server.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS worker_inputs (
             job_id TEXT NOT NULL REFERENCES worker_jobs(id),
             request_id TEXT NOT NULL,
             kind TEXT NOT NULL,
             message_id INTEGER UNIQUE REFERENCES worker_messages(id),
             input_id INTEGER,
             state TEXT NOT NULL,
             reason TEXT,
             PRIMARY KEY (job_id, request_id),
             UNIQUE (job_id, input_id)
         );",
    )?;
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct Input {
    #[serde(skip_serializing_if = "Option::is_none")]
    message_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_id: Option<i64>,
    kind: String,
    pub(crate) state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

pub(super) fn list(conn: &Connection, job: &str) -> Result<Vec<Input>> {
    let mut stmt = conn.prepare_cached(
        "SELECT message_id, request_id, input_id, kind, state, reason
         FROM worker_inputs WHERE job_id = ?1
         UNION ALL
         SELECT m.id, NULL, NULL, 'instruction',
                CASE WHEN m.sent THEN 'acknowledged' WHEN j.outcome IS NULL THEN 'queued'
                     ELSE 'undelivered' END, NULL
         FROM worker_messages m JOIN worker_jobs j ON j.id = m.job_id
         WHERE m.job_id = ?1 AND NOT EXISTS (SELECT 1 FROM worker_inputs WHERE message_id = m.id)
         ORDER BY message_id, request_id",
    )?;
    let rows = stmt.query_map([job], |row| {
        Ok(Input {
            message_id: row.get(0)?,
            request_id: row.get(1)?,
            input_id: row.get(2)?,
            kind: row.get(3)?,
            state: row.get(4)?,
            reason: row.get(5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// A terminal result seals the inbox before the integration/publication decision.
// A correction racing that checkpoint either participates here or is rejected
// explicitly by message_worker.
pub(super) fn unresolved(conn: &Connection, job: &str) -> Result<Option<&'static str>> {
    let inputs = list(conn, job)?;
    if inputs
        .iter()
        .any(|i| matches!(i.state.as_str(), "queued" | "undelivered"))
    {
        return Ok(Some("undelivered"));
    }
    Ok(inputs.iter().any(|i| i.state != "applied").then_some("stale"))
}

impl Store {
    pub(crate) fn message_worker(&self, thread: &str, job: &str, text: &str) -> Result<Input> {
        self.write(|tx| {
            let origin = live_origin(tx, thread)?;
            let existing: Option<i64> = tx.query_row(
                "SELECT m.id FROM worker_messages m JOIN worker_jobs j ON j.id = m.job_id
                 WHERE j.thread_id = ?1 AND m.job_id = ?2 AND m.origin = ?3 AND m.text = ?4",
                params![thread, job, origin, text], |row| row.get(0),
            ).optional()?;
            let id = match existing {
                Some(id) => id,
                None => tx.query_row(
                    "INSERT INTO worker_messages(job_id, origin, text)
                     SELECT id, ?3, ?4 FROM worker_jobs j WHERE thread_id = ?1 AND id = ?2
                       AND outcome IS NULL AND NOT cancelled
                       AND json_extract(remote, '$.reported_outcome') IS NULL
                       AND json_extract(remote, '$.integration') IS NULL
                       AND json_extract(remote, '$.publication_report') IS NULL
                       AND json_extract(remote, '$.dependency_state') IS NOT 'dependency_held'
                       AND NOT EXISTS (SELECT 1 FROM worker_job_drafts d
                                       WHERE d.job_id = j.id AND d.start_origin IS NULL)
                     RETURNING id",
                    params![thread, job, origin, text], |row| row.get(0),
                ).optional()?.context("Input undelivered. This job is no longer accepting instructions in this thread. Check job_status before taking further action.")?,
            };
            list(tx, job)?.into_iter().find(|i| i.message_id == Some(id)).context("Missing worker input")
        })
    }

    pub(crate) fn next_worker_message(&self, id: &str) -> Result<Option<(i64, String)>> {
        self.read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id, text FROM worker_messages WHERE job_id = ?1 AND sent = 0 ORDER BY id LIMIT 1",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?)
        })
    }

    pub(crate) fn reserve_input(
        &self,
        job: &str,
        request: &str,
        kind: &str,
        message: Option<i64>,
    ) -> Result<bool> {
        self.write(|tx| {
            let reserved = tx.execute(
                "INSERT INTO worker_inputs(job_id, request_id, kind, message_id, state)
                 SELECT id, ?2, ?3, ?4, 'unconfirmed' FROM worker_jobs
                 WHERE id = ?1 AND outcome IS NULL AND NOT cancelled
                   AND json_extract(remote, '$.reported_outcome') IS NULL
                 ON CONFLICT(job_id, request_id) DO NOTHING",
                params![job, request, kind, message],
            )?;
            if reserved == 0 {
                return Ok(false);
            }
            if let Some(id) = message {
                ensure!(
                    tx.execute(
                        "UPDATE worker_messages SET sent = 1 WHERE id = ?1 AND job_id = ?2 AND sent = 0",
                        params![id, job],
                    )? == 1,
                    "Worker message is no longer queued"
                );
            }
            Ok(true)
        })
    }

    pub(crate) fn input_reply(
        &self,
        job: &str,
        request: &str,
        input: Option<u64>,
        rejection: Option<&str>,
    ) -> Result<()> {
        let input = input.map(i64::try_from).transpose()?;
        self.write(|tx| {
            tx.execute(
                "UPDATE worker_inputs SET input_id = ?3, state = ?4, reason = ?5
                 WHERE job_id = ?1 AND request_id = ?2 AND state = 'unconfirmed'",
                params![
                    job,
                    request,
                    input,
                    if rejection.is_some() {
                        "undelivered"
                    } else {
                        "acknowledged"
                    },
                    rejection
                ],
            )?;
            Ok(())
        })
    }

    pub(crate) fn reconcile_inputs(&self, job: &str, snapshot: &Value) -> Result<()> {
        let receipts = snapshot["input_receipts"].as_object();
        let deliveries = snapshot["inputs"].as_object();
        if receipts.is_none() && deliveries.is_none() && snapshot["job"]["state"] != "Running" {
            return Ok(());
        }
        self.write(|tx| {
            // Older hosts can still confirm delivery for a known numeric ID.
            for (id, item) in deliveries.into_iter().flatten() {
                if !receipts.is_some_and(|items| items.contains_key(id)) {
                    update(tx, job, id.parse()?, None, &serde_json::from_value(item.clone())?, None)?;
                }
            }
            for (id, item) in receipts.into_iter().flatten() {
                let receipt: AgentInputStatus = serde_json::from_value(item.clone())?;
                update(tx, job, id.parse()?, Some(&receipt.request.0), &receipt.delivery, receipt.outcome)?;
            }
            // A lost approval with no receipt can otherwise leave the worker
            // waiting indefinitely behind a card that was already decided.
            if snapshot["job"]["state"] == "Running" {
                tx.execute(
                    "INSERT INTO external_events(thread_id, event_key, text, worker)
                     SELECT j.thread_id, char(0) || 'worker:unconfirmed:' || j.id || ':' || i.request_id,
                            json_object('type','worker_event','job_id',j.id,'status','input_unconfirmed',
                                'request_id',i.request_id,'text','Input receipt missing. Check job_status before taking action. Do not resend automatically.'), 1
                     FROM worker_inputs i JOIN worker_jobs j ON j.id = i.job_id
                     WHERE i.job_id = ?1 AND i.state = 'unconfirmed' AND j.outcome IS NULL AND NOT j.cancelled
                     ON CONFLICT(thread_id, event_key) DO NOTHING",
                    [job],
                )?;
            }
            Ok(())
        })
    }

    pub(crate) fn input_delivery(&self, job: &str, id: u64, delivery: &InputDelivery) -> Result<()> {
        self.write(|tx| update(tx, job, id, None, delivery, None))
    }

    pub(crate) fn unresolved_inputs(&self, job: &str) -> Result<Option<&'static str>> {
        self.read(|conn| unresolved(conn, job))
    }
}

// Progress and status snapshots can race, including across a restart. An old
// acceptance must never downgrade a delivery or re-open a settled instruction.
fn update(
    tx: &Transaction<'_>,
    job: &str,
    id: u64,
    request: Option<&str>,
    delivery: &InputDelivery,
    outcome: Option<WorkerOutcomeKind>,
) -> Result<()> {
    let id = i64::try_from(id)?;
    let (state, reason) = match delivery {
        InputDelivery::Accepted => ("acknowledged", None),
        InputDelivery::Undelivered { reason } => ("undelivered", Some(reason.as_str())),
        InputDelivery::Delivered => match outcome {
            Some(WorkerOutcomeKind::Succeeded | WorkerOutcomeKind::NoChange) => ("applied", None),
            Some(WorkerOutcomeKind::Failed) => ("failed", None),
            Some(WorkerOutcomeKind::Cancelled) => ("cancelled", None),
            _ => ("delivered", None),
        },
    };
    tx.execute(
        "UPDATE worker_inputs SET input_id = ?2, reason = ?5,
            state = CASE WHEN ?4 = 'delivered' AND kind != 'instruction' THEN 'applied' ELSE ?4 END
         WHERE job_id = ?1 AND (input_id = ?2 OR (input_id IS NULL AND request_id = ?3))
           AND (?3 IS NULL OR request_id = ?3)
           AND (state = 'unconfirmed' OR (state = 'acknowledged' AND (input_id IS NULL OR ?4 != 'acknowledged'))
                OR (state = 'delivered' AND ?4 NOT IN ('acknowledged','delivered')))",
        params![job, id, request, state, reason],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_server_protocol::{FollowupChange, PermissionMode};

    fn status(db: &Store, thread: &str, job: &str) -> Result<Value> {
        Ok(serde_json::to_value(db.worker_status(thread, Some(job))?)?[0].clone())
    }

    fn approve_card(job: &str) -> EventBody {
        EventBody::WorkerPrompt {
            job_id: job.into(),
            prompt_id: format!("{job}-prompt-2"),
            kind: PromptKind::Approval,
            text: "Run check?".into(),
            approval_choices: None,
        }
    }

    #[test]
    fn approvals_corrections_and_stop_are_job_scoped_across_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("jobs.db");
        let db = Store::open(&path)?;
        let thread = db.create_with_permission("Jobs", PermissionMode::Confirm)?.id;
        db.admit(&thread, "go", "two jobs")?;
        let (a, _) = db.delegate(&thread, "project", &json!({"instruction":"A"}), 2)?;
        let (b, _) = db.delegate(&thread, "project", &json!({"instruction":"B"}), 2)?;
        let (child, _) = db.delegate(&thread, "project", &json!({"instruction":"C","after":[b]}), 2)?;
        let jobs = db.active_workers()?;
        assert_eq!(jobs.len(), 2);
        for job in &jobs {
            db.checkpoint_worker(job, Some(r#"{"started":true}"#), &[approve_card(&job.id)])?;
        }
        let card = format!("{b}-prompt-2");
        assert!(matches!(db.approve(&thread, &card, true)?, Action::Accepted(_)));
        assert_eq!(db.approve(&thread, &card, false)?, Action::Conflict);
        assert_eq!(status(&db, &thread, &a)?["status"], "approval");
        assert_eq!(status(&db, &thread, &b)?["status"], "running");
        let id = db.message_worker(&thread, &b, "correct B")?.message_id.unwrap();
        assert_eq!(db.message_worker(&thread, &b, "correct B")?.message_id, Some(id));
        assert!(db.next_worker_message(&a)?.is_none());
        assert!(db.reserve_input(&b, "fix", "instruction", Some(id))?);
        db.input_reply(&b, "fix", Some(4), None)?;
        let second = db
            .message_worker(&thread, &b, "another correction")?
            .message_id
            .unwrap();
        assert!(db.reserve_input(&b, "fix2", "instruction", Some(second))?);
        drop(db);
        let db = Store::open(&path)?;
        assert!(!db.reserve_input(&b, "fix2", "instruction", Some(second))?);
        assert!(db.next_worker_message(&b)?.is_none());
        let before = status(&db, &thread, &b)?;
        assert_eq!(before["inputs"][0]["state"], "acknowledged");
        assert_eq!(before["inputs"][1]["state"], "unconfirmed");
        let receipts = json!({"input_receipts":{
            "4":{"request":"fix","delivery":{"state":"delivered"},"outcome":"succeeded"},
            "5":{"request":"fix2","delivery":{"state":"delivered"}}
        }});
        db.reconcile_inputs(&a, &receipts)?;
        assert_eq!(status(&db, &thread, &b)?, before);
        for _ in 0..2 {
            db.reconcile_inputs(&b, &receipts)?;
            db.input_delivery(&b, 4, &InputDelivery::Accepted)?;
        }
        let after = status(&db, &thread, &b)?;
        assert_eq!(after["inputs"][0]["state"], "applied");
        assert_eq!(after["inputs"][1]["state"], "delivered");
        assert_eq!(after["inputs"][1]["input_id"], 5);
        db.cancel_worker(&thread, &b)?;
        db.cancel_worker(&thread, &b)?;
        assert!(db.message_worker(&thread, &b, "late").is_err());
        let job = jobs.iter().find(|j| j.id == b).unwrap();
        db.checkpoint_worker(job, Some(r#"{"reported_outcome":"succeeded"}"#), &[])?;
        assert!(db.finish_worker(job, "completed", "late success", None, None, None)?);
        assert!(!db.finish_worker(job, "completed", "duplicate", None, None, None)?);
        assert_eq!(status(&db, &thread, &b)?["status"], "cancelled");
        assert_eq!(status(&db, &thread, &child)?["status"], "dependency_held");
        let waiting = status(&db, &thread, &a)?;
        assert_eq!(waiting["status"], "approval");
        assert_eq!(waiting["prompts"][0]["prompt_id"], format!("{a}-prompt-2"));
        assert!(!db.worker_cancelled(&a)?);
        assert_eq!(db.active_workers()?.len(), 1);
        Ok(())
    }

    #[test]
    fn uncertain_approval_notifies_once_and_reconciles_only_its_own_receipt() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let thread = db.create("Waiting")?.id;
        db.admit(&thread, "go", "start")?;
        let (job, _) = db.delegate(&thread, "p", &json!({"instruction":"Check"}), 1)?;
        assert!(db.reserve_input(&job, "card", "approval", None)?);
        for snapshot in [
            json!({"job":{"state":"Running"}}),
            json!({"job":{"state":"Running"}, "inputs":{"1":{"state":"delivered"}}}),
        ] {
            db.reconcile_inputs(&job, &snapshot)?;
            assert!(!db.reserve_input(&job, "card", "approval", None)?);
        }
        db.read(|conn| {
            let notices = conn.query_row(
                "SELECT count(*) FROM external_events WHERE json_extract(text,'$.status') = 'input_unconfirmed'",
                [], |row| row.get::<_, i64>(0),
            )?;
            assert_eq!(notices, 1);
            Ok(())
        })?;
        assert_eq!(status(&db, &thread, &job)?["inputs"][0]["state"], "unconfirmed");
        db.reconcile_inputs(&job, &json!({"input_receipts":{
            "2":{"request":"card","delivery":{"state":"delivered"}}
        }}))?;
        assert_eq!(status(&db, &thread, &job)?["inputs"][0]["state"], "applied");
        Ok(())
    }

    #[test]
    fn old_sent_rows_are_not_replayed_or_counted_as_applied() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.db");
        let db = Store::open(&path)?;
        let thread = db.create("Old")?.id;
        db.admit(&thread, "start", "work")?;
        let (job, _) = db.delegate(&thread, "project", &json!({"instruction":"task"}), 1)?;
        db.write(|tx| {
            tx.execute_batch("DROP TABLE worker_inputs;")?;
            tx.execute(
                "INSERT INTO worker_messages(job_id, origin, text, sent)
                        VALUES (?1,1,'old sent',1),(?1,1,'old queued',0)",
                [&job],
            )?;
            Ok(())
        })?;
        drop(db);
        for _ in 0..2 {
            let db = Store::open(&path)?;
            let inputs = status(&db, &thread, &job)?;
            assert_eq!(inputs["inputs"][0]["state"], "acknowledged");
            assert_eq!(inputs["inputs"][1]["state"], "queued");
            assert_eq!(db.next_worker_message(&job)?.unwrap().1, "old queued");
            db.read(|conn| {
                assert_eq!(
                    conn.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?,
                    crate::store::SCHEMA_VERSION
                );
                assert_eq!(
                    conn.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))?,
                    "ok"
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn terminal_input_evidence_gates_dependents_todos_and_notifications() -> Result<()> {
        for (state, expected) in [
            ("queued", "undelivered"),
            ("undelivered", "undelivered"),
            ("delivered", "stale"),
            ("acknowledged", "stale"),
            ("applied", "completed"),
        ] {
            let db = Store::open(std::path::Path::new(":memory:"))?;
            let thread = db.create("Race")?.id;
            db.admit(&thread, "go", "start")?;
            let todo = db.todo_add(&thread, "Check correction")?;
            let (id, _) = db.delegate(&thread, "p", &json!({"instruction":"A","closes":[todo]}), 1)?;
            let (child, _) = db.delegate(&thread, "p", &json!({"instruction":"B","after":[id]}), 1)?;
            let job = db.active_workers()?.pop().unwrap();
            let msg = db.message_worker(&thread, &id, "fix")?.message_id;
            if state != "queued" {
                assert!(db.reserve_input(&id, "key", "instruction", msg)?);
                db.input_reply(&id, "key", Some(9), None)?;
                match state {
                    "undelivered" => db.input_delivery(
                        &id,
                        9,
                        &InputDelivery::Undelivered {
                            reason: "closed".into(),
                        },
                    )?,
                    "delivered" => db.input_delivery(&id, 9, &InputDelivery::Delivered)?,
                    "applied" => db.reconcile_inputs(
                        &id,
                        &json!({"input_receipts":{
                            "9":{"request":"key","delivery":{"state":"delivered"},"outcome":"no_change"}
                        }}),
                    )?,
                    _ => {}
                }
            }
            db.checkpoint_worker(&job, Some(r#"{"reported_outcome":"no_change"}"#), &[])?;
            assert!(db.message_worker(&thread, &id, "too late").is_err());
            assert!(db.finish_worker(&job, "completed", "first report", None, None, None)?);
            assert!(!db.finish_worker(&job, "completed", "duplicate", None, None, None)?);
            let completed = expected == "completed";
            assert_eq!(status(&db, &thread, &id)?["status"], expected);
            assert_eq!(
                status(&db, &thread, &child)?["status"],
                if completed { "queued" } else { "dependency_held" }
            );
            assert_eq!(db.todo_list(&thread, false)?.is_empty(), completed);
            db.read(|conn| {
                let (count, notice): (i64, String) = conn.query_row(
                    "SELECT count(*), text FROM external_events WHERE json_extract(text,'$.job_id') = ?1",
                    [&id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                assert_eq!(count, 1);
                let notice: Value = serde_json::from_str(&notice)?;
                assert_eq!(notice["status"], expected);
                assert_eq!(
                    notice["inputs"][0]["state"],
                    if state == "queued" { "undelivered" } else { state }
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn correction_while_desk_reports_becomes_one_user_turn_before_next_notice() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("busy.db");
        let db = Store::open(&path)?;
        let thread = db.create("Busy")?.id;
        db.admit(&thread, "start", "delegate")?;
        for i in 1..=2 {
            db.delegate(&thread, "p", &json!({"instruction":format!("job {i}")}), 2)?;
        }
        let done = EventBody::TurnFinished {
            outcome: "completed".into(),
        };
        db.checkpoint(
            &db.active_turn(&thread)?.unwrap(),
            None,
            None,
            std::slice::from_ref(&done),
        )?;
        for job in db.active_workers()? {
            db.checkpoint_worker(&job, Some(r#"{"reported_outcome":"no_change"}"#), &[])?;
            db.finish_worker(&job, "completed", "report", None, None, None)?;
        }
        assert!(db.admit_external_events()?);
        let report = db.active_turn(&thread)?.unwrap();
        assert_eq!(report.source(), "worker_event");
        for _ in 0..2 {
            db.change_followup(
                &thread,
                report.cursor as u64,
                "correction",
                FollowupChange::Queue {
                    text: "correct the first job".into(),
                    attachment_ids: Vec::new(),
                },
            )?;
        }
        drop(db);
        let db = Store::open(&path)?;
        db.checkpoint(&report, None, None, std::slice::from_ref(&done))?;
        assert!(!db.admit_external_events()?);
        let correction = db.active_turn(&thread)?.unwrap();
        assert_eq!(correction.source(), "user");
        assert_eq!(correction.text, "correct the first job");
        let source: Value = serde_json::from_str(&report.text)?;
        assert_eq!(db.reporting_job(&correction)?.as_deref(), source["job_id"].as_str());
        db.checkpoint(&correction, None, None, &[done])?;
        assert!(db.admit_external_events()?);
        let second = db.active_turn(&thread)?.unwrap();
        assert_ne!(second.request_id, report.request_id);
        assert_eq!(second.source(), "worker_event");
        Ok(())
    }
}
