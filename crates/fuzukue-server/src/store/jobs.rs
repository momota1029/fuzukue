use super::{Action, Store, Turn, active, append, todos};
use anyhow::{Context, Result, ensure};
use fuzukue_server_protocol::{
    DocumentCreation, DocumentGeneration, DocumentLocator, EventBody, PromptKind, PublishedDocuments,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use toryo_core::AgentOutcome;

mod orchestration;

pub(super) const JOB_STATE: &str = "CASE
    WHEN job.outcome = 'failed' AND json_extract(job.remote, '$.reported_outcome') = 'succeeded'
         AND json_extract(job.remote, '$.integration.status') = 'integrated' THEN 'completed'
    WHEN job.outcome IS NOT NULL THEN job.outcome
    WHEN draft.job_id IS NOT NULL AND draft.start_origin IS NULL THEN 'draft'
    WHEN job.cancelled THEN 'cancelling'
    WHEN EXISTS (SELECT 1 FROM worker_prompts prompt WHERE prompt.job_id = job.id
                 AND NOT prompt.closed AND prompt.kind = 'approval') THEN 'approval'
    WHEN EXISTS (SELECT 1 FROM worker_prompts prompt WHERE prompt.job_id = job.id
                 AND NOT prompt.closed AND prompt.kind = 'question') THEN 'question'
    WHEN json_extract(job.remote, '$.dependency_state') IS NOT NULL THEN json_extract(job.remote, '$.dependency_state')
    WHEN json_extract(job.remote, '$.started') = 1 OR json_extract(job.remote, '$.overview.queued') = 0 THEN 'running'
    ELSE 'queued' END";

#[derive(Deserialize, Serialize)]
pub(crate) struct WorkerOutcome {
    pub kind: AgentOutcome,
    pub snapshot: Option<String>,
}

impl WorkerOutcome {
    fn label(&self) -> &'static str {
        match self.kind {
            AgentOutcome::Changed => "changed",
            AgentOutcome::NoChange => "no_change",
            AgentOutcome::Blocked => "blocked",
        }
    }
}

pub(crate) struct DocumentPublication<'a> {
    pub host: &'a str,
    pub intent: &'a DocumentGeneration,
    pub receipt: &'a PublishedDocuments,
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE external_events ADD COLUMN worker INTEGER NOT NULL DEFAULT 0;
         CREATE TABLE worker_jobs (
             id TEXT PRIMARY KEY,
             thread_id TEXT NOT NULL,
             origin INTEGER NOT NULL,
             workspace TEXT NOT NULL,
             spec TEXT NOT NULL,
             remote TEXT,
             outcome TEXT,
             cancelled INTEGER NOT NULL DEFAULT 0,
             UNIQUE (thread_id, origin, workspace, spec),
             FOREIGN KEY (thread_id, origin) REFERENCES turns(thread_id, cursor)
         );
         CREATE INDEX active_worker_jobs ON worker_jobs(thread_id) WHERE outcome IS NULL;
         CREATE TABLE worker_prompts (
             id TEXT PRIMARY KEY,
             job_id TEXT NOT NULL REFERENCES worker_jobs(id),
             kind TEXT NOT NULL,
             text TEXT NOT NULL,
             closed INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX open_worker_prompts ON worker_prompts(job_id) WHERE closed = 0;
         CREATE TABLE worker_messages (
             id INTEGER PRIMARY KEY,
             job_id TEXT NOT NULL REFERENCES worker_jobs(id),
             origin INTEGER NOT NULL,
             text TEXT NOT NULL,
             sent INTEGER NOT NULL DEFAULT 0,
             UNIQUE (job_id, origin, text)
         );
         PRAGMA user_version = 8;",
    )?;
    let interrupted = tx
        .prepare("SELECT thread_id, pending FROM turns WHERE finished = 0")?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (thread, pending) in interrupted {
        if let Some(prompt_id) = pending {
            append(tx, &thread, &EventBody::PromptClosed { prompt_id })?;
        }
        append(tx, &thread, &EventBody::Progress {
            text: "This turn was interrupted by the delegation upgrade. Check any existing Toryo job before retrying.".into(),
            worker_report: None,
        })?;
        append(
            tx,
            &thread,
            &EventBody::TurnFinished {
                outcome: "failed".into(),
            },
        )?;
    }
    tx.execute(
        "UPDATE turns SET finished = 1, pending = NULL WHERE finished = 0",
        [],
    )?;
    Ok(())
}

pub(crate) struct WorkerJob {
    pub id: String,
    pub thread_id: String,
    pub origin: i64,
    pub workspace: String,
    pub spec: String,
    pub remote: Option<String>,
    pub resolves_job: Option<String>,
}

impl WorkerJob {
    pub fn title(&self, instruction: &str) -> Option<String> {
        worker_title(instruction).map(|title| {
            if self.resolves_job.is_some() { format!("Resolve conflict: {title}") } else { title }
        })
    }
}

#[derive(Serialize)]
pub(crate) struct JobStatus {
    job_id: String,
    workspace: String,
    instruction: String,
    pub(crate) status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    cancellation_reason: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    after: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    blocked_by: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    overlap_warning: Option<String>,
    prompts: Vec<WorkerPrompt>,
    implementation: Option<String>,
    worker_tests: Option<String>,
    integration: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    handoff: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    followups: Option<Value>,
}

#[derive(Serialize)]
struct WorkerPrompt {
    prompt_id: String,
    kind: String,
    text: String,
}

pub(super) fn migrate_drafts(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS worker_job_drafts (
             job_id TEXT PRIMARY KEY REFERENCES worker_jobs(id),
             start_origin INTEGER
         );
         PRAGMA user_version = 15;",
    )?;
    Ok(())
}

pub(super) fn integration_view(encoded: &str) -> serde_json::Result<Value> {
    Ok(integration_summary(&serde_json::from_str(encoded)?))
}

fn integration_summary(state: &Value) -> Value {
    let mut summary = json!({
        "status": state["status"].as_str().filter(|status| !status.is_empty()).unwrap_or("pending"),
        "reason": state["reason"], "after": state["after"],
        "tests": state["tests"], "worker_tests": state["worker_tests"],
    });
    if state["status"] == "stopped" {
        if state["needs_rebase"] == true {
            summary["status"] = "needs_rebase".into();
        }
        if state["conflicting_paths"].as_array().is_some_and(|paths| !paths.is_empty()) {
            summary["conflicting_paths"] = state["conflicting_paths"].clone();
        }
    }
    if state["config"].is_object() {
        summary["target"] = state["config"]["checkout_branch"].as_str().unwrap_or("main").into();
        summary["staging_branch"] = state["config"]["branch"].clone();
    }
    summary
}

pub(super) fn migrate_integration_status(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "WITH receipts AS (
             SELECT thread_id, json_extract(body, '$.worker_report.job_id') AS job_id,
                    json_extract(body, '$.worker_report.event') AS receipt,
                    row_number() OVER (
                        PARTITION BY thread_id, json_extract(body, '$.worker_report.job_id')
                        ORDER BY cursor DESC
                    ) AS latest
             FROM events
             WHERE json_extract(body, '$.worker_report.kind') = 'integration'
               AND json_extract(body, '$.worker_report.event.outcome')
                   IN ('promoted', 'needs_user', 'conflict', 'tests_failed')
         )
         UPDATE worker_jobs AS job
         SET remote = json_object(
             'host', json_extract(link.body, '$.toryo_host'),
             'job', json_extract(link.body, '$.job_id'),
             'reported_outcome', 'succeeded',
             'integration', json_object(
                 'status', CASE json_extract(receipt, '$.outcome')
                     WHEN 'promoted' THEN 'integrated' ELSE 'stopped' END,
                 'reason', json_extract(receipt, '$.summary'),
                 'after', json_extract(receipt, '$.cursor')
             )
         )
         FROM receipts, events AS link
         WHERE job.id = receipts.job_id AND job.thread_id = receipts.thread_id AND latest = 1
           AND job.outcome IS NOT NULL AND job.remote IS NULL
           AND link.thread_id = job.thread_id AND json_extract(link.body, '$.type') = 'result_linked'
           AND json_extract(link.body, '$.result_id') = job.id;",
    )?;
    Ok(())
}

pub(super) fn migrate_conflict_resolution(tx: &Transaction<'_>) -> Result<()> {
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('worker_jobs') WHERE name = 'resolves_job')",
        [], |row| row.get::<_, bool>(0),
    )? {
        tx.execute_batch("ALTER TABLE worker_jobs ADD COLUMN resolves_job TEXT REFERENCES worker_jobs(id);")?;
    }
    tx.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS worker_conflict_resolution ON worker_jobs(resolves_job)
                      WHERE resolves_job IS NOT NULL;")?;
    Ok(())
}

pub(crate) fn worker_title(instruction: &str) -> Option<String> {
    instruction.trim().lines().next().map(|line| line.trim().to_owned())
}

impl Store {
    // A direct list reply bypasses the resident model. Preserve references such
    // as "the second one" without replaying titles, specs or the whole chat.
    pub(crate) fn previous_local_status(&self, turn: &Turn) -> Result<Option<Value>> {
        self.read(|conn| {
            let status: Option<String> = conn.query_row(
                "SELECT json_extract(work, '$.local_status') FROM turns
                 WHERE thread_id = ?1 AND cursor < ?2 AND finished
                 ORDER BY cursor DESC LIMIT 1",
                params![turn.thread_id, turn.cursor], |row| row.get(0),
            ).optional()?.flatten();
            Ok(status.map(|s| serde_json::from_str(&s)).transpose()?)
        })
    }

    pub(crate) fn dispatch_context(&self, thread: &str, defaults: &fuzukue_server_protocol::ChatDefaults) -> Result<Value> {
        self.read(|conn| {
            let mut stmt = conn.prepare_cached(&format!(
                "SELECT job.id, job.workspace, {JOB_STATE},
                        json_extract(job.spec, '$.closes'), json_extract(job.spec, '$.refs')
                 FROM worker_jobs job LEFT JOIN worker_job_drafts draft ON draft.job_id = job.id
                 WHERE job.thread_id = ?1 AND job.outcome IS NULL ORDER BY job.rowid"
            ))?;
            let mut rows = stmt.query([thread])?;
            let mut jobs = Vec::new();
            while let Some(row) = rows.next()? {
                let mut job = serde_json::json!({
                    "id":row.get::<_, String>(0)?, "workspace":row.get::<_, String>(1)?,
                    "state":row.get::<_, String>(2)?,
                });
                for (index, field) in [(3, "closes"), (4, "refs")] {
                    if let Some(ids) = row.get::<_, Option<String>>(index)? {
                        job[field] = serde_json::from_str(&ids)?;
                    }
                }
                jobs.push(job);
            }
            let occupied = jobs.iter().filter(|row| {
                !matches!(row["state"].as_str(), Some("waiting_dependency" | "dependency_held"))
            }).count() as u32;
            Ok(serde_json::json!({
                "thread_queue_free": defaults.max_active_jobs_per_thread.saturating_sub(occupied),
                "workspace_concurrency_limit": defaults.toryo_slots_per_workspace,
                "jobs": jobs,
            }))
        })
    }

    #[cfg(test)]
    pub(crate) fn delegate(
        &self,
        thread: &str,
        workspace: &str,
        spec: &Value,
        limit: u32,
    ) -> Result<(String, bool)> {
        self.delegate_with_start(thread, workspace, spec, limit, true, None)
    }

    #[cfg(test)]
    pub(crate) fn delegate_with_start(
        &self,
        thread: &str,
        workspace: &str,
        spec: &Value,
        limit: u32,
        start: bool,
        model: Option<String>,
    ) -> Result<(String, bool)> {
        let turn = self.active_turn(thread)?.context("No active desk turn")?;
        self.delegate_for_turn(&turn, workspace, spec, limit, start, model)
    }

    pub(crate) fn delegate_for_turn(
        &self,
        turn: &Turn,
        workspace: &str,
        spec: &Value,
        limit: u32,
        start: bool,
        model: Option<String>,
    ) -> Result<(String, bool)> {
        let thread = &turn.thread_id;
        self.write(|tx| {
            let origin = live_origin(tx, thread)?;
            ensure!(origin == turn.cursor, "The desk turn changed before the job could be queued");
            let encoded_spec = serde_json::to_string(spec)?;
            if let Some((id, is_draft)) = tx.query_row(
                "SELECT id, EXISTS(SELECT 1 FROM worker_job_drafts d WHERE d.job_id = worker_jobs.id) FROM worker_jobs WHERE thread_id = ?1 AND origin = ?2 AND workspace = ?3 AND spec = ?4",
                params![thread, origin, workspace, encoded_spec], |row| Ok((row.get(0)?, row.get::<_, bool>(1)?)),
            ).optional()? {
                ensure!(is_draft != start, "An identical job was already registered with a different start mode");
                return Ok((id, false));
            }
            orchestration::validate(tx, thread, spec)?;
            let count: u32 = tx.query_row(
                "SELECT count(*) FROM worker_jobs WHERE thread_id = ?1 AND outcome IS NULL
                 AND json_extract(remote, '$.dependency_state') IS NULL",
                [thread], |row| row.get(0),
            )?;
            let dependent = start && spec["after"].as_array().is_some_and(|ids| !ids.is_empty());
            ensure!(count < limit || dependent, "This thread has reached its limit of {limit} active jobs");
            todos::check_ready_to_close(tx, thread, spec)?;
            if start && turn.source() == "worker_event" {
                todos::check_continuation(tx, turn, spec)?;
            }
            let id: String = tx.query_row(
                "INSERT INTO worker_jobs(id, thread_id, origin, workspace, spec)
                 VALUES ('job-' || lower(hex(randomblob(16))), ?1, ?2, ?3, ?4) RETURNING id",
                params![thread, origin, workspace, encoded_spec], |row| row.get(0),
            )?;
            if start {
                orchestration::enqueue(tx, thread, &id, spec)?;
            } else {
                tx.execute("INSERT INTO worker_job_drafts(job_id) VALUES (?1)", [&id])?;
            }
            append(tx, thread, &EventBody::WorkerStatus {
                job_id: id.clone(), workspace: workspace.to_owned(), status: if start { "queued" } else { "draft" }.into(),
                title: spec["instruction"].as_str().and_then(worker_title),
                model,
            })?;
            Ok((id, true))
        })
    }

    pub(crate) fn worker_status(&self, thread: &str, id: Option<&str>) -> Result<Vec<JobStatus>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT job.id, workspace, json_extract(spec, '$.instruction'), {JOB_STATE},
                        coalesce(json_extract(remote, '$.integration'), json_extract(remote, '$.preflight')),
                        json_extract(remote, '$.reported_outcome'),
                        coalesce(json_extract(spec, '$.after'), '[]'),
                        coalesce(json_extract(remote, '$.blocked_by'), '[]'),
                        (SELECT json_extract(e.text, '$.text') FROM external_events e
                         WHERE e.thread_id = job.thread_id AND e.event_key = char(0) || 'worker:overlap_warning-' || job.id),
                        json_extract(remote, '$.cancellation_reason')
                 FROM worker_jobs job LEFT JOIN worker_job_drafts draft ON draft.job_id = job.id
                 WHERE job.thread_id = ?1 AND (?2 IS NULL OR job.id = ?2)
                 ORDER BY job.rowid DESC",
            ))?;
            let mut prompts = conn.prepare(
                "SELECT id, kind, text FROM worker_prompts WHERE job_id = ?1 AND closed = 0 ORDER BY rowid",
            )?;
            let rows = stmt.query_map(params![thread, id], |row| {
                Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?, row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?, row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?, row.get::<_, String>(7)?, row.get(8)?, row.get(9)?))
            })?;
            rows.map(|row| {
                let (job_id, workspace, instruction, status, integration, mut implementation, after, blocked, overlap_warning, cancellation_reason) = row?;
                let prompts = prompts.query_map([&job_id], |row| {
                    Ok(WorkerPrompt { prompt_id: row.get(0)?, kind: row.get(1)?, text: row.get(2)? })
                })?.collect::<rusqlite::Result<_>>()?;
                // A targeted lookup can recover the completion report even after
                // compaction. Do not repeat the entire history in list_jobs.
                let handoff = if id.is_some() {
                    let notice = conn.query_row(
                        "SELECT text FROM external_events WHERE thread_id = ?1 AND event_key = ?2 AND worker",
                        params![thread, format!("\0worker:{job_id}")], |row| row.get::<_, String>(0),
                    ).optional()?;
                    notice.as_deref().map(serde_json::from_str).transpose()?
                } else {
                    None
                };
                let followups = if id.is_some() {
                    conn.query_row(
                        "SELECT (SELECT count(*) FROM worker_messages WHERE job_id = job.id AND sent = 0),
                            coalesce(json_array_length(job.remote, '$.pending_instructions'), 0),
                            coalesce(json_array_length(job.remote, '$.undelivered_instructions'), 0)
                         FROM worker_jobs job WHERE job.id = ?1 AND job.outcome IS NULL
                            AND EXISTS(SELECT 1 FROM worker_messages WHERE job_id = job.id)",
                        [&job_id], |row| Ok(serde_json::json!({
                            "unsent": row.get::<_, i64>(0)?, "pending": row.get::<_, i64>(1)?,
                            "undelivered": row.get::<_, i64>(2)?,
                        })),
                    ).optional()?
                } else { None };
                let view = if let Some(encoded) = &integration {
                    let state: Value = serde_json::from_str(encoded)?;
                    let mut summary = integration_summary(&state);
                    if state["after"].is_u64() && implementation.as_deref() == Some("succeeded") {
                        implementation = Some("implemented".into());
                    }
                    if id.is_some() {
                        if !state["result"].is_null() {
                            summary["result"] = state["result"].clone();
                            summary["base"] = state["base"].clone();
                        }
                        if summary["status"] == "needs_rebase" {
                            summary["guidance"] = crate::jobs::REBASE.into();
                        } else if summary["status"] == "stopped" {
                            summary["guidance"] = crate::jobs::MANUAL.into();
                        }
                    }
                    Some(summary)
                } else if status == "completed" && id.is_some() {
                    legacy_result(conn, thread, &job_id)?.map(|legacy| {
                        implementation = Some("succeeded".into());
                        legacy["integration"].clone()
                    })
                } else {
                    None
                };
                let worker_tests = view.as_ref().and_then(|state| state["worker_tests"].as_str()).map(str::to_owned);
                Ok(JobStatus { job_id, workspace, instruction, status, cancellation_reason, prompts, handoff, followups,
                    after: serde_json::from_str(&after)?, blocked_by: serde_json::from_str(&blocked)?, overlap_warning,
                    implementation, worker_tests, integration: view,
                })
            }).collect()
        })
    }

    pub(crate) fn stopped_integration(&self, thread: &str, job: &str) -> Result<Option<String>> {
        self.read(|conn| Ok(conn.query_row(
            "SELECT remote FROM worker_jobs WHERE thread_id = ?1 AND id = ?2
             AND outcome IS NOT NULL AND json_extract(remote, '$.integration.status') = 'stopped'",
            params![thread, job], |row| row.get(0),
        ).optional()?))
    }

    pub(crate) fn reconcile_stopped_integration(
        &self, thread: &str, job: &str, previous: &str,
        event: &fuzukue_server_protocol::IntegrationEvent,
    ) -> Result<bool> {
        let cursor = i64::try_from(event.cursor)?;
        self.write(|tx| {
            let changed = tx.execute(
                "UPDATE worker_jobs SET remote = json_set(remote,
                    '$.integration.status', 'integrated', '$.integration.after', ?4,
                    '$.integration.reason', ?5)
                 WHERE thread_id = ?1 AND id = ?2 AND remote = ?3
                   AND json_extract(remote, '$.integration.status') = 'stopped'",
                params![thread, job, previous, cursor, event.summary],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            orchestration::refresh(tx, thread)?;
            append(tx, thread, &EventBody::Progress {
                text: event.summary.clone(),
                worker_report: Some(fuzukue_server_protocol::WorkerReport::Integration {
                    job_id: job.into(), event: event.clone(),
                }),
            })?;
            Ok(true)
        })
    }

    pub(crate) fn integrated_job_cursor(&self, thread: &str, job: &str) -> Result<Option<u64>> {
        self.read(|conn| {
            let cursor: Option<i64> = conn.query_row(
                "SELECT (SELECT max(cursor) FROM events WHERE thread_id = ?1)
                 FROM worker_jobs WHERE thread_id = ?1 AND id = ?2
                 AND json_extract(remote, '$.integration.status') = 'integrated'",
                params![thread, job], |row| row.get(0),
            ).optional()?;
            Ok(cursor.map(u64::try_from).transpose()?)
        })
    }

    pub(crate) fn queue_integration_retry(
        &self, thread: &str, job: &str, expected: Option<u64>,
    ) -> Result<Action> {
        self.queue_integration(thread, job, expected, None)
    }

    pub(crate) fn queue_integration(
        &self, thread: &str, job: &str, expected: Option<u64>, test: Option<&crate::settings::ProjectTest>,
    ) -> Result<Action> {
        self.write(|tx| Self::queue_integration_in(tx, thread, job, expected, test, None))
    }

    pub(crate) fn queue_integration_batch(&self, thread: &str, jobs: &[(String, u64)]) -> Result<Action> {
        self.write_batch(|tx| {
            if jobs.is_empty() {
                return Ok(Action::Conflict);
            }
            let mut cursor = None;
            let mut seen = std::collections::HashSet::new();
            for (id, after) in jobs {
                if !seen.insert(id) {
                    return Ok(Action::Conflict);
                }
                let Some(integrated) = tx.query_row(
                    "SELECT json_extract(remote, '$.integration.status') IS 'integrated'
                     FROM worker_jobs WHERE thread_id = ?1 AND id = ?2",
                    params![thread, id], |row| row.get::<_, bool>(0),
                ).optional()? else { return Ok(Action::Missing) };
                if integrated {
                    continue;
                }
                // One durable cursor identifies this selection across restarts.
                // Each job still uses its own stopped_at on Toryo.
                let batch = match cursor {
                    Some(cursor) => cursor,
                    None => append(tx, thread, &EventBody::Progress {
                        text: "Toryo integration retries queued.".into(), worker_report: None,
                    })?,
                };
                cursor = Some(batch);
                let result = Self::queue_integration_in(tx, thread, id, Some(*after), None, Some(batch))?;
                if !matches!(result, Action::Accepted(_)) {
                    return Ok(result);
                }
            }
            Ok(Action::Accepted(super::last_cursor(tx, thread)?.try_into()?))
        })
    }

    fn queue_integration_in(
        tx: &Transaction<'_>, thread: &str, job: &str, expected: Option<u64>,
        test: Option<&crate::settings::ProjectTest>, batch: Option<i64>,
    ) -> Result<Action> {
        let Some((remote, outcome)) = tx.query_row(
            "SELECT remote, outcome FROM worker_jobs WHERE thread_id = ?1 AND id = ?2",
            params![thread, job],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?)),
        ).optional()? else {
            return Ok(Action::Missing);
        };
        let mut remote: Value = match (remote, outcome.as_deref()) {
            (Some(encoded), Some(_)) => serde_json::from_str(&encoded)?,
            (None, Some("completed")) if expected.is_none() => {
                let Some(legacy) = legacy_result(tx, thread, job)? else { return Ok(Action::Conflict) };
                legacy
            }
            _ => return Ok(Action::Conflict),
        };
        // The model may resume a previously authorized integration, but a
        // stream of automatic results must not restart the same retry forever.
        // A new test, a user turn, live steering or a UI retry is independent.
        if let Some(previous) = remote["integration_retry_cursor"].as_i64()
            .filter(|_| expected.is_none() && test.is_none())
        {
            let automatic: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM turns WHERE thread_id = ?1 AND NOT finished
                    AND request_id LIKE 'worker:%') AND NOT EXISTS (
                    SELECT 1 FROM events WHERE thread_id = ?1 AND cursor > ?2
                    AND json_extract(body, '$.type') = 'user_message'
                    AND coalesce(json_extract(body, '$.steering.confirmed'), 1))",
                params![thread, previous], |row| row.get(0),
            )?;
            if automatic {
                return Ok(Action::Conflict);
            }
        }
        let integration = &mut remote["integration"];
        if batch.is_some() && integration["status"] != "stopped" {
            return Ok(Action::Conflict);
        }
        let Some(cursor) = integration["after"].as_u64() else { return Ok(Action::Conflict) };
        if expected.is_some_and(|expected| cursor != expected) {
            return Ok(Action::Conflict);
        }
        if cursor == 0 && matches!(integration["status"].as_str(), Some("not_started" | "stopped")) {
            ensure!(super::permission_mode(tx, thread)? != fuzukue_server_protocol::PermissionMode::Plan,
                "Starting integration requires a writable permission mode");
            if let Some(test) = test {
                ensure!(integration["config"]["test"].is_null(), "This job already has a configured test");
                integration["start_test"] = serde_json::to_value(test)?;
            }
        } else if integration["status"] != "stopped" || test.is_some() {
            return Ok(Action::Conflict);
        }
        integration["status"] = "pending".into();
        integration["reason"] = Value::Null;
        let cursor = match batch {
            Some(cursor) => cursor,
            None => append(tx, thread, &EventBody::Progress {
                text: "Toryo integration retry queued.".into(), worker_report: None,
            })?,
        };
        remote["integration_retry"] = true.into();
        remote["integration_retry_cursor"] = cursor.into();
        remote["integration_batch"] = batch.is_some().into();
        remote.as_object_mut().context("Invalid worker checkpoint")?.remove("batch_completed_todo_ids");
        if batch.is_some() {
            // The user already selected these stopped results. Keep the original
            // handoff available to job_status and replace only unsent notices.
            tx.execute(
                "UPDATE external_events SET delivered = 1 WHERE thread_id = ?1 AND worker AND delivered = 0
                 AND event_key = ?2",
                params![thread, format!("\0worker:preflight-{job}")],
            )?;
            let closed: Option<String> = tx.query_row(
                "UPDATE external_events SET delivered = 1 WHERE thread_id = ?1 AND worker AND delivered = 0
                 AND event_key = ?2 AND json_extract(text, '$.status') IN ('failed', 'integration_stopped')
                 AND json_extract(text, '$.worker_outcome') = 'succeeded'
                 AND json_extract(text, '$.followups') IS NULL
                 RETURNING json_extract(text, '$.completed_todo_ids')",
                params![thread, format!("\0worker:{job}")], |row| row.get(0),
            ).optional()?.flatten();
            if let Some(ids) = closed {
                remote["batch_completed_todo_ids"] = serde_json::from_str(&ids)?;
            }
        }
        tx.execute("UPDATE worker_jobs SET remote = ?2 WHERE id = ?1", params![job, remote.to_string()])?;
        Ok(Action::Accepted(cursor.try_into()?))
    }

    /// Pin the recovered workspace and test before sending the first enqueue.
    /// A reconnect must replay the same configuration for this receipt.
    pub(crate) fn checkpoint_integration_start(&self, job: &WorkerJob, saved: &Value) -> Result<bool> {
        self.write(|tx| Ok(tx.execute(
            "UPDATE worker_jobs SET remote = ?2 WHERE id = ?1 AND remote = ?3
             AND json_extract(remote, '$.integration_retry') = 1",
            params![job.id, saved.to_string(), job.remote],
        )? == 1))
    }

    pub(crate) fn finish_integration_retry(
        &self, job: &WorkerJob, checkpoint: &Value,
        event: Option<&fuzukue_server_protocol::IntegrationEvent>, resolve_conflict: bool,
    ) -> Result<()> {
        self.write(|tx| {
            let retry_cursor = checkpoint["integration_retry_cursor"].as_i64().context("Missing retry cursor")?;
            let changed = tx.execute(
                "UPDATE worker_jobs SET remote = ?2 WHERE id = ?1
                 AND json_extract(remote, '$.integration_retry') = 1
                 AND json_extract(remote, '$.integration_retry_cursor') = ?3",
                params![job.id, checkpoint.to_string(), retry_cursor],
            )?;
            if changed == 0 {
                return Ok(());
            }
            orchestration::refresh(tx, &job.thread_id)?;
            let status = checkpoint["integration"]["status"].as_str().context("Missing integration status")?;
            let reason = checkpoint["integration"]["reason"].as_str().context("Missing integration reason")?;
            let worker_report = event.map(|event| fuzukue_server_protocol::WorkerReport::Integration {
                job_id: job.id.clone(), event: event.clone(),
            });
            append(tx, &job.thread_id, &EventBody::Progress { text: reason.into(), worker_report })?;
            let resolving = resolve_conflict && queue_conflict_resolution(tx, job, &[])?;
            if checkpoint["integration_batch"] == true {
                return notify_integration_batch(tx, &job.thread_id, retry_cursor);
            }
            if resolving {
                return Ok(());
            }
            notify(
                tx, job, &format!("integration-retry-{retry_cursor}"), &format!("integration_{status}"),
                reason, None, &[], checkpoint["reported_outcome"].as_str(), None,
            )
        })
    }

    pub(crate) fn active_workers(&self) -> Result<Vec<WorkerJob>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT job.id, job.thread_id, coalesce(d.start_origin, job.origin), job.workspace, job.spec, job.remote, job.resolves_job
                 FROM worker_jobs job LEFT JOIN worker_job_drafts d ON d.job_id = job.id
                 JOIN turns turn ON turn.thread_id = job.thread_id AND turn.cursor = coalesce(d.start_origin, job.origin)
                 WHERE (job.outcome IS NULL OR json_extract(job.remote, '$.integration_retry') = 1)
                   AND (d.job_id IS NULL OR d.start_origin IS NOT NULL)
                   AND json_extract(job.remote, '$.dependency_state') IS NULL
                 ORDER BY job.remote IS NULL, job.rowid",
            )?;
            let rows = stmt.query_map([], |row| Ok(WorkerJob {
                id: row.get(0)?, thread_id: row.get(1)?, origin: row.get(2)?,
                workspace: row.get(3)?, spec: row.get(4)?, remote: row.get(5)?, resolves_job: row.get(6)?,
            }))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn conflict_source(&self, job: &WorkerJob) -> Result<Value> {
        self.read(|conn| {
            let remote: String = conn.query_row(
                "SELECT remote FROM worker_jobs WHERE id = ?1 AND thread_id = ?2",
                params![job.resolves_job, job.thread_id], |row| row.get(0),
            )?;
            Ok(serde_json::from_str(&remote)?)
        })
    }

    pub(crate) fn worker_origin(&self, job: &WorkerJob) -> Result<Turn> {
        self.read(|conn| {
            let sql = format!(
                "{} WHERE turns.thread_id = ?1 AND turns.cursor = ?2",
                super::SELECT_TURN
            );
            let value =
                conn.query_row(&sql, params![job.thread_id, job.origin], super::turn_row)?;
            super::decode_turn(value)
        })
    }

    pub(crate) fn draft_spec(&self, thread: &str, id: &str) -> Result<(String, String)> {
        self.read(|conn| {
            conn.query_row(
                "SELECT job.workspace, job.spec
                 FROM worker_jobs job JOIN worker_job_drafts draft ON draft.job_id = job.id
                 WHERE job.thread_id = ?1 AND job.id = ?2 AND job.outcome IS NULL
                   AND job.cancelled = 0 AND draft.start_origin IS NULL",
                params![thread, id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .context("No active draft with that ID in this thread")
        })
    }

    pub(crate) fn start_draft(&self, thread: &str, id: &str, origin: i64) -> Result<()> {
        self.write(|tx| {
            ensure!(live_origin(tx, thread)? == origin, "The desk turn changed before the draft could start");
            let (workspace, spec): (String, String) = tx.query_row(
                "SELECT workspace, spec FROM worker_jobs WHERE thread_id = ?1 AND id = ?2 AND outcome IS NULL AND cancelled = 0",
                params![thread, id], |row| Ok((row.get(0)?, row.get(1)?)),
            ).context("No active draft with that ID in this thread")?;
            ensure!(tx.execute("UPDATE worker_job_drafts SET start_origin = ?1 WHERE job_id = ?2 AND start_origin IS NULL", params![origin, id])? == 1, "Job is not a draft");
            let spec: Value = serde_json::from_str(&spec)?;
            orchestration::validate(tx, thread, &spec)?;
            todos::check_ready_to_close(tx, thread, &spec)?;
            orchestration::enqueue(tx, thread, id, &spec)?;
            append(tx, thread, &EventBody::WorkerStatus {
                job_id: id.to_owned(), workspace, status: "queued".into(),
                title: spec["instruction"].as_str().and_then(worker_title),
                model: None,
            })?;
            Ok(())
        })
    }

    pub(crate) fn cancel_worker(&self, thread: &str, id: &str) -> Result<()> {
        self.write(|tx| {
            live_origin(tx, thread)?;
            let draft = tx.execute("UPDATE worker_jobs SET cancelled = 1, outcome = 'cancelled' WHERE thread_id = ?1 AND id = ?2 AND outcome IS NULL AND EXISTS (SELECT 1 FROM worker_job_drafts d WHERE d.job_id = worker_jobs.id AND d.start_origin IS NULL)", params![thread, id])?;
            if draft != 0 {
                orchestration::refresh(tx, thread)?;
                let workspace: String = tx.query_row("SELECT workspace FROM worker_jobs WHERE id = ?1", [id], |row| row.get(0))?;
                append(tx, thread, &EventBody::WorkerStatus { job_id: id.to_owned(), workspace, status: "cancelled".into(), title: None, model: None })?;
                return Ok(());
            }
            let changed = tx.execute(
                "UPDATE worker_jobs SET cancelled = 1,
                    remote = CASE WHEN json_extract(remote, '$.dependency_state') IS NULL THEN remote END
                 WHERE thread_id = ?1 AND id = ?2 AND outcome IS NULL AND cancelled = 0",
                params![thread, id],
            )?;
            orchestration::refresh(tx, thread)?;
            if changed == 0 {
                ensure!(tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM worker_jobs WHERE thread_id = ?1 AND id = ?2 AND cancelled = 1)",
                    params![thread, id], |row| row.get::<_, bool>(0),
                )?, "No active job with that ID in this thread");
            }
            Ok(())
        })?;
        let _ = self.3.send(id.to_owned());
        Ok(())
    }

    pub(crate) fn worker_cancelled(&self, id: &str) -> Result<bool> {
        self.read(|conn| {
            Ok(conn.query_row(
                "SELECT cancelled FROM worker_jobs WHERE id = ?1",
                [id],
                |row| row.get(0),
            )?)
        })
    }

    pub(crate) fn subscribe_worker_controls(&self) -> tokio::sync::broadcast::Receiver<String> {
        self.3.subscribe()
    }

    pub(crate) fn message_worker(&self, thread: &str, id: &str, text: &str) -> Result<()> {
        self.write(|tx| {
            let origin = live_origin(tx, thread)?;
            ensure!(tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM worker_jobs WHERE thread_id = ?1 AND id = ?2 AND outcome IS NULL AND cancelled = 0
                    AND NOT coalesce(json_extract(remote, '$.input_closed'), 0)
                    AND json_extract(remote, '$.integration') IS NULL
                    AND json_extract(remote, '$.publication_report') IS NULL)",
                params![thread, id], |row| row.get::<_, bool>(0),
            )?, "No job accepting instructions with that ID in this thread");
            tx.execute(
                "INSERT INTO worker_messages(job_id, origin, text) VALUES (?1, ?2, ?3)
                 ON CONFLICT(job_id, origin, text) DO NOTHING",
                params![id, origin, text],
            )?;
            Ok(())
        })?;
        let _ = self.3.send(id.to_owned());
        Ok(())
    }

    pub(crate) fn next_worker_message(&self, id: &str) -> Result<Option<(i64, String)>> {
        self.read(|conn| Ok(conn.query_row(
            "SELECT id, text FROM worker_messages WHERE job_id = ?1 AND sent = 0 ORDER BY id LIMIT 1",
            [id], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?))
    }

    // Commit transport acceptance and the input ID together. A restart before
    // this transaction reuses the same request key, never a second instruction.
    pub(crate) fn worker_message_sent(&self, job: &WorkerJob, id: i64, remote: &str) -> Result<()> {
        self.write(|tx| {
            ensure!(tx.execute("UPDATE worker_messages SET sent = 1 WHERE id = ?1 AND job_id = ?2 AND sent = 0",
                params![id, job.id])? == 1, "Unexpected worker message receipt");
            ensure!(tx.execute("UPDATE worker_jobs SET remote = ?2 WHERE id = ?1 AND outcome IS NULL",
                params![job.id, remote])? == 1, "Worker job already finished");
            Ok(())
        })
    }

    pub(crate) fn checkpoint_worker(
        &self,
        job: &WorkerJob,
        remote: Option<&str>,
        events: &[EventBody],
    ) -> Result<()> {
        self.checkpoint_worker_at_permission(job, remote, events, None)?;
        Ok(())
    }

    pub(crate) fn checkpoint_worker_at_permission(
        &self,
        job: &WorkerJob,
        remote: Option<&str>,
        events: &[EventBody],
        generation: Option<i64>,
    ) -> Result<bool> {
        self.checkpoint_worker_inner(job, remote, events, generation, None)
    }

    pub(crate) fn checkpoint_preflight(&self, job: &WorkerJob, remote: &str, warning: Option<&str>) -> Result<()> {
        let event = warning.map(|text| EventBody::Progress { text: text.into(), worker_report: None });
        self.checkpoint_worker_inner(job, Some(remote), event.as_slice(), None, warning)?;
        Ok(())
    }

    fn checkpoint_worker_inner(
        &self, job: &WorkerJob, remote: Option<&str>, events: &[EventBody],
        generation: Option<i64>, warning: Option<&str>,
    ) -> Result<bool> {
        self.write(|tx| {
            if let Some(expected) = generation {
                if permission_generation(tx, &job.thread_id)? != expected {
                    return Ok(false);
                }
            }
            let changed = tx.execute(
                "UPDATE worker_jobs SET remote = ?2 WHERE id = ?1 AND outcome IS NULL",
                params![job.id, remote],
            )?;
            ensure!(changed == 1, "Worker job already finished");
            if let Some(warning) = warning {
                notify(tx, job, &format!("preflight-{}", job.id), "integration_preflight", warning, None, &[], None, None)?;
            }
            for event in events {
                match event {
                    EventBody::WorkerStatus { status, .. } if status == "running" => {
                        if let Some(remote) = remote {
                            orchestration::warn_overlap(tx, job, &serde_json::from_str(remote)?)?;
                        }
                        append(tx, &job.thread_id, event)?;
                    }
                    EventBody::WorkerPrompt { prompt_id, kind, text, .. } => {
                        let status = match kind {
                            PromptKind::Question => "needs_answer",
                            PromptKind::Approval => "needs_approval",
                        };
                        let kind_text = prompt_kind_text(kind);
                        tx.execute(
                            "INSERT INTO worker_prompts(id, job_id, kind, text, opened_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
                            params![prompt_id, job.id, kind_text, text, crate::jobs::overview::now_ms()],
                        )?;
                        append(tx, &job.thread_id, event)?;

                        if job.resolves_job.is_none() {
                            notify(tx, job, prompt_id, status, text, Some(prompt_id.clone()), &[], None, None)?;
                        }
                    }
                    EventBody::PromptClosed { prompt_id } => {
                        let changed = tx.execute(
                            "UPDATE worker_prompts SET closed = 1 WHERE job_id = ?1 AND id = ?2 AND closed = 0",
                            params![job.id, prompt_id],
                        )?;
                        if changed == 1 {
                            append(tx, &job.thread_id, event)?;
                        }
                    }
                    _ => { append(tx, &job.thread_id, event)?; }
                }
            }
            Ok(true)
        })
    }

    /// One durable reminder per open card, including while the host is offline.
    pub(crate) fn remind_worker_prompts(&self, now_ms: i64) -> Result<bool> {
        self.write(|tx| {
            let count = tx.execute(
                "INSERT INTO external_events(thread_id, event_key, text, worker)
                 SELECT j.thread_id, char(0) || 'worker:reminder:' || p.id,
                        json_object('type', 'worker_event', 'job_id', j.id, 'status', 'prompt_overdue',
                            'prompt_id', p.id, 'text', 'Worker ' || p.kind ||
                            ' has been waiting at least 10 minutes. Check job_status for the pending card.'),
                        1
                 FROM worker_prompts p JOIN worker_jobs j ON j.id = p.job_id
                 WHERE p.closed = 0 AND j.outcome IS NULL AND j.cancelled = 0 AND p.opened_at_ms <= ?1
                 ON CONFLICT(thread_id, event_key) DO NOTHING",
                [now_ms.saturating_sub(10 * 60 * 1000)],
            )?;
            Ok(count != 0)
        })
    }

    pub(crate) fn pending_directory_card(&self, job: &str) -> Result<Option<String>> {
        self.read(|conn| Ok(conn.query_row(
            "SELECT id FROM worker_prompts WHERE job_id = ?1 AND closed = 0 AND id LIKE 'directory-%'",
            [job], |row| row.get(0),
        ).optional()?))
    }

    pub(crate) fn directory_permission(
        &self, job: &WorkerJob,
    ) -> Result<Option<(fuzukue_server_protocol::PermissionMode, i64)>> {
        self.read(|conn| directory_permission(conn, job))
    }

    /// Commit the prepared request and its audit entry together. A denial,
    /// cancellation or mode change while taking the snapshot wins the race.
    pub(crate) fn checkpoint_directory_job(
        &self, job: &WorkerJob, generation: i64, remote: &str, audit: EventBody,
    ) -> Result<bool> {
        self.write(|tx| {
            if directory_permission(tx, job)? != Some((fuzukue_server_protocol::PermissionMode::AllowAll, generation)) {
                return Ok(false);
            }
            if tx.execute(
                "UPDATE worker_jobs SET remote = ?2 WHERE id = ?1 AND remote IS NULL AND outcome IS NULL",
                params![job.id, remote],
            )? != 1 {
                return Ok(false);
            }
            let open = tx.prepare(
                "UPDATE worker_prompts SET closed = 1 WHERE job_id = ?1 AND closed = 0
                 AND id LIKE 'directory-%' RETURNING id",
            )?.query_map([&job.id], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for prompt_id in open {
                append(tx, &job.thread_id, &EventBody::PromptClosed { prompt_id })?;
            }
            append(tx, &job.thread_id, &audit)?;
            Ok(true)
        })
    }

    pub(crate) fn worker_permission(
        &self, job: &WorkerJob, card: &str,
    ) -> Result<(fuzukue_server_protocol::PermissionMode, i64, bool)> {
        self.read(|conn| {
            let generation = permission_generation(conn, &job.thread_id)?;
            Ok((
                super::permission_mode(conn, &job.thread_id)?,
                generation,
                current_approval_card(conn, &job.thread_id, card, generation)?,
            ))
        })
    }

    #[cfg(test)]
    pub(crate) fn finish_worker(
        &self,
        job: &WorkerJob,
        status: &str,
        report: &str,
        result: Option<(&str, &str)>,
        publication: Option<DocumentPublication<'_>>,
        outcome: Option<&WorkerOutcome>,
    ) -> Result<bool> {
        self.finish_worker_with_resolution(job, status, report, result, publication, outcome, false)
    }

    pub(crate) fn finish_worker_with_resolution(
        &self,
        job: &WorkerJob,
        status: &str,
        report: &str,
        result: Option<(&str, &str)>,
        publication: Option<DocumentPublication<'_>>,
        outcome: Option<&WorkerOutcome>,
        resolve_conflict: bool,
    ) -> Result<bool> {
        self.write(|tx| {
            let remote: Option<String> = tx.query_row(
                "SELECT remote FROM worker_jobs WHERE id = ?1", [&job.id], |row| row.get(0),
            )?;
            let remote = remote.as_deref()
                .map(serde_json::from_str::<Value>)
                .transpose()?;
            let reported_outcome = remote.as_ref()
                .and_then(|checkpoint| checkpoint["reported_outcome"].as_str());
            let completed_duration_ms = remote.as_ref()
                .and_then(|remote| remote["overview"]["started_at_ms"].as_i64())
                .map(|started| crate::jobs::overview::now_ms().saturating_sub(started).max(0));
            // Keep the local reason even for resolution jobs, whose cancellation
            // doesn't generate a desk notification. Never treat it as a result.
            let cancellation_reason = (status == "cancelled" && result.is_none() && !report.is_empty())
                .then_some(report);
            let Some(user_cancelled) = tx.query_row(
                "UPDATE worker_jobs SET outcome = ?2, completed_duration_ms = ?3,
                 remote = CASE WHEN json_extract(remote, '$.integration.status') IN ('integrated', 'stopped', 'not_started')
                     THEN json_object('host', json_extract(remote, '$.host'),
                         'job', json_extract(remote, '$.job'),
                         'workspace', json_extract(remote, '$.input.workspace'),
                         'model', json_extract(remote, '$.input.model'),
                         'reported_outcome', json_extract(remote, '$.reported_outcome'),
                         'integration', json_remove(json_extract(remote, '$.integration'),
                             '$.report', '$.outcome', '$.legacy_failure'))
                     WHEN ?4 IS NOT NULL THEN json_object('cancellation_reason', ?4,
                         'reported_outcome', json_extract(remote, '$.reported_outcome'))
                     WHEN json_extract(remote, '$.reported_outcome') IS NOT NULL
                     THEN json_object('reported_outcome', json_extract(remote, '$.reported_outcome'),
                         'integration', json_object('status', 'not_applicable', 'reason', CASE
                             WHEN cancelled THEN 'The job was cancelled.'
                             WHEN json_extract(spec, '$.generation') IS NOT NULL THEN 'Document publication is separate from Git integration.'
                             WHEN json_extract(remote, '$.input.permissions.mode') = 'ReadOnly' THEN 'The worker was read-only.'
                             ELSE 'No successful, changed Git result was reported.' END))
                     ELSE NULL END
                 WHERE id = ?1 AND outcome IS NULL RETURNING cancelled",
                params![job.id, status, completed_duration_ms, cancellation_reason],
                |row| row.get::<_, bool>(0),
            ).optional()? else {
                return Ok(false);
            };
            orchestration::refresh(tx, &job.thread_id)?;
            let label = outcome.map_or("unknown outcome", WorkerOutcome::label);
            let mut evidence = format!("{}: {status} ({label})", job.id);
            let snapshot = outcome.and_then(|outcome| outcome.snapshot.as_deref());
            if let Some(snapshot) = snapshot {
                evidence.push_str(&format!("; changed output snapshot {snapshot}"));
            }
            let summary = report.trim();
            if !summary.is_empty() {
                evidence.push_str("\n");
                evidence.push_str(&summary[..summary.floor_char_boundary(2048)]);
            }
            let unsent: i64 = tx.query_row(
                "SELECT count(*) FROM worker_messages WHERE job_id = ?1 AND sent = 0",
                [&job.id], |row| row.get(0),
            )?;
            let count = |key: &str| remote.as_ref()
                .and_then(|value| value[key].as_array()).map_or(0, Vec::len);
            let pending = count("pending_instructions");
            let undelivered = count("undelivered_instructions");
            let followups = (unsent != 0 || pending != 0 || undelivered != 0).then(|| {
                serde_json::json!({"unsent":unsent, "pending":pending, "undelivered":undelivered})
            });
            let mut text = report.to_owned();
            if followups.is_some() {
                let warning = format!(
                    "Follow-up delivery incomplete (unsent: {unsent}, pending: {pending}, undelivered: {undelivered}). Review before closing linked TODOs."
                );
                evidence.push_str(&format!("\n{warning}"));
                text.push_str(&format!("\n\n{warning}"));
            }
            // Integration can fail after successful implementation. A blocked
            // worker or a saved partial artifact is not evidence of fulfillment.
            let successful_result = match reported_outcome {
                Some("succeeded" | "no_change") => true,
                Some(_) => false,
                None => status == "completed" || snapshot.is_some(), // legacy checkpoints
            };
            let current = !user_cancelled && cancellation_reason.is_none() && !matches!(status, "cancelled" | "interrupted")
                && followups.is_none() && !outcome.is_some_and(|o| o.kind == AgentOutcome::Blocked);
            let may_close_todos = current && successful_result;
            let completed_todos = todos::finish_worker_links(tx, &job.id, may_close_todos, &evidence)?;
            let open = tx.prepare(
                "UPDATE worker_prompts SET closed = 1 WHERE job_id = ?1 AND closed = 0 RETURNING id",
            )?.query_map([&job.id], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for prompt_id in open {
                append(tx, &job.thread_id, &EventBody::PromptClosed { prompt_id })?;
            }
            if reported_outcome.is_none() {
                append(tx, &job.thread_id, &EventBody::Progress {
                    text: "Worker outcome: unreported".into(),
                    worker_report: Some(fuzukue_server_protocol::WorkerReport::Outcome {
                        job_id: job.id.clone(), outcome: "unreported".into(),
                        summary: String::new(), evidence: Vec::new(), reason: None,
                    }),
                })?;
            }
            if let Some((host, remote_id)) = result {
                append(tx, &job.thread_id, &EventBody::ResultLinked {
                    toryo_host: host.into(), job_id: remote_id.into(), result_id: job.id.clone(),
                })?;
            }
            if let Some(publication) = publication {
                record_document_creation(tx, job, publication)?;
            }
            let spec: Value = serde_json::from_str(&job.spec)?;
            append(tx, &job.thread_id, &EventBody::WorkerStatus {
                job_id: job.id.clone(), workspace: job.workspace.clone(), status: status.to_owned(),
                title: spec["instruction"].as_str().and_then(|instruction| job.title(instruction)),
                model: remote.as_ref().and_then(|checkpoint| checkpoint["input"]["model"].as_str()).map(str::to_owned),
            })?;
            if reported_outcome.is_none() {
                text.push_str("\n\nWorker outcome: unreported. The worker did not report an outcome.");
            }
            if (current && resolve_conflict && queue_conflict_resolution(tx, job, &completed_todos)?)
                || (job.resolves_job.is_some() && status == "cancelled")
            {
                return Ok(true);
            }
            let mut completed_todos = completed_todos;
            if let Some(original) = &job.resolves_job {
                let deferred: Option<String> = tx.query_row(
                    "SELECT json_extract(remote, '$.resolution_completed_todos') FROM worker_jobs WHERE id = ?1",
                    [original], |row| row.get(0),
                )?;
                if let Some(ids) = deferred {
                    completed_todos.extend(serde_json::from_str::<Vec<i64>>(&ids)?);
                }
            }
            notify(
                tx, job, &job.id, status, &text, None, &completed_todos,
                Some(reported_outcome.unwrap_or("unreported")), followups,
            )?;
            Ok(true)
        })
    }
}

// Every retry saves its own progress immediately. Only the last member can
// create a desk turn, including after a restart or a replay of a receipt.
fn notify_integration_batch(tx: &Transaction<'_>, thread: &str, cursor: i64) -> Result<()> {
    let mut stmt = tx.prepare_cached(
        "SELECT job.id, job.remote,
                (SELECT id FROM worker_jobs WHERE resolves_job = job.id AND outcome IS NULL)
         FROM worker_jobs job WHERE job.thread_id = ?1
         AND json_extract(job.remote, '$.integration_retry_cursor') = ?2 ORDER BY job.rowid",
    )?;
    let mut rows = stmt.query(params![thread, cursor])?;
    let mut reports = Vec::new();
    while let Some(row) = rows.next()? {
        let saved: Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
        if saved["integration_retry"] == true {
            return Ok(());
        }
        let integration = &saved["integration"];
        let status = integration["status"].as_str().context("Missing integration status")?;
        let mut report = json!({
            "type":"worker_event", "job_id":row.get::<_, String>(0)?,
            "status":format!("integration_{status}"), "text":integration["reason"],
            "integration":integration_summary(integration), "worker_outcome":saved["reported_outcome"],
        });
        if let Some(ids) = saved.get("batch_completed_todo_ids") {
            report["completed_todo_ids"] = ids.clone();
        }
        if let Some(resolution) = row.get::<_, Option<String>>(2)? {
            report["resolution_job"] = resolution.into();
        }
        reports.push(report);
    }
    let mut items = reports.into_iter();
    let mut notice = items.next().context("Missing integration batch")?;
    notice["also_completed"] = Value::Array(items.collect());
    tx.execute(
        "INSERT INTO external_events(thread_id, event_key, text, worker) VALUES (?1, ?2, ?3, 1)
         ON CONFLICT(thread_id, event_key) DO NOTHING",
        params![thread, format!("\0worker:integration-batch-{cursor}"), notice.to_string()],
    )?;
    Ok(())
}

// Older servers discarded the checkpoint for successful jobs that never
// entered the integration queue. Only recover a link from the same thread
// and job, with a successful worker report. Toryo verifies the saved result.
fn legacy_result(conn: &Connection, thread: &str, id: &str) -> Result<Option<Value>> {
    Ok(conn.query_row(
        "SELECT json_extract(link.body, '$.toryo_host'), json_extract(link.body, '$.job_id')
         FROM worker_jobs j JOIN events link ON link.thread_id = j.thread_id
         WHERE j.thread_id = ?1 AND j.id = ?2 AND j.outcome = 'completed' AND j.remote IS NULL
           AND j.cancelled = 0 AND json_extract(j.spec, '$.generation') IS NULL
           AND json_extract(link.body, '$.type') = 'result_linked'
           AND json_extract(link.body, '$.result_id') = j.id
           AND EXISTS (SELECT 1 FROM events e WHERE e.thread_id = j.thread_id
               AND e.cursor BETWEEN j.origin AND link.cursor
               AND json_extract(e.body, '$.worker_report.kind') = 'outcome'
               AND json_extract(e.body, '$.worker_report.job_id') = j.id
               AND json_extract(e.body, '$.worker_report.outcome') = 'succeeded')",
        params![thread, id], |row| {
            let host: String = row.get(0)?;
            let job: String = row.get(1)?;
            Ok(json!({"host":host, "job":job, "reported_outcome":"succeeded",
                "integration":{"status":"not_started", "after":0,
                    "reason":"No integration receipt was saved by the previous server. A folder without a matching default project needs an explicit test. Use retry_integration with test.argv and test.timeout_ms to start from the saved result."}}))
        },
    ).optional()?)
}

fn queue_conflict_resolution(
    tx: &Transaction<'_>, job: &WorkerJob, completed_todos: &[i64],
) -> Result<bool> {
    if job.resolves_job.is_some() || tx.query_row(
        "SELECT cancelled OR EXISTS(SELECT 1 FROM worker_jobs WHERE resolves_job = ?1)
         FROM worker_jobs WHERE id = ?1",
        [&job.id], |row| row.get::<_, bool>(0),
    )? {
        return Ok(false);
    }
    let links = tx.prepare(
        "SELECT link.todo_id, link.closes AND link.eligible AND todo.state != 'done'
         FROM todo_worker_jobs link JOIN thread_todos todo ON todo.id = link.todo_id
         WHERE link.job_id = ?1 ORDER BY link.todo_id",
    )?.query_map([&job.id], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let (closes, refs): (Vec<_>, Vec<_>) = links.into_iter().partition(|(_, closes)| *closes);
    let mut spec: Value = serde_json::from_str(&job.spec)?;
    // The follow-up starts from the original result's current promotion tip.
    spec.as_object_mut().context("Missing original job spec")?.remove("after");
    let instruction = spec["instruction"].as_str().context("Missing original instruction")?;
    let title = worker_title(instruction).map(|title| format!("Resolve conflict: {title}"));
    spec["instruction"] = format!("{instruction}\n\nOriginal fuzukue job: {}", job.id).into();
    spec["closes"] = serde_json::json!(closes.into_iter().map(|(id, _)| id).collect::<Vec<_>>());
    spec["refs"] = serde_json::json!(refs.into_iter().map(|(id, _)| id).collect::<Vec<_>>());
    let id: String = tx.query_row(
        "INSERT INTO worker_jobs(id, thread_id, origin, workspace, spec, resolves_job)
         VALUES ('job-' || lower(hex(randomblob(16))), ?1, ?2, ?3, ?4, ?5) RETURNING id",
        params![job.thread_id, job.origin, job.workspace, spec.to_string(), job.id], |row| row.get(0),
    )?;
    todos::link_worker(tx, &job.thread_id, &id, &spec)?;
    if !completed_todos.is_empty() {
        tx.execute(
            "UPDATE worker_jobs SET remote = json_set(remote, '$.resolution_completed_todos', json(?2)) WHERE id = ?1",
            params![job.id, serde_json::to_string(completed_todos)?],
        )?;
    }
    append(tx, &job.thread_id, &EventBody::WorkerStatus {
        job_id: id, workspace: job.workspace.clone(), status: "queued".into(), title, model: None,
    })?;
    Ok(true)
}

fn record_document_creation(
    tx: &Transaction<'_>,
    job: &WorkerJob,
    publication: DocumentPublication<'_>,
) -> Result<()> {
    let DocumentPublication { host, intent, receipt } = publication;
    if receipt.paths.is_empty() {
        return Ok(());
    }

    let mut main_document_id = None;
    let mut documents = Vec::with_capacity(receipt.paths.len());
    for path in &receipt.paths {
        let locator = DocumentLocator {
            toryo_id: host.to_owned(),
            root_id: receipt.root_id.clone(),
            relative_path: path.clone(),
        };
        let name = path.rsplit('/').next().context("Missing generated file name")?;
        let document = super::documents::register_generated(tx, &locator, name, &job.thread_id)?;
        if intent.main_path.as_ref() == Some(path) {
            main_document_id = Some(document.id.clone());
        }
        documents.push(document);
    }
    let main_explicit = intent.main_explicit
        && (main_document_id.is_some() || (intent.main_path.is_none() && documents.len() == 1));
    if documents.len() == 1 {
        main_document_id = Some(documents[0].id.clone());
    }
    append(tx, &job.thread_id, &EventBody::DocumentCreated {
        creation: DocumentCreation {
            event_id: format!("document-created-{}", job.id),
            operation_id: job.id.clone(),
            conversation_id: job.thread_id.clone(),
            documents,
            main_document_id,
            main_explicit,
        },
    })?;
    Ok(())
}

// A declined folder cancels this job even if a later generation, policy
// change or another job's owner approval would produce a different card.
fn directory_permission(
    conn: &Connection, job: &WorkerJob,
) -> Result<Option<(fuzukue_server_protocol::PermissionMode, i64)>> {
    let live: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM worker_jobs j JOIN turns t ON t.thread_id = j.thread_id
         WHERE j.id = ?1 AND j.thread_id = ?2 AND t.cursor = ?3 AND t.cancel_cursor IS NULL
           AND j.cancelled = 0 AND j.outcome IS NULL AND NOT EXISTS (
            SELECT 1 FROM worker_prompts p JOIN events e ON json_extract(e.body, '$.prompt_id') = p.id
            WHERE p.job_id = j.id AND p.id LIKE 'directory-%' AND e.thread_id = j.thread_id
              AND json_extract(e.body, '$.type') = 'approval_decided'
              AND json_extract(e.body, '$.approved') = 0))",
        params![job.id, job.thread_id, job.origin], |row| row.get(0),
    )?;
    if !live {
        return Ok(None);
    }
    Ok(Some((super::permission_mode(conn, &job.thread_id)?, permission_generation(conn, &job.thread_id)?)))
}

fn permission_generation(conn: &Connection, thread: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT coalesce(max(cursor), 0) FROM events
         WHERE thread_id = ?1 AND json_extract(body, '$.type') = 'permission_mode_changed'",
        [thread], |row| row.get(0),
    )?)
}

fn current_approval_card(conn: &Connection, thread: &str, card: &str, generation: i64) -> Result<bool> {
    let prompt_event = super::history_pages::PROMPT_EVENT;
    Ok(conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM events WHERE thread_id = ?1 AND cursor > ?3
         AND {prompt_event} AND json_extract(body, '$.type') = 'worker_prompt'
         AND json_extract(body, '$.prompt_id') = ?2)"),
        params![thread, card, generation], |row| row.get(0),
    )?)
}

pub(super) fn decide(
    tx: &Transaction<'_>,
    thread: &str,
    prompt: &str,
    kind: &PromptKind,
    event: &EventBody,
    wake: &mut Option<String>,
) -> Result<Action> {
    if let EventBody::ApprovalDecided { approved, .. } = event {
        // Plan may review the read-only folder policy. It can never grant
        // writes or answer a worker command approval in the affirmative.
        if *approved && super::permission_mode(tx, thread)? == fuzukue_server_protocol::PermissionMode::Plan {
            // Directory review happens before a remote worker exists. A
            // native prompt from a running worker cannot opt into this path.
            let before_submission: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM worker_prompts p JOIN worker_jobs j ON j.id = p.job_id
                 WHERE p.id = ?1 AND j.thread_id = ?2 AND j.remote IS NULL)",
                params![prompt, thread], |row| row.get(0),
            )?;
            if !before_submission || !prompt.starts_with("directory-ReadOnly-") {
                return Ok(Action::Conflict);
            }
        }
        if !current_approval_card(tx, thread, prompt, permission_generation(tx, thread)?)? {
            return Ok(Action::Conflict);
        }
        let available: bool = tx.query_row(
            "SELECT NOT EXISTS (
                SELECT 1 FROM events
                WHERE thread_id = ?1 AND json_extract(body, '$.type') = 'worker_prompt'
                  AND json_extract(body, '$.prompt_id') = ?2
                  AND json_type(body, '$.approval_choices') = 'array'
                  AND NOT EXISTS (SELECT 1 FROM json_each(body, '$.approval_choices') WHERE value = ?3)
            )",
            params![thread, prompt, approved],
            |row| row.get(0),
        )?;
        if !available {
            return Ok(Action::Conflict);
        }
    }
    *wake = tx.query_row(
        "UPDATE worker_prompts SET closed = 1 WHERE id = ?1 AND kind = ?2 AND closed = 0
         AND job_id IN (SELECT id FROM worker_jobs WHERE thread_id = ?3 AND outcome IS NULL AND cancelled = 0)
         RETURNING job_id",
        params![prompt, prompt_kind_text(kind), thread],
        |row| row.get(0),
    ).optional()?;
    if wake.is_none() {
        return Ok(Action::Conflict);
    }
    Ok(Action::Accepted(append(tx, thread, event)? as u64))
}

fn live_origin(conn: &Connection, thread: &str) -> Result<i64> {
    let (cursor, _, cancelled) = active(conn, thread)?.context("No active desk turn")?;
    ensure!(cancelled.is_none(), "The desk turn is cancelling");
    Ok(cursor)
}

fn prompt_kind_text(kind: &PromptKind) -> &'static str {
    match kind {
        PromptKind::Approval => "approval",
        PromptKind::Question => "question",
    }
}

// Group adjacent reports of the same kind already waiting behind a busy desk.
// Keep prompts, incomplete deliveries, failed implementations and explicit
// batches separate. Never wait to fill a group.
pub(super) fn admit_notices(tx: &Transaction<'_>, thread: &str, id: i64, text: &str) -> Result<()> {
    fn group(event: &Value) -> Option<&str> {
        if event["type"] != "worker_event" || !event["prompt_id"].is_null()
            || !event["followups"].is_null() || !event["also_completed"].is_null()
        {
            return None;
        }
        let status = event["status"].as_str()?;
        match status {
            "completed" if matches!(event["worker_outcome"].as_str(), Some("succeeded" | "no_change")) => Some(status),
            "failed" if event["worker_outcome"] == "succeeded"
                && event["integration"]["status"] == "stopped" => Some(status),
            "integration_integrated" | "integration_stopped" | "integration_preflight" => Some(status),
            _ => None,
        }
    }
    let cursor = append(tx, thread, &serde_json::from_str::<EventBody>(text)?)?;
    let mut first: Value = serde_json::from_str(text)?;
    let mut extra = Vec::new();
    if let Some(kind) = group(&first) {
        let mut budget = (32 * 1024usize).saturating_sub(text.len());
        let mut stmt = tx.prepare_cached(
            "SELECT id, worker, text FROM external_events WHERE thread_id = ?1
             AND id > ?2 AND delivered = 0 ORDER BY id LIMIT 3"
        )?;
        let mut rows = stmt.query(params![thread, id])?;
        while let Some(row) = rows.next()? {
            if !row.get::<_, bool>(1)? { break; }
            let raw: String = row.get(2)?;
            if raw.len() > budget { break; }
            let event: Value = serde_json::from_str(&raw)?;
            if group(&event) != Some(kind) { break; }
            budget -= raw.len();
            extra.push((row.get::<_, i64>(0)?, event));
        }
    }
    if extra.is_empty() {
        return super::record_turn(tx, thread, cursor, &format!("worker:{id}"), text);
    }
    let mut reports = Vec::with_capacity(extra.len());
    for (key, event) in extra {
        append(tx, thread, &serde_json::from_value::<EventBody>(event.clone())?)?;
        tx.execute("UPDATE external_events SET delivered = 1 WHERE id = ?1", [key])?;
        reports.push(event);
    }
    first["also_completed"] = Value::Array(reports);
    super::record_turn(tx, thread, cursor, &format!("worker:{id}"), &first.to_string())
}

fn notify(
    tx: &Transaction<'_>,
    job: &WorkerJob,
    key: &str,
    status: &str,
    report: &str,
    prompt_id: Option<String>,
    completed_todo_ids: &[i64],
    worker_outcome: Option<&str>,
    followups: Option<Value>,
) -> Result<()> {
    let mut event = serde_json::to_value(EventBody::WorkerEvent {
        job_id: job.id.clone(),
        status: status.to_owned(),
        text: report.to_owned(),
        prompt_id,
    })?;
    if !completed_todo_ids.is_empty() {
        event["completed_todo_ids"] = serde_json::to_value(completed_todo_ids)?;
    }
    if let Some(outcome) = worker_outcome {
        event["worker_outcome"] = Value::from(outcome);
    }
    if let Some(counts) = followups {
        event["followups"] = counts;
    }
    if key == job.id {
        let spec: Value = serde_json::from_str(&job.spec)?;
        for field in ["closes", "refs"] {
            if let Some(ids) = spec.get(field) {
                event[field] = ids.clone();
            }
        }
    }
    if worker_outcome.is_some() {
        let integration: Option<String> = tx.query_row(
            "SELECT json_extract(remote, '$.integration') FROM worker_jobs WHERE id = ?1",
            [&job.id], |row| row.get(0),
        )?;
        if let Some(encoded) = integration {
            event["integration"] = integration_view(&encoded)?;
            if worker_outcome == Some("succeeded") && event["integration"]["after"].is_u64() {
                event["implementation"] = json!("implemented");
                // A tested implementation can still be waiting for its checkout.
                // Give it the integration notice instead of a worker error banner.
                if status == "failed" && event["integration"]["status"] == "stopped"
                    && job.resolves_job.is_none() && event["followups"].is_null()
                {
                    event["status"] = json!("integration_stopped");
                    event["worker_completion"] = Value::Bool(true);
                }
            }
        }
    }
    enqueue_notice(tx, &job.thread_id, key, &event)
}

fn enqueue_notice(tx: &Transaction<'_>, thread: &str, key: &str, event: &impl Serialize) -> Result<()> {
    let text = serde_json::to_string(event)?;
    tx.execute(
        "INSERT INTO external_events(thread_id, event_key, text, worker) VALUES (?1, ?2, ?3, 1)
         ON CONFLICT(thread_id, event_key) DO NOTHING",
        params![thread, format!("\0worker:{key}"), text],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Admission;
    use serde_json::json;

    fn completion_notification(db: &Store, thread: &str, job_id: &str) -> Result<Value> {
        db.read(|conn| {
            let text: String = conn.query_row(
                "SELECT text FROM external_events WHERE thread_id = ?1 AND event_key = ?2",
                params![thread, format!("\0worker:{job_id}")],
                |row| row.get(0),
            )?;
            Ok(serde_json::from_str(&text)?)
        })
    }

    #[test]
    fn changed_spec_keeps_old_output_for_review_and_draft_start_rechecks_eligibility() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Review")?.id;
        db.admit(&thread, "request", "Work")?;
        let changed = db.todo_add(&thread, "Changed")?;
        let same = db.todo_add(&thread, "Same")?;
        let draft = db.todo_add(&thread, "Draft")?;
        let spec = json!({"instruction":"Test the parser", "closes":[changed, same]});
        let (id, _) = db.delegate(&thread, "fixture", &spec, 2)?;
        let job = db.active_workers()?.pop().unwrap();
        db.todo_spec(&thread, changed, "New requirement", false)?;
        db.todo_spec(&thread, same, "", false)?;
        db.finish_worker(&job, "completed", "Test passed at first revision", None, None, None)?;
        let notice = completion_notification(&db, &thread, &id)?;
        assert_eq!(notice["completed_todo_ids"], json!([same]));
        assert_eq!(notice["closes"], json!([changed, same]));
        assert_eq!(db.worker_status(&thread, Some(&id))?[0].handoff.as_ref(), Some(&notice));
        assert!(db.worker_status(&thread, None)?[0].handoff.is_none());
        let todos = db.todo_list(&thread, false)?;
        assert_eq!(todos[0].state, "todo");
        assert!(todos[0].evidence.as_deref().unwrap().contains("first revision"));
        let (draft_job, _) = db.delegate_with_start(&thread, "fixture",
            &json!({"instruction":"Draft", "closes":[draft]}), 2, false, None)?;
        db.todo_spec(&thread, draft, "Need a decision", true)?;
        let origin = db.active_turn(&thread)?.unwrap().cursor;
        assert!(db.start_draft(&thread, &draft_job, origin).is_err());
        assert!(db.draft_spec(&thread, &draft_job).is_ok());
        assert!(db.active_workers()?.is_empty());
        Ok(())
    }

    #[test]
    fn ready_successes_share_one_desk_turn_without_merging_todo_ownership() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Deliveries")?.id;
        db.admit(&thread, "request", "Start ready work")?;
        let request = db.active_turn(&thread)?.unwrap();
        let mut links = Vec::new();
        for i in 0..4 {
            let todo = db.todo_add(&thread, &format!("item {i}"))?;
            let spec = json!({"instruction":format!("task {i}"), "closes":[todo]});
            let (id, _) = db.delegate(&thread, "test", &spec, 4)?;
            let job = db.active_workers()?.into_iter().find(|j| j.id == id).unwrap();
            db.checkpoint_worker(&job, Some(r#"{"reported_outcome":"succeeded"}"#), &[])?;
            let status = if i == 2 { "cancelled" } else { "completed" };
            db.finish_worker(&job, status, "delivery", None, None, None)?;
            links.push((todo, id));
        }
        let finish = [EventBody::TurnFinished { outcome: "completed".into() }];
        db.checkpoint(&request, None, None, &finish)?;
        assert!(db.admit_external_events()?);
        drop(db);
        let db = Store::open(&path)?;
        let turn = db.active_turn(&thread)?.unwrap();
        let summary: Value = serde_json::from_str(&turn.text)?;
        assert_eq!(summary["job_id"], links[0].1);
        assert_eq!(summary["also_completed"].as_array().unwrap().len(), 1);
        assert_eq!(summary["also_completed"][0]["job_id"], links[1].1);
        let notice = crate::jobs::tools::CompletionNotice::from_turn(&turn).unwrap();
        for (todo, job) in &links[..2] {
            let arg = json!({"id":todo,"state":"todo"});
            assert_eq!(notice.rollback_job(&arg), Some(job.as_str()));
            db.rollback_completed_todo(&thread, *todo, "todo", job)?;
            assert!(db.delegate(&thread, "test", &json!({"refs":[todo]}), 4).is_err());
        }
        assert!(!notice.allows_rollback(&json!({"id":links[3].0,"state":"todo"})));
        assert!(!db.admit_external_events()?);
        db.checkpoint(&turn, None, None, &finish)?;
        for (_, job) in &links[2..] {
            assert!(db.admit_external_events()?);
            let next = db.active_turn(&thread)?.unwrap();
            assert_eq!(serde_json::from_str::<Value>(&next.text)?["job_id"], *job);
            db.checkpoint(&next, None, None, &finish)?;
        }
        assert!(!db.admit_external_events()?);
        Ok(())
    }

    #[test]
    fn notification_cannot_requeue_its_own_work_but_direct_steering_can_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Retry")?.id;
        db.admit(&thread, "request", "Start the ready items")?;
        let previous = db.active_turn(&thread)?.unwrap();
        let todo = db.todo_add(&thread, "Retry")?;
        let next = db.todo_add(&thread, "Independent work")?;
        let retry = json!({"instruction":"Retry", "closes":[todo]});
        db.delegate(&thread, "fixture", &json!({"instruction":"First", "closes":[todo]}), 3)?;
        let job = db.active_workers()?.pop().unwrap();
        db.checkpoint(&previous, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
        assert!(db.finish_worker(&job, "failed", "Environment unavailable", None, None, None)?);
        assert!(!db.finish_worker(&job, "failed", "Repeated notice", None, None, None)?);
        assert!(db.admit_external_events()?);
        let turn = db.active_turn(&thread)?.unwrap();
        assert!(db.delegate_for_turn(&previous, "fixture", &retry, 3, true, None).is_err());
        assert!(db.delegate(&thread, "fixture", &retry, 3).is_err());
        assert!(db.delegate(&thread, "fixture", &json!({"refs":[todo]}), 3).is_err());
        let independent = json!({"instruction":"Next", "closes":[next]});
        for status in ["cancelled", "integration_stopped", "integration_integrated", "needs_approval", "needs_answer"] {
            let mut notice = db.active_turn(&thread)?.unwrap();
            notice.text = json!({"job_id":job.id, "status":status}).to_string();
            assert!(db.delegate_for_turn(&notice, "fixture", &independent, 3, true, None).is_err());
        }
        assert!(db.delegate(&thread, "fixture", &independent, 3)?.1);
        db.set_conversation(&thread, &crate::store::Conversation {
            id:"backend".into(), runtime:"codex".into(), model_provider:None,
            model:Some("fixture".into()), effort:None, fast:false,
        })?;
        assert_eq!(db.admit_message(&thread, "steer", "Retry now", &[], true)?, Admission::Queued);
        assert!(db.claim_steer(&turn, "backend", "current")?.is_some());
        assert!(db.delegate(&thread, "fixture", &retry, 3).is_err());
        db.resolve_steer(&turn, "backend", "current", "steer", true)?;
        assert!(db.delegate(&thread, "fixture", &retry, 3)?.1);
        assert_eq!(db.active_workers()?.len(), 2);
        Ok(())
    }

    #[test]
    fn conflict_resolution_is_queued_once_and_does_not_chain() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Integration")?.id;
        let closes = db.todo_add(&thread, "Deliver the change")?;
        let refs = db.todo_add(&thread, "Related work")?;
        db.admit(&thread, "save", "Save work")?;
        let (id, _) = db.delegate(&thread, "project", &json!({
            "instruction": "Save work", "role": "heavy", "closes": [closes], "refs": [refs],
        }), 1)?;
        let original = db.active_workers()?.pop().unwrap();
        let stopped = json!({"host":"host", "job":"remote-original", "reported_outcome":"succeeded",
            "integration":{"status":"stopped", "reason":"Merge conflict", "after":3}});
        db.checkpoint_worker(&original, Some(&stopped.to_string()), &[])?;
        assert!(db.finish_worker_with_resolution(&original, "failed", "Merge conflict", None, None, None, true)?);
        assert!(!db.finish_worker_with_resolution(&original, "failed", "Repeated stop", None, None, None, true)?);
        assert!(completion_notification(&db, &thread, &id).is_err());
        let work = db.open_work(&thread)?;
        assert_eq!(work["jobs"][1]["resolves_job"], id);
        assert_eq!(work["jobs"][1]["state"], "queued");
        let resolution_id = work["jobs"][1]["id"].as_str().unwrap().to_owned();
        drop(db);

        let db = Store::open(&path)?;
        let workers = db.active_workers()?;
        assert_eq!(workers.len(), 1);
        let resolution = &workers[0];
        assert_eq!(resolution.id, resolution_id);
        assert_eq!(resolution.workspace, original.workspace);
        let spec: Value = serde_json::from_str(&resolution.spec)?;
        assert_eq!(spec["role"], "heavy");
        assert_eq!(spec["closes"], json!([]));
        assert_eq!(spec["refs"], json!([closes, refs]));

        db.queue_integration_retry(&thread, &id, Some(3))?;
        let retry = db.active_workers()?.into_iter().find(|job| job.id == id).unwrap();
        let mut checkpoint: Value = serde_json::from_str(retry.remote.as_deref().unwrap())?;
        checkpoint["integration_retry"] = false.into();
        checkpoint["integration"] = json!({"status":"stopped", "after":6, "reason":"Merge conflict"});
        db.finish_integration_retry(&retry, &checkpoint, None, true)?;
        assert_eq!(db.active_workers()?.len(), 1);

        db.checkpoint_worker(resolution, Some(&stopped.to_string()), &[])?;
        db.finish_worker_with_resolution(resolution, "failed", "Resolution conflicted", None, None, None, true)?;
        assert!(db.active_workers()?.is_empty());
        assert_eq!(db.worker_status(&thread, None)?.len(), 2);
        let notice = completion_notification(&db, &thread, &resolution.id)?;
        assert_eq!(notice["status"], "failed");
        assert_eq!(notice["completed_todo_ids"], json!([closes]));
        Ok(())
    }

    #[test]
    fn resolved_original_disappears_from_open_work() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Integration")?.id;
        let todo = db.todo_add(&thread, "Related work")?;
        db.admit(&thread, "save", "Save work")?;
        let (id, _) = db.delegate(&thread, "project", &json!({"instruction":"save", "refs":[todo]}), 1)?;
        let original = db.active_workers()?.pop().unwrap();
        let stopped = json!({"host":"host", "job":"remote-original",
            "integration":{"status":"stopped", "reason":"Merge conflict", "after":3}});
        db.checkpoint_worker(&original, Some(&stopped.to_string()), &[])?;
        db.finish_worker_with_resolution(&original, "failed", "Merge conflict", None, None, None, true)?;
        let resolution = db.active_workers()?.pop().unwrap();
        let receipt = fuzukue_server_protocol::IntegrationEvent {
            kind: "integration.outcome".into(), event_id: "promotion-4".into(),
            cursor: 4, integration_id: "promotion".into(), job_id: "remote-original".into(),
            attempt: 1, outcome: Some("promoted".into()), summary: "Result is already integrated.".into(),
            base: None, candidate: None, result: None, test_log: None, bundle_id: None,
        };
        let previous = db.stopped_integration(&thread, &id)?.unwrap();
        assert!(db.reconcile_stopped_integration(&thread, &id, &previous, &receipt)?);
        assert!(db.integrated_job_cursor(&thread, &id)?.is_some());
        let promoted = json!({"integration":{"status":"integrated","after":4}});
        db.checkpoint_worker(&resolution, Some(&promoted.to_string()), &[])?;
        db.finish_worker(&resolution, "completed", "Toryo promoted the tested candidate.", None, None, None)?;
        let work = db.open_work(&thread)?;
        assert_eq!(work["jobs"], json!([]));
        assert_eq!(work["todos"][0]["id"], todo);
        assert_eq!(completion_notification(&db, &thread, &resolution.id)?["status"], "completed");
        Ok(())
    }

    #[test]
    fn batch_approvals_validate_every_card_before_waking_workers() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let thread = db.create("Approvals")?.id;
        db.admit(&thread, "start", "Work")?;
        let mut worker_ids = Vec::new();
        let ids = ["one".to_owned(), "two".to_owned()];
        for id in &ids {
            let (job_id, _) = db.delegate(&thread, "project", &json!({"instruction":id}), 2)?;
            let job = db.active_workers()?.into_iter().find(|job| job.id == job_id).unwrap();
            db.checkpoint_worker(&job, None, &[EventBody::WorkerPrompt {
                prompt_id: id.clone(), job_id: job_id.clone(), kind: PromptKind::Approval,
                text: "Run".into(), approval_choices: (id == "two").then_some(vec![false]),
            }])?;
            worker_ids.push(job_id);
        }
        let mut controls = db.subscribe_worker_controls();
        let cursor = db.last_cursor(&thread)?;
        assert_eq!(db.approve_batch(&thread, &ids, true)?, Action::Conflict);
        assert_eq!(db.approve_batch(&thread, &["one".into(), "stale".into()], false)?, Action::Conflict);
        assert_eq!(db.approve_batch(&thread, &["one".into(), "one".into()], false)?, Action::Conflict);
        assert_eq!(db.last_cursor(&thread)?, cursor);
        assert!(controls.try_recv().is_err());
        assert!(db.worker_status(&thread, None)?.iter().all(|job| job.prompts.len() == 1));
        db.remind_worker_prompts(i64::MAX)?;
        assert!(matches!(db.approve_batch(&thread, &ids, false)?, Action::Accepted(_)));
        assert!(db.worker_status(&thread, None)?.iter().all(|job| job.prompts.is_empty()));
        worker_ids.sort();
        assert_eq!(vec![controls.try_recv()?, controls.try_recv()?], worker_ids);
        assert!(controls.try_recv().is_err());
        db.checkpoint(&db.active_turn(&thread)?.unwrap(), None, None,
            &[EventBody::TurnFinished { outcome: "completed".into() }])?;
        assert!(!db.admit_external_events()?);
        Ok(())
    }

    #[test]
    fn batch_retries_are_atomic_and_share_one_notice_across_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Deliveries")?.id;
        db.admit(&thread, "start", "Work")?;
        let mut selected = Vec::new();
        for after in [3, 5] {
            let todo = db.todo_add(&thread, &format!("Work {after}"))?;
            let spec = json!({"instruction":format!("Work {after}"), "closes":[todo]});
            let (id, _) = db.delegate(&thread, "project", &spec, 2)?;
            let job = db.active_workers()?.pop().unwrap();
            let saved = json!({"host":"host","job":format!("agent-{after}"),"reported_outcome":"succeeded",
                "integration":{"status":"stopped","reason":"Dirty checkout","after":after,"tests":"passed"}});
            db.checkpoint_worker(&job, Some(&saved.to_string()), &[])?;
            db.finish_worker(&job, "failed", "Dirty checkout", None, None, None)?;
            assert_eq!(completion_notification(&db, &thread, &id)?["status"], "integration_stopped");
            selected.push((id, after));
        }
        let finish = [EventBody::TurnFinished { outcome: "completed".into() }];
        db.checkpoint(&db.active_turn(&thread)?.unwrap(), None, None, &finish)?;
        let cursor = db.last_cursor(&thread)?;
        let mut stale = selected.clone();
        stale[1].1 -= 1;
        assert_eq!(db.queue_integration_batch(&thread, &stale)?, Action::Conflict);
        assert_eq!(db.last_cursor(&thread)?, cursor);
        assert!(db.active_workers()?.is_empty());
        assert!(matches!(db.queue_integration_batch(&thread, &selected)?, Action::Accepted(_)));
        assert_eq!(db.queue_integration_batch(&thread, &selected)?, Action::Conflict);
        assert!(!db.admit_external_events()?);
        drop(db);

        for n in 0..2 {
            let db = Store::open(&path)?;
            let job = db.active_workers()?.into_iter().find(|j| j.id == selected[n].0).unwrap();
            let mut saved: Value = serde_json::from_str(job.remote.as_deref().unwrap())?;
            assert_eq!(saved["integration"]["after"], selected[n].1);
            saved["integration_retry"] = false.into();
            saved["integration"] = json!({"status":"integrated","after":selected[n].1+2,"reason":"Promoted"});
            db.finish_integration_retry(&job, &saved, None, false)?;
            db.finish_integration_retry(&job, &saved, None, false)?;
            assert_eq!(db.admit_external_events()?, n == 1);
        }
        let db = Store::open(&path)?;
        let turn = db.active_turn(&thread)?.unwrap();
        let notice: Value = serde_json::from_str(&turn.text)?;
        assert_eq!(notice["job_id"], selected[0].0);
        assert_eq!(notice["status"], "integration_integrated");
        assert_eq!(notice["also_completed"][0]["job_id"], selected[1].0);
        assert_eq!(notice["also_completed"][0]["integration"]["status"], "integrated");
        let done = db.todo_list(&thread, true)?;
        assert_eq!(notice["completed_todo_ids"], json!([done[0].id]));
        assert_eq!(notice["also_completed"][0]["completed_todo_ids"], json!([done[1].id]));
        assert!(db.worker_status(&thread, None)?.iter().all(|job| job.status == "completed"));
        assert_eq!(db.get(&thread)?.unwrap().events.iter()
            .filter(|event| matches!(event.body, EventBody::WorkerEvent { .. })).count(), 1);
        assert!(db.active_workers()?.is_empty());
        let cursor = db.last_cursor(&thread)?;
        assert!(matches!(db.queue_integration_batch(&thread, &selected)?, Action::Accepted(_)));
        assert_eq!(db.last_cursor(&thread)?, cursor);
        db.checkpoint(&turn, None, None, &finish)?;
        assert!(!db.admit_external_events()?);
        Ok(())
    }

    #[test]
    fn retry_notification_does_not_start_another_attempt_without_a_user_action() -> Result<()> {
        let db = Store::open(std::path::Path::new(":memory:"))?;
        let thread = db.create("Check")?.id;
        db.admit(&thread, "request", "Complete the project")?;
        let (id, _) = db.delegate(&thread, "project", &json!({"instruction":"Save"}), 1)?;
        let job = db.active_workers()?.pop().unwrap();
        let saved = json!({"reported_outcome":"succeeded","integration":{"status":"stopped","after":4}});
        db.checkpoint_worker(&job, Some(&saved.to_string()), &[])?;
        db.finish_worker(&job, "failed", "Dirty checkout", None, None, None)?;
        assert!(matches!(db.queue_integration_batch(&thread, &[(id.clone(), 4)])?, Action::Accepted(_)));
        let job = db.active_workers()?.pop().unwrap();
        let mut saved: Value = serde_json::from_str(job.remote.as_deref().unwrap())?;
        saved["integration_retry"] = false.into();
        saved["integration"] = json!({"status":"stopped","reason":"Dirty checkout","after":6});
        db.finish_integration_retry(&job, &saved, None, false)?;
        db.checkpoint(&db.active_turn(&thread)?.unwrap(), None, None,
            &[EventBody::TurnFinished { outcome: "completed".into() }])?;
        assert!(db.admit_external_events()?);
        assert_eq!(db.queue_integration_retry(&thread, &id, None)?, Action::Conflict);
        assert!(db.active_workers()?.is_empty());
        assert!(matches!(db.queue_integration_retry(&thread, &id, Some(6))?, Action::Accepted(_)));
        Ok(())
    }

    #[test]
    fn stopped_integration_backfills_and_retry_survives_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Integration")?.id;
        db.admit(&thread, "save", "Save work")?;
        let (id, _) = db.delegate(&thread, "project", &json!({"instruction":"save"}), 4)?;
        let job = db.active_workers()?.pop().unwrap();
        let receipt = fuzukue_server_protocol::IntegrationEvent {
            kind: "integration.outcome".into(), event_id: "promotion-3".into(),
            cursor: 3, integration_id: "promotion".into(), job_id: "remote-job".into(),
            attempt: 1, outcome: Some("needs_user".into()), summary: "Dirty checkout".into(),
            base: None, candidate: None, result: None, test_log: None, bundle_id: None,
        };
        db.checkpoint_worker(&job, None, &[EventBody::Progress {
            text: receipt.summary.clone(),
            worker_report: Some(fuzukue_server_protocol::WorkerReport::Integration {
                job_id: id.clone(), event: receipt,
            }),
        }])?;
        db.finish_worker(&job, "failed", "Dirty checkout", Some(("host", "remote-job")), None, None)?;
        db.write(|tx| {
            migrate_integration_status(tx)?;
            Ok(())
        })?;
        let work = db.open_work(&thread)?;
        assert_eq!(work["jobs"][0]["integration"]["status"], "stopped");
        assert_eq!(work["jobs"][0]["integration"]["reason"], "Dirty checkout");
        assert_eq!(db.queue_integration_retry(&thread, &id, Some(2))?, Action::Conflict);
        let Action::Accepted(cursor) = db.queue_integration_retry(&thread, &id, Some(3))? else {
            panic!("Expected queued retry");
        };
        assert_eq!(db.queue_integration_retry(&thread, &id, None)?, Action::Conflict);
        drop(db);

        let db = Store::open(&path)?;
        assert_eq!(db.open_work(&thread)?["jobs"][0]["integration"]["status"], "pending");
        let job = db.active_workers()?.pop().unwrap();
        let mut checkpoint: Value = serde_json::from_str(job.remote.as_deref().unwrap())?;
        assert_eq!(checkpoint["job"], "remote-job");
        checkpoint["integration_retry"] = false.into();
        checkpoint["integration"] = json!({"status":"integrated", "after":7, "reason":"Promoted"});
        db.finish_integration_retry(&job, &checkpoint, None, false)?;
        db.finish_integration_retry(&job, &checkpoint, None, false)?;
        assert!(db.active_workers()?.is_empty());
        assert_eq!(db.open_work(&thread)?["jobs"], json!([]));
        assert_eq!(serde_json::to_value(db.worker_status(&thread, Some(&id))?)?[0]["integration"]["status"], "integrated");
        assert_eq!(db.queue_integration_retry(&thread, &id, None)?, Action::Conflict);
        let key = format!("\0worker:integration-retry-{cursor}");
        let notice: String = db.read(|conn| Ok(conn.query_row(
            "SELECT text FROM external_events WHERE thread_id = ?1 AND event_key = ?2",
            params![thread, key], |row| row.get(0),
        )?))?;
        assert_eq!(serde_json::from_str::<Value>(&notice)?["status"], "integration_integrated");
        Ok(())
    }

    #[test]
    fn unanswered_worker_approval_reminds_once_after_ten_minutes_across_restart() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Overdue")?.id;
        db.admit(&thread, "request", "Check")?;
        db.delegate(&thread, "fixture", &json!({"instruction":"Check"}), 1)?;
        let job = db.active_workers()?.pop().unwrap();
        let card = |id: &str| EventBody::WorkerPrompt {
            job_id: job.id.clone(), prompt_id: id.into(), kind: PromptKind::Approval,
            text: "Run command".into(), approval_choices: None,
        };
        db.checkpoint_worker(&job, None, &[card("waiting"), card("closed"),
            EventBody::PromptClosed { prompt_id: "closed".into() }])?;
        let opened: i64 = db.read(|conn| Ok(conn.query_row(
            "SELECT opened_at_ms FROM worker_prompts WHERE id = 'waiting'", [], |row| row.get(0))?))?;
        assert!(!db.remind_worker_prompts(opened + 599_999)?);
        assert!(db.remind_worker_prompts(opened + 600_000)?);
        drop(db);
        let db = Store::open(&path)?;
        assert!(!db.remind_worker_prompts(opened + 1_200_000)?);
        let notice = completion_notification(&db, &thread, "reminder:waiting")?;
        assert_eq!(notice["status"], "prompt_overdue");
        assert_eq!(notice["prompt_id"], "waiting");
        assert!(matches!(serde_json::from_value::<EventBody>(notice)?, EventBody::WorkerEvent { .. }));
        assert!(completion_notification(&db, &thread, "reminder:closed").is_err());
        Ok(())
    }

    #[test]
    fn automatic_promotion_hides_a_job_linked_to_an_open_todo() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Integration")?.id;
        let todo = db.todo_add(&thread, "Related work")?;
        db.admit(&thread, "save", "Save work")?;
        let (id, _) = db.delegate(&thread, "project", &json!({"instruction":"save", "refs":[todo]}), 4)?;
        let job = db.active_workers()?.pop().unwrap();
        assert_eq!(db.open_work(&thread)?["jobs"][0]["id"], id);
        let remote = json!({"integration":{"status":"integrated", "after":3}}).to_string();
        db.checkpoint_worker(&job, Some(&remote), &[])?;
        assert_eq!(db.open_work(&thread)?["jobs"], json!([]));
        db.finish_worker(&job, "completed", "", None, None, None)?;
        let work = db.open_work(&thread)?;
        assert_eq!(work["todos"][0]["id"], todo);
        assert_eq!(work["jobs"], json!([]));
        assert_eq!(serde_json::to_value(db.worker_status(&thread, Some(&id))?)?[0]["status"], "completed");
        Ok(())
    }

    #[test]
    fn manual_promotion_reconciles_only_the_observed_stopped_checkpoint() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Integration")?.id;
        db.admit(&thread, "save", "Save work")?;
        let stopped = json!({"host":"host", "job":"remote-job",
            "integration":{"status":"stopped", "after":3, "reason":"Dirty checkout"}}).to_string();
        let mut ids = Vec::new();
        for instruction in ["manually integrated", "retry queued"] {
            let (id, _) = db.delegate(&thread, "project", &json!({"instruction":instruction}), 4)?;
            let job = db.active_workers()?.pop().unwrap();
            db.checkpoint_worker(&job, Some(&stopped), &[])?;
            db.finish_worker(&job, "failed", "", Some(("host", "remote-job")), None, None)?;
            ids.push(id);
        }
        let [manual, retrying] = ids.as_slice() else { unreachable!() };
        let previous = db.stopped_integration(&thread, manual)?.unwrap();
        let retry_previous = db.stopped_integration(&thread, retrying)?.unwrap();
        assert!(matches!(db.queue_integration_retry(&thread, retrying, Some(3))?, Action::Accepted(_)));
        let event = fuzukue_server_protocol::IntegrationEvent {
            kind: "integration.outcome".into(), event_id: "promotion-4".into(),
            cursor: 4, integration_id: "promotion".into(), job_id: "remote-job".into(),
            attempt: 1, outcome: Some("promoted".into()), summary: "Result is already integrated.".into(),
            base: None, candidate: None, result: None, test_log: None, bundle_id: None,
        };
        assert!(!db.reconcile_stopped_integration(&thread, retrying, &retry_previous, &event)?);
        assert!(db.reconcile_stopped_integration(&thread, manual, &previous, &event)?);
        assert!(!db.reconcile_stopped_integration(&thread, manual, &previous, &event)?);
        assert!(db.integrated_job_cursor(&thread, manual)?.is_some());
        let work = db.open_work(&thread)?;
        assert_eq!(work["jobs"].as_array().unwrap().len(), 1);
        assert_eq!(work["jobs"][0]["id"], retrying.as_str());
        assert_eq!(work["jobs"][0]["integration"]["status"], "pending");
        let history = serde_json::to_value(db.worker_status(&thread, Some(manual))?)?;
        assert_eq!(history[0]["integration"]["status"], "integrated");
        assert_eq!(history[0]["integration"]["after"], 4);
        Ok(())
    }

    #[test]
    fn draft_survives_restart_and_starts_with_current_permissions() -> Result<()> {
        use fuzukue_server_protocol::PermissionMode;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Draft")?.id;
        db.set_permission_mode(&thread, PermissionMode::AllowAll)?;
        db.admit(&thread, "save", "Save work")?;
        let turn = db.active_turn(&thread)?.unwrap();
        let todo = db.todo_add(&thread, "Work")?;
        let spec = json!({"instruction": "work", "closes": [todo]});
        let (id, created) = db.delegate_with_start(&thread, "project", &spec, 4, false, None)?;
        assert!(created);
        assert!(db.pending_work(&Default::default(), &Default::default())?.worker.is_none());
        assert_eq!(
            db.delegate_with_start(&thread, "project", &spec, 4, false, None)?,
            (id.clone(), false),
        );
        assert!(db.delegate_with_start(&thread, "project", &spec, 4, true, None).is_err());
        assert_eq!(serde_json::to_value(db.worker_status(&thread, None)?)?[0]["status"], "draft");
        assert!(db.active_workers()?.is_empty());
        let open_work = db.open_work(&thread)?;
        assert_eq!(open_work["jobs"][0], json!({
            "id": id, "text": "work", "state": "draft", "workspace": "project",
            "todo_ids": [todo], "open": true,
        }));
        assert_eq!(open_work["todos"][0]["state"], "todo");
        assert_eq!(db.todo_list(&thread, false)?[0].draft_job_ids, vec![id.clone()]);
        db.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
        db.set_permission_mode(&thread, PermissionMode::Confirm)?;
        drop(db);
        let db = Store::open(&path)?;
        assert!(db.active_workers()?.is_empty());
        assert_eq!(serde_json::to_value(db.worker_status(&thread, None)?)?[0]["status"], "draft");
        db.admit(&thread, "start", "Start work")?;
        let origin = db.active_turn(&thread)?.unwrap().cursor;
        assert!(db.start_draft("other", &id, origin).is_err());
        assert!(db.start_draft(&thread, &id, turn.cursor).is_err());
        db.start_draft(&thread, &id, origin)?;
        assert!(db.pending_work(&Default::default(), &Default::default())?.worker.is_some());
        assert!(db.start_draft(&thread, &id, origin).is_err());
        let job = db.active_workers()?.pop().unwrap();
        assert_eq!(db.worker_origin(&job)?.permission_mode, PermissionMode::Confirm);
        assert_eq!(serde_json::to_value(db.worker_status(&thread, None)?)?[0]["status"], "queued");
        let todos = db.todo_list(&thread, false)?;
        assert_eq!(todos[0].state, "doing");
        assert!(todos[0].draft_job_ids.is_empty());
        Ok(())
    }

    #[test]
    fn draft_migration_preserves_legacy_queued_jobs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Legacy queue")?.id;
        db.admit(&thread, "queue", "Queue work")?;
        let (id, _) = db.delegate(&thread, "project", &json!({"instruction": "work"}), 4)?;
        db.write(|tx| {
            tx.execute_batch("DROP TABLE worker_job_drafts; PRAGMA user_version = 14;")?;
            Ok(())
        })?;
        drop(db);

        let db = Store::open(&path)?;
        assert_eq!(db.active_workers()?[0].id, id);
        assert_eq!(db.open_work(&thread)?["jobs"][0]["state"], "queued");
        let version = db.read(|conn| Ok(conn.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?))?;
        assert_eq!(version, i64::from(crate::store::SCHEMA_VERSION));
        Ok(())
    }

    #[test]
    fn cancelled_draft_never_becomes_active() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Draft")?.id;
        db.admit(&thread, "save", "Save")?;
        let (id, _) = db.delegate_with_start(&thread, "project", &json!({"instruction":"work"}), 4, false, None)?;
        db.cancel_worker(&thread, &id)?;
        assert!(db.active_workers()?.is_empty());
        assert!(db.open_work(&thread)?["jobs"].as_array().unwrap().is_empty());
        assert_eq!(serde_json::to_value(db.worker_status(&thread, None)?)?[0]["status"], "cancelled");
        let origin = db.active_turn(&thread)?.unwrap().cursor;
        assert!(db.start_draft(&thread, &id, origin).is_err());
        Ok(())
    }

    #[test]
    fn worker_progress_replays_after_cursor_and_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Parent")?.id;
        db.admit(&thread, "go", "Work")?;
        let (id, _) = db.delegate(&thread, "project", &json!({"instruction":"work"}), 1)?;
        let job = db.active_workers()?.into_iter().find(|job| job.id == id).unwrap();
        let before = db.events_after(&thread, 0)?.last().unwrap().cursor;
        let event = EventBody::Progress {
            text: "Checking (2/3)".into(),
            worker_report: Some(fuzukue_server_protocol::WorkerReport::Milestone {
                job_id: id, event_id: "m1".into(), message: "Checking".into(), step: Some(2), total: Some(3),
            }),
        };
        db.checkpoint_worker(&job, Some(r#"{"reports":["m1"]}"#), &[event])?;
        drop(db);
        let db = Store::open(&path)?;
        let replay = db.events_after(&thread, before)?;
        assert_eq!(replay.len(), 1);
        assert!(matches!(&replay[0].body, EventBody::Progress {
            worker_report: Some(fuzukue_server_protocol::WorkerReport::Milestone { event_id, .. }), ..
        } if event_id == "m1"));
        assert!(db.events_after(&thread, replay[0].cursor)?.is_empty());
        Ok(())
    }

    #[test]
    fn todo_closes_on_first_worker_result_and_survives_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Parent")?.id;
        let other = db.create("Other")?.id;
        db.admit(&thread, "go", "Work on TODOs")?;
        let todo = db.todo_add(&thread, "Repair")?;
        let related = db.todo_add(&thread, "Related work")?;
        let foreign = db.todo_add(&other, "Different thread")?;
        assert!(db.delegate(&thread, "project", &json!({"closes":[todo], "refs":[foreign]}), 2).is_err());
        assert!(db.active_workers()?.is_empty());
        assert_eq!(db.todo_list(&thread, false)?[0].state, "todo");

        let first_spec = json!({"instruction":"first", "closes":[todo, todo], "refs":[related]});
        let (first, _) = db.delegate(&thread, "project", &first_spec, 2)?;
        assert_eq!(db.delegate(&thread, "project", &first_spec, 2)?, (first.clone(), false));
        let (second, _) = db.delegate(&thread, "project", &json!({"instruction":"second"}), 2)?;
        // Existing databases can contain multiple closing links from before the queue-time guard.
        db.write(|tx| todos::link_worker(tx, &thread, &second, &json!({"closes":[todo]})))?;
        let changed = WorkerOutcome { kind: AgentOutcome::Changed, snapshot: Some("snapshot-fixture".into()) };
        let workers = db.active_workers()?;
        let first_job = workers.iter().find(|job| job.id == first).unwrap();
        let second_job = workers.iter().find(|job| job.id == second).unwrap();
        let queued = db.todo_list(&thread, true)?;
        assert_eq!(queued[0].state, "doing");
        assert_eq!(queued[1].state, "doing");
        assert!(queued[0].evidence.as_deref().unwrap().contains(second.as_str()));
        db.finish_worker(first_job, "failed", "Fixed the first part", None, None, Some(&changed))?;
        assert_eq!(db.todo_list(&thread, false)?[0].state, "doing");
        assert_eq!(completion_notification(&db, &thread, &first)?["completed_todo_ids"], json!([todo]));
        drop(db);

        let db = Store::open(&path)?;
        db.finish_worker(second_job, "completed", "Fixed the second part", None, None, Some(&changed))?;
        let todos = db.todo_list(&thread, true)?;
        assert_eq!(todos[0].state, "done");
        assert_eq!(todos[1].state, "todo");
        let notification = completion_notification(&db, &thread, &first)?;
        assert_eq!(notification["worker_outcome"], "unreported");
        assert!(notification["text"].as_str().unwrap().contains("The worker did not report an outcome."));
        let evidence = todos[0].evidence.as_deref().unwrap();
        for detail in [first.as_str(), second.as_str(), "snapshot-fixture", "Fixed the first part"] {
            assert!(evidence.contains(detail), "Missing {detail} in {evidence}");
        }
        db.rollback_completed_todo(&thread, todo, "todo", &first)?;
        assert!(!db.finish_worker(second_job, "completed", "Repeated completion", None, None, Some(&changed))?);
        assert_eq!(db.todo_list(&thread, true)?[0].state, "todo");
        assert!(db.todo_list(&thread, true)?[0].evidence.is_none());
        assert_eq!(completion_notification(&db, &thread, &first)?, notification);
        Ok(())
    }

    #[test]
    fn completed_closes_can_be_reopened_but_blocked_results_remain_open() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Parent")?.id;
        db.admit(&thread, "go", "Work on TODOs")?;

        for kind in [None, Some(AgentOutcome::NoChange), Some(AgentOutcome::Blocked)] {
            let todo = db.todo_add(&thread, "Review worker result")?;
            let (job_id, _) = db.delegate(&thread, "project", &json!({"closes":[todo]}), 1)?;
            let job = db.active_workers()?.pop().unwrap();
            let outcome = kind.map(|kind| WorkerOutcome { kind, snapshot: None });
            db.finish_worker(&job, "completed", "Result for the desk to review", None, None, outcome.as_ref())?;
            if kind == Some(AgentOutcome::Blocked) {
                assert!(db.todo_list(&thread, false)?.iter().any(|item| item.id == todo));
                assert!(completion_notification(&db, &thread, &job_id)?.get("completed_todo_ids").is_none());
                continue;
            }
            assert!(db.todo_list(&thread, false)?.iter().all(|item| item.id != todo));
            assert_eq!(completion_notification(&db, &thread, &job_id)?["completed_todo_ids"], json!([todo]));

            assert!(db.rollback_completed_todo(&thread, todo, "doing", &job_id).is_err());
            db.rollback_completed_todo(&thread, todo, "todo", &job_id)?;
            assert!(!db.finish_worker(&job, "completed", "Repeated signal", None, None, outcome.as_ref())?);
            let todos = db.todo_list(&thread, false)?;
            let reopened = todos.iter().find(|item| item.id == todo).unwrap();
            assert_eq!(reopened.state, "todo");
            assert!(reopened.evidence.is_none());
        }
        Ok(())
    }

    #[test]
    fn desk_rollback_preserves_a_later_manual_completion() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Parent")?.id;
        db.admit(&thread, "go", "Work on TODOs")?;
        let todo = db.todo_add(&thread, "Review this result")?;
        let (job_id, _) = db.delegate(&thread, "project", &json!({"closes":[todo]}), 1)?;
        let job = db.active_workers()?.pop().unwrap();
        db.finish_worker(&job, "completed", "", None, None, None)?;
        db.todo_state(&thread, todo, "done", Some("Manually verified"))?;

        assert!(db.rollback_completed_todo(&thread, todo, "todo", &job_id).is_err());
        let todos = db.todo_list(&thread, true)?;
        assert_eq!(todos[0].state, "done");
        assert_eq!(todos[0].evidence.as_deref(), Some("Manually verified"));
        Ok(())
    }

    #[test]
    fn failures_without_a_worker_result_leave_todos_open_for_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Parent")?.id;
        db.admit(&thread, "go", "Work on TODOs")?;
        let blocked = WorkerOutcome { kind: AgentOutcome::Blocked, snapshot: None };
        for (report, reached_toryo) in [
            ("Input capture failed", false),
            ("Toryo could not start the worker sandbox", true),
            ("Toryo ended with Interrupted", true),
        ] {
            let todo = db.todo_add(&thread, "Retry failed work")?;
            let (job_id, _) = db.delegate(&thread, "project", &json!({"closes":[todo]}), 1)?;
            let job = db.active_workers()?.pop().unwrap();
            assert_eq!(db.todo_list(&thread, false)?[0].state, "doing");
            if reached_toryo {
                let checkpoint = json!({
                    "host": "host", "job": "remote-job", "reported_outcome": "unreported",
                });
                db.checkpoint_worker(&job, Some(&checkpoint.to_string()), &[])?;
            }
            db.finish_worker(
                &job,
                "failed",
                report,
                reached_toryo.then_some(("host", "remote-job")),
                None,
                reached_toryo.then_some(&blocked),
            )?;

            let todos = db.todo_list(&thread, false)?;
            assert_eq!(todos[0].id, todo);
            assert_eq!(todos[0].state, "todo");
            let evidence = todos[0].evidence.as_deref().unwrap();
            for detail in [job_id.as_str(), "failed", report] {
                assert!(evidence.contains(detail), "Missing {detail} in {evidence}");
            }
            let notice = completion_notification(&db, &thread, &job_id)?;
            assert_eq!(notice["worker_outcome"], "unreported");
            assert!(notice.get("completed_todo_ids").is_none());

            let retry_spec = json!({"instruction":"Retry", "closes":[todo]});
            let (retry_id, _) = db.delegate(&thread, "project", &retry_spec, 1)?;
            let retry = db.active_workers()?.pop().unwrap();
            db.checkpoint_worker(&retry, Some(r#"{"reported_outcome":"succeeded"}"#), &[])?;
            db.finish_worker(&retry, "completed", "Retry finished", None, None, None)?;
            assert!(db.todo_list(&thread, false)?.is_empty());
            let todos = db.todo_list(&thread, true)?;
            let closed = todos.iter().find(|item| item.id == todo).unwrap();
            assert_eq!(closed.state, "done");
            assert!(closed.evidence.as_deref().unwrap().contains(report));
            let notice = completion_notification(&db, &thread, &retry_id)?;
            assert_eq!(notice["worker_outcome"], "succeeded");
            assert_eq!(notice["completed_todo_ids"], json!([todo]));
        }
        Ok(())
    }

    #[test]
    fn integration_failure_keeps_implementation_evidence_but_partial_outputs_stay_open() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Parent")?.id;
        db.admit(&thread, "go", "Work on TODOs")?;
        for checkpoint in [
            json!({"reported_outcome":"succeeded", "integration":{"status":"pending"}}),
            json!({"reported_outcome":"succeeded", "integration":{"status":"stopped"}}),
            json!({"reported_outcome":"failed"}),
            json!({"reported_outcome":"unreported", "has_saved_worker_output":true}),
        ] {
            let todo = db.todo_add(&thread, "Failed work")?;
            let (job_id, _) = db.delegate(&thread, "project", &json!({"closes":[todo]}), 1)?;
            let job = db.active_workers()?.pop().unwrap();
            db.checkpoint_worker(&job, Some(&checkpoint.to_string()), &[])?;
            db.finish_worker(&job, "failed", "Job finished with an error", None, None, None)?;
            let todos = db.todo_list(&thread, true)?;
            let item = todos.iter().find(|item| item.id == todo).unwrap();
            let delivered = checkpoint["reported_outcome"] == "succeeded";
            assert_eq!(item.state, if delivered { "done" } else { "todo" });
            let evidence = item.evidence.as_deref().unwrap();
            for detail in [job_id.as_str(), "failed", "Job finished with an error"] {
                assert!(evidence.contains(detail), "Missing {detail} in {evidence}");
            }
            assert_eq!(completion_notification(&db, &thread, &job_id)?["completed_todo_ids"],
                if delivered { json!([todo]) } else { Value::Null });
        }
        Ok(())
    }

    #[test]
    fn user_cancellation_and_manual_state_changes_prevent_auto_completion() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Parent")?.id;
        db.admit(&thread, "go", "Work on TODOs")?;
        let changed = WorkerOutcome { kind: AgentOutcome::Changed, snapshot: Some("snapshot-fixture".into()) };
        for (status, user_cancelled, expected) in [
            ("failed", false, "done"),
            ("cancelled", false, "todo"),
            ("interrupted", false, "todo"),
            ("cancelled", true, "todo"),
        ] {
            let id = db.todo_add(&thread, status)?;
            let (job_id, _) = db.delegate(&thread, "project", &json!({"closes":[id]}), 2)?;
            let job = db.active_workers()?.pop().unwrap();
            if user_cancelled {
                db.cancel_worker(&thread, &job_id)?;
            }
            db.finish_worker(&job, status, "", None, None, Some(&changed))?;
            let todos = db.todo_list(&thread, true)?;
            let todo = todos.iter().find(|todo| todo.id == id).unwrap();
            assert_eq!(todo.state, expected);
            assert!(todo.evidence.as_deref().unwrap().contains(status));
            assert_eq!(completion_notification(&db, &thread, &job_id)?.get("completed_todo_ids").is_none(), expected != "done");
        }

        let manual = db.todo_add(&thread, "Manual decision")?;
        let verified = db.todo_add(&thread, "Manually verified result")?;
        db.delegate(&thread, "project", &json!({"closes":[manual, verified]}), 2)?;
        let job = db.active_workers()?.pop().unwrap();
        db.todo_state(&thread, manual, "done", Some("Manually verified"))?;
        db.todo_state(&thread, manual, "todo", None)?;
        db.todo_state(&thread, verified, "done", Some("Independent verification"))?;
        db.finish_worker(&job, "completed", "Late completion", None, None, Some(&changed))?;
        let todos = db.todo_list(&thread, true)?;
        let todo = todos.iter().find(|todo| todo.id == manual).unwrap();
        assert_eq!(todo.state, "todo");
        assert!(todo.evidence.is_none());
        let todo = todos.iter().find(|todo| todo.id == verified).unwrap();
        assert_eq!(todo.state, "done");
        assert_eq!(todo.evidence.as_deref(), Some("Independent verification"));
        assert!(completion_notification(&db, &thread, &job.id)?.get("completed_todo_ids").is_none());
        Ok(())
    }

    #[test]
    fn jobs_and_all_notifications_survive_busy_desk_and_reopen() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("conversation.sqlite3");
        let db = Store::open(&path)?;
        let thread = db.create("Parent")?.id;
        let unrelated = db.create("Other")?.id;
        assert_eq!(
            db.admit(&thread, "go", "Delegate several jobs")?,
            Admission::New(1)
        );
        let first = db.delegate(&thread, "project", &json!({"instruction":"First"}), 3)?;
        assert_eq!(
            db.delegate(&thread, "project", &json!({"instruction":"First"}), 3)?,
            (first.0.clone(), false)
        );
        for task in ["Second", "Third"] {
            assert!(
                db.delegate(&thread, "project", &json!({"instruction":task}), 3)?
                    .1
            );
        }
        assert!(
            db.delegate(&thread, "project", &json!({"instruction":"Fourth"}), 3)
                .is_err()
        );
        assert!(db.worker_status(&unrelated, Some(&first.0))?.is_empty());
        assert_eq!(db.open_work(&thread)?["jobs"].as_array().unwrap().len(), 3);
        assert!(db.open_work(&unrelated)?["jobs"].as_array().unwrap().is_empty());
        let turn = db.active_turns()?.pop().unwrap();
        db.checkpoint(
            &turn,
            None,
            None,
            &[EventBody::TurnFinished {
                outcome: "completed".into(),
            }],
        )?;

        assert!(matches!(
            db.admit(&thread, "chat", "Another message")?,
            Admission::New(_)
        ));
        let active = db.active_workers()?;
        let job = active.iter().find(|job| job.id == first.0).unwrap();
        db.checkpoint_worker(
            job,
            Some(r#"{"after":4}"#),
            &[EventBody::WorkerPrompt {
                job_id: job.id.clone(), kind: PromptKind::Question, approval_choices: None,
                prompt_id: "worker-question".into(),
                text: "Which option?".into(),
            }],
        )?;
        let mut controls = db.subscribe_worker_controls();
        assert!(matches!(
            db.answer(&unrelated, "worker-question", "wrong thread")?,
            Action::Conflict
        ));
        assert!(matches!(
            db.approve(&thread, "worker-question", true)?,
            Action::Conflict
        ));
        assert!(controls.try_recv().is_err());
        assert!(matches!(
            db.answer_worker(&thread, "worker-question", "The first")?,
            Action::Accepted(_)
        ));
        assert!(matches!(
            db.answer_worker(&thread, "worker-question", "again")?,
            Action::Conflict
        ));
        assert_eq!(controls.try_recv()?, job.id);
        assert!(controls.try_recv().is_err());
        drop(db);

        let db = Store::open(&path)?;
        assert_eq!(db.active_workers()?.len(), 3);
        assert_eq!(
            db.active_workers()?
                .into_iter()
                .find(|job| job.id == first.0)
                .unwrap()
                .remote
                .as_deref(),
            Some(r#"{"after":4}"#)
        );
        for job in &active {
            db.finish_worker(
                job,
                "completed",
                "synthetic report",
                Some(("host", &job.id)),
                None,
                None,
            )?;
            db.finish_worker(
                job,
                "completed",
                "synthetic report",
                Some(("host", &job.id)),
                None,
                None,
            )?;
        }
        assert!(db.open_work(&thread)?["jobs"].as_array().unwrap().is_empty());
        assert_eq!(db.worker_status(&thread, None)?.len(), 3);
        assert!(!db.admit_external_events()?);
        let turn = db.active_turns()?.pop().unwrap();
        assert_eq!(turn.text, "Another message");
        db.checkpoint(
            &turn,
            None,
            None,
            &[EventBody::TurnFinished {
                outcome: "completed".into(),
            }],
        )?;
        drop(db);

        let mut ids = std::collections::HashSet::new();
        for status in ["needs_answer", "completed", "completed", "completed"] {
            let db = Store::open(&path)?;
            assert!(db.admit_external_events()?);
            assert!(!db.admit_external_events()?);
            let turn = db.active_turns()?.pop().unwrap();
            assert_eq!(turn.source(), "worker_event");
            assert!(ids.insert(turn.request_id.clone()));
            assert_eq!(serde_json::from_str::<Value>(&turn.text)?["status"], status);
            db.checkpoint(
                &turn,
                None,
                None,
                &[EventBody::TurnFinished {
                    outcome: "completed".into(),
                }],
            )?;
        }
        let db = Store::open(&path)?;
        assert!(!db.admit_external_events()?);
        let events = db.get(&thread)?.unwrap().events;
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event.body, EventBody::ResultLinked { .. }))
                .count(),
            3
        );
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn directory_auto_approval_is_atomic_and_preserves_denial() -> Result<()> {
    use fuzukue_server_protocol::PermissionMode;

    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("db"))?;
    for scenario in ["resume", "denied", "cancelled"] {
        let thread = db.create_with_permission(scenario, PermissionMode::Confirm)?.id;
        db.admit(&thread, "request", "Work in the folder")?;
        let turn = db.active_turn(&thread)?.unwrap();
        db.delegate(&thread, "project", &serde_json::json!({"instruction":"Work"}), 1)?;
        let job = db.active_workers()?.into_iter().find(|j| j.thread_id == thread).unwrap();
        let card = format!("directory-Writable-{scenario}");
        db.checkpoint_worker(&job, None, &[EventBody::WorkerPrompt {
            job_id: job.id.clone(), kind: PromptKind::Approval, approval_choices: None,
            prompt_id: card.clone(), text: "Review".into(),
        }])?;
        if scenario == "denied" {
            assert!(matches!(db.approve(&thread, &card, false)?, Action::Accepted(_)));
        }
        if scenario == "cancelled" {
            db.cancel_worker(&thread, &job.id)?;
        }
        db.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
        let commit = |generation| db.checkpoint_directory_job(&job, generation, "{}", EventBody::AutoApproved {
            prompt_id: Some(format!("auto-{card}")), text: "One offline job".into(),
        });
        assert!(!commit(db.worker_permission(&job, "")?.1)?);
        db.set_permission_mode(&thread, PermissionMode::AllowAll)?;
        let old = db.worker_permission(&job, "")?.1;
        db.set_permission_mode(&thread, PermissionMode::AcceptEdits)?;
        db.set_permission_mode(&thread, PermissionMode::AllowAll)?;
        assert!(!commit(old)?);
        let generation = db.worker_permission(&job, "")?.1;
        assert_eq!(commit(generation)?, scenario == "resume");
        assert!(!commit(generation)?);
        if scenario == "resume" {
            assert_eq!(db.pending_directory_card(&job.id)?, None);
            assert_eq!(db.approve(&thread, &card, true)?, Action::Conflict);
            assert!(db.prompt_decision(&turn, &card)?.is_none());
        } else {
            assert_eq!(db.directory_permission(&job)?, None);
        }
        assert_eq!(db.get(&thread)?.unwrap().events.iter()
            .filter(|event| matches!(event.body, EventBody::AutoApproved { .. })).count(),
            usize::from(scenario == "resume"));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn plan_only_accepts_a_read_only_directory_before_submission() -> Result<()> {
    use fuzukue_server_protocol::PermissionMode;

    let dir = tempfile::tempdir()?;
    let db = Store::open(&dir.path().join("permissions.sqlite3"))?;
    let thread = db.create("Review a folder")?.id;
    db.set_permission_mode(&thread, PermissionMode::Plan)?;
    db.admit(&thread, "message", "Inspect this folder")?;
    db.delegate(&thread, "project", &serde_json::json!({"instruction":"Inspect"}), 4)?;
    let job = db.active_workers()?.pop().unwrap();
    let decide = |prompt: &str, remote: Option<&str>| -> Result<Action> {
        db.checkpoint_worker(&job, remote, &[EventBody::WorkerPrompt {
            job_id: job.id.clone(), kind: PromptKind::Approval, approval_choices: None,
            prompt_id: prompt.into(), text: "Review".into(),
        }])?;
        db.approve(&thread, prompt, true)
    };
    assert_eq!(decide("directory-Writable-stale", None)?, Action::Conflict);
    assert!(matches!(decide("directory-ReadOnly-review", None)?, Action::Accepted(_)));
    assert_eq!(decide("directory-ReadOnly-spoof", Some("{}"))?, Action::Conflict);
    Ok(())
}

#[cfg(test)]
#[test]
fn worker_and_event_turn_use_current_permission_selection() -> Result<()> {
    use fuzukue_server_protocol::PermissionMode;
    use serde_json::json;

    let dir = tempfile::tempdir()?;
    let path = dir.path().join("permissions.sqlite3");
    let db = Store::open(&path)?;
    let thread = db.create("Permissions")?.id;
    assert_eq!(db.get(&thread)?.unwrap().permission_mode, PermissionMode::AcceptEdits);
    assert!(matches!(db.set_permission_mode(&thread, PermissionMode::AllowAll)?, Action::Accepted(_)));
    db.admit(&thread, "message", "Delegate this")?;
    let turn = db.active_turn(&thread)?.unwrap();
    assert_eq!(turn.permission_mode, PermissionMode::AllowAll);
    assert_eq!(db.set_permission_mode(&thread, PermissionMode::Confirm)?, Action::Conflict);
    db.delegate(&thread, "project", &json!({"instruction":"Check permission"}), 4)?;
    db.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
    assert!(matches!(db.set_permission_mode(&thread, PermissionMode::Confirm)?, Action::Accepted(_)));
    drop(db);

    let db = Store::open(&path)?;
    let job = db.active_workers()?.pop().unwrap();
    db.checkpoint_worker(&job, None, &[EventBody::WorkerPrompt {
        job_id: job.id.clone(), kind: PromptKind::Approval, approval_choices: None,
        prompt_id: "approval".into(), text: "Run command".into(),
    }])?;
    let (mode, generation, current) = db.worker_permission(&job, "approval")?;
    assert_eq!(mode, PermissionMode::Confirm);
    assert!(current);
    assert!(matches!(db.approve(&thread, "approval", true)?, Action::Accepted(_)));
    db.set_permission_mode(&thread, PermissionMode::AllowAll)?;
    assert_eq!(db.worker_permission(&job, "approval")?.0, PermissionMode::AllowAll);
    db.set_permission_mode(&thread, PermissionMode::Confirm)?;
    assert!(!db.checkpoint_worker_at_permission(&job, Some("stale"), &[], Some(generation))?);
    assert!(db.active_workers()?[0].remote.is_none());
    assert!(!db.worker_permission(&job, "approval")?.2);
    assert_eq!(db.approve(&thread, "approval", true)?, Action::Conflict);
    db.checkpoint_worker(&job, None, &[EventBody::WorkerPrompt {
        job_id: job.id.clone(), kind: PromptKind::Question, approval_choices: None,
        prompt_id: "question".into(), text: "Which option?".into(),
    }])?;
    assert!(db.admit_external_events()?);
    let automatic_turn = db.active_turn(&thread)?.unwrap();
    assert_eq!(automatic_turn.source(), "worker_event");
    assert_eq!(automatic_turn.permission_mode, PermissionMode::Confirm);
    Ok(())
}
