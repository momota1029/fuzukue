//! Persistent, thread-scoped work items.
use super::Store;
use anyhow::{ensure, Result};
use fuzukue_server_protocol::{LiteratureReviewTodo, MAX_LITERATURE_REVIEW_TODOS};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::Serialize;
use serde_json::Value;

#[cfg(all(unix, feature = "dev-todo-complete"))]
pub(crate) mod complete;

#[derive(Debug, Serialize)]
pub(crate) struct Todo {
    pub id: i64,
    pub text: String,
    pub state: String,
    pub evidence: Option<String>,
    pub spec: String,
    pub waiting: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub draft_job_ids: Vec<String>,
}

pub(crate) struct TodoWithReports {
    pub todo: Todo,
    pub reports: Vec<(String, String)>,
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE thread_todos (
            id INTEGER PRIMARY KEY,
            thread_id TEXT NOT NULL REFERENCES threads(id),
            text TEXT NOT NULL,
            state TEXT NOT NULL DEFAULT 'todo' CHECK(state IN ('todo','doing','done')),
            evidence TEXT
        );
        CREATE INDEX open_thread_todos ON thread_todos(thread_id, id) WHERE state != 'done';
        PRAGMA user_version = 10;",
    )?;
    Ok(())
}

pub(super) fn init_literature_reviews(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS literature_review_todos (
            thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
            key TEXT NOT NULL,
            PRIMARY KEY(thread_id, key)
        );",
    )?;
    Ok(())
}

pub(super) fn init_worker_links(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS todo_worker_jobs (
            job_id TEXT NOT NULL REFERENCES worker_jobs(id) ON DELETE CASCADE,
            todo_id INTEGER NOT NULL REFERENCES thread_todos(id) ON DELETE CASCADE,
            closes INTEGER NOT NULL,
            eligible INTEGER NOT NULL DEFAULT 1,
            evidence TEXT NOT NULL,
            PRIMARY KEY(job_id, todo_id)
        );
        CREATE INDEX IF NOT EXISTS todo_worker_jobs_by_todo
        ON todo_worker_jobs(todo_id);",
    )?;
    Ok(())
}

// Drafts have no persisted links until they start.
const ACTIVE_JOB: &str = "EXISTS (
    SELECT 1 FROM todo_worker_jobs link JOIN worker_jobs job ON job.id = link.job_id
    WHERE link.todo_id = todo.id AND job.outcome IS NULL AND NOT job.cancelled
)";

// Both the desk and the UI must still see a closed item with active work.
const VISIBLE_TODOS: &str = "WITH visible_todos AS (
    SELECT id FROM thread_todos WHERE thread_id = ?1 AND state != 'done'
    UNION
    SELECT link.todo_id FROM worker_jobs job JOIN todo_worker_jobs link ON link.job_id = job.id
    WHERE job.thread_id = ?1 AND job.outcome IS NULL AND NOT job.cancelled
)";

pub(super) fn migrate_derived_state(tx: &Transaction<'_>) -> Result<()> {
    // Active items also use a todo base state so they become todo when their last job ends.
    tx.execute("UPDATE thread_todos SET state = 'todo' WHERE state = 'doing'", [])?;
    Ok(())
}

pub(super) fn check_ready_to_close(tx: &Transaction<'_>, thread: &str, spec: &Value) -> Result<()> {
    let Some(closes) = spec.get("closes") else { return Ok(()) };
    let ids: Vec<i64> = serde_json::from_value(closes.clone())?;
    let mut ready = tx.prepare_cached(
        "SELECT EXISTS (
            SELECT 1 FROM thread_todos todo
            WHERE todo.thread_id = ?1 AND todo.id = ?2 AND todo.state = 'todo' AND NOT todo.waiting
            AND (?3 OR NOT EXISTS (
                SELECT 1 FROM todo_worker_jobs link JOIN worker_jobs job ON job.id = link.job_id
                WHERE link.todo_id = todo.id AND job.outcome IS NULL
            ))
            AND (?3 OR NOT EXISTS (
                SELECT 1 FROM worker_job_drafts draft JOIN worker_jobs job ON job.id = draft.job_id
                WHERE job.thread_id = todo.thread_id AND job.outcome IS NULL AND draft.start_origin IS NULL
                AND (EXISTS (SELECT 1 FROM json_each(job.spec, '$.closes') WHERE value = todo.id)
                     OR EXISTS (SELECT 1 FROM json_each(job.spec, '$.refs') WHERE value = todo.id))
            ))
        )",
    )?;
    for id in ids {
        ensure!(ready.query_row(params![thread, id, spec["allow_duplicate"] == true], |row| row.get::<_, bool>(0))?,
            "TODO {id} is unavailable, waiting, closed, or already linked to unfinished work");
    }
    Ok(())
}

// Completion is a signal to reconsider other authorized work. It does not
// authorize retrying the job that just stopped, even with a new instruction.
pub(super) fn check_continuation(tx: &Transaction<'_>, turn: &super::Turn, spec: &Value) -> Result<()> {
    let linked = ["closes", "refs"].into_iter()
        .flat_map(|field| spec[field].as_array().into_iter().flatten())
        .filter_map(Value::as_i64).collect::<Vec<_>>();
    let steered: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM chat_steers steer JOIN events event
           ON event.thread_id = steer.thread_id AND event.cursor = steer.event_cursor
         WHERE steer.thread_id = ?1 AND steer.turn_cursor = ?2
           AND json_extract(event.body, '$.steering.confirmed') = 1)",
        params![turn.thread_id, turn.cursor], |row| row.get(0),
    )?;
    if steered {
        return Ok(());
    }
    let event: Value = serde_json::from_str(&turn.text)?;
    ensure!(event["status"] != "cancelled", "A cancellation is not authorization to start new work");
    if linked.is_empty() {
        return Ok(());
    }
    let completed = matches!(event["status"].as_str(), Some("completed" | "failed" | "interrupted"))
        || event["worker_completion"] == true;
    ensure!(completed && event["prompt_id"].is_null(), "This notification cannot start TODO work");
    let mut duplicate = tx.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM todo_worker_jobs WHERE job_id = ?1 AND todo_id = ?2)"
    )?;
    for notice in std::iter::once(&event).chain(event["also_completed"].as_array().into_iter().flatten()) {
        for id in &linked {
            ensure!(!duplicate.query_row(params![notice["job_id"].as_str(), id], |row| row.get::<_, bool>(0))?,
                "Do not retry TODO {id} from its own worker notification");
        }
    }
    Ok(())
}

pub(super) fn link_worker(
    tx: &Transaction<'_>,
    thread: &str,
    job: &str,
    spec: &Value,
) -> Result<()> {
    let queued = format!("{job}: queued");
    // If an item appears in both lists, the explicit closing relationship wins.
    for (field, closes) in [("closes", true), ("refs", false)] {
        let ids: Vec<i64> = match spec.get(field) {
            Some(ids) => serde_json::from_value(ids.clone())?,
            None => continue,
        };
        for id in ids {
            ensure!(!tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_todos WHERE thread_id = ?1 AND id = ?2 AND waiting)",
                params![thread, id], |row| row.get::<_, bool>(0),
            )?, "TODO {id} is waiting for the user");
            tx.execute(
                "UPDATE todo_worker_jobs SET eligible = 0 WHERE todo_id = ?2 AND eligible
                 AND EXISTS (SELECT 1 FROM thread_todos WHERE thread_id = ?1 AND id = ?2 AND state = 'done')",
                params![thread, id],
            )?;
            ensure!(
                tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM thread_todos WHERE thread_id = ?1 AND id = ?2)",
                    params![thread, id],
                    |row| row.get::<_, bool>(0),
                )?,
                "Unknown TODO {id} in this thread"
            );
            tx.execute(
                "INSERT INTO todo_worker_jobs(job_id, todo_id, closes, evidence) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(job_id, todo_id) DO NOTHING",
                params![job, id, closes, queued],
            )?;
            refresh_worker_evidence(tx, id, false)?;
        }
    }
    Ok(())
}

pub(super) fn finish_worker_links(
    tx: &Transaction<'_>,
    job: &str,
    completed: bool,
    evidence: &str,
) -> Result<Vec<i64>> {
    let affected = tx.prepare(
        "UPDATE todo_worker_jobs SET evidence = ?2 WHERE job_id = ?1
         RETURNING todo_id, closes, eligible",
    )?.query_map(params![job, evidence], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?, row.get::<_, bool>(2)?))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut completed_todos = Vec::new();
    for (id, closes, eligible) in affected {
        if eligible && refresh_worker_evidence(tx, id, closes && completed)? {
            completed_todos.push(id);
        }
    }
    completed_todos.sort_unstable();
    Ok(completed_todos)
}

fn refresh_worker_evidence(tx: &Transaction<'_>, id: i64, may_close: bool) -> Result<bool> {
    let updated = tx.execute(
        "UPDATE thread_todos SET state = CASE WHEN ?2 THEN 'done' ELSE state END,
         evidence = (
            SELECT group_concat(evidence, char(10)) FROM (
                SELECT evidence FROM todo_worker_jobs
                WHERE todo_id = ?1 AND eligible AND (closes OR NOT ?2) ORDER BY rowid
            )
         )
         WHERE id = ?1 AND state != 'done'",
        params![id, may_close],
    )?;
    Ok(may_close && updated == 1)
}

impl Store {
    pub(crate) fn open_work(&self, thread: &str) -> Result<serde_json::Value> {
        self.read(|conn| self.work_snapshot(conn, thread))
    }

    fn work_snapshot(&self, conn: &rusqlite::Connection, thread: &str) -> Result<serde_json::Value> {
        let mut todos = conn.prepare_cached(&format!("{VISIBLE_TODOS}
            SELECT todo.id,todo.text,
                CASE WHEN {ACTIVE_JOB} THEN 'doing' ELSE todo.state END AS display_state, todo.spec
            FROM visible_todos visible JOIN thread_todos todo ON todo.id = visible.id
            ORDER BY (display_state = 'doing') DESC, todo.id"))?;
        let todo_rows = todos.query_map([thread], |r| Ok(serde_json::json!({
            "id":r.get::<_,i64>(0)?, "text":r.get::<_,String>(1)?, "state":r.get::<_,String>(2)?,
            "spec":r.get::<_,String>(3)?
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut jobs = conn.prepare_cached(&format!(
            "{VISIBLE_TODOS}, visible_jobs AS (
                SELECT id FROM worker_jobs WHERE thread_id = ?1 AND outcome IS NULL
                UNION
                SELECT link.job_id FROM visible_todos todo JOIN todo_worker_jobs link ON link.todo_id = todo.id
                UNION
                SELECT id FROM (
                    SELECT id FROM worker_jobs WHERE thread_id = ?1
                      AND outcome IS NOT NULL
                      AND json_extract(remote, '$.integration.status') IN ('pending', 'stopped')
                    ORDER BY rowid DESC LIMIT 50
                )
             )
             SELECT job.id, json_extract(job.spec, '$.instruction'),
                    {job_state},
                    job.workspace,
                    (SELECT json_group_array(todo_id) FROM (
                        SELECT todo_id FROM todo_worker_jobs WHERE job_id = job.id
                        UNION
                        SELECT value FROM json_each(job.spec, '$.closes')
                        WHERE draft.job_id IS NOT NULL AND draft.start_origin IS NULL AND type = 'integer'
                        UNION
                        SELECT value FROM json_each(job.spec, '$.refs')
                        WHERE draft.job_id IS NOT NULL AND draft.start_origin IS NULL AND type = 'integer'
                    )),
                    job.outcome IS NULL,
                    coalesce(json_extract(job.remote, '$.input.model'), json_extract(job.remote, '$.model'), (
                        SELECT json_extract(event.body, '$.model')
                        FROM events event
                        WHERE event.thread_id = job.thread_id AND event.cursor >= job.origin
                          AND json_extract(event.body, '$.type') = 'worker_status'
                          AND json_extract(event.body, '$.job_id') = job.id
                          AND json_extract(event.body, '$.model') IS NOT NULL
                        ORDER BY event.cursor DESC LIMIT 1
                    ), json_extract(job.spec, '$.model')),
                    json_extract(job.remote, '$.overview.plan'),
                    json_extract(job.remote, '$.overview.active[#-1][1]'),
                    json_extract(job.remote, '$.overview.started_at_ms'),
                    (SELECT min(prompt.opened_at_ms) FROM worker_prompts prompt
                     WHERE prompt.job_id = job.id AND NOT prompt.closed AND prompt.kind = 'approval'),
                    job.completed_duration_ms, json_extract(job.remote, '$.integration'), job.resolves_job
             FROM visible_jobs visible JOIN worker_jobs job ON job.id = visible.id
             LEFT JOIN worker_job_drafts draft ON draft.job_id = job.id
             WHERE job.thread_id = ?1 AND json_extract(job.remote, '$.integration.status') IS NOT 'integrated'
               AND (job.outcome IS NULL OR json_extract(job.remote, '$.integration.status') IN ('pending', 'stopped'))
             ORDER BY job.rowid", job_state = super::jobs::JOB_STATE,
        ))?;
        let job_rows = jobs.query_map([thread], |r| {
            let todo_ids: Vec<i64> = serde_json::from_str(&r.get::<_, String>(4)?)
                .map_err(|err| rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(err)))?;
            let mut job = serde_json::json!({
                "id": r.get::<_, String>(0)?, "text": r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                "state": r.get::<_, String>(2)?, "workspace": r.get::<_, String>(3)?,
                "todo_ids": todo_ids, "open": r.get::<_, bool>(5)?
            });
            if matches!(job["state"].as_str(), Some("queued" | "running" | "approval")) {
                if let Some(title) = job["text"].as_str().and_then(super::jobs::worker_title) {
                    if let Some(title) = fuzukue_server_protocol::turn_tasks::public_task_label(&title) {
                        job["task_title"] = title.into();
                    }
                }
            }
            if let Some(model) = r.get::<_, Option<String>>(6)? {
                job["model"] = model.into();
            }
            if job["open"] == true {
                for (column, field) in [(7, "plan_progress"), (8, "activity")] {
                    if let Some(value) = r.get::<_, Option<String>>(column)? {
                        job[field] = serde_json::from_str(&value).map_err(|err| {
                            rusqlite::Error::FromSqlConversionFailure(
                                column, rusqlite::types::Type::Text, Box::new(err)
                            )
                        })?;
                    }
                }
            }
            for (column, field) in [(9, "started_at_ms"), (10, "approval_since_ms"), (11, "completed_duration_ms")] {
                if let Some(value) = r.get::<_, Option<i64>>(column)? {
                    job[field] = value.into();
                }
            }
            if let Some(value) = r.get::<_, Option<String>>(12)? {
                job["integration"] = super::jobs::integration_view(&value).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(12, rusqlite::types::Type::Text, Box::new(err))
                })?;
            }
            if let Some(original) = r.get::<_, Option<String>>(13)? {
                job["resolves_job"] = original.into();
            }
            Ok(job)
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        let desk = conn.prepare_cached(
            "SELECT cursor, started_at_ms, request_id, cancel_cursor IS NOT NULL,
                    json_extract(work, '$.chat_followups.items')
             FROM turns WHERE thread_id = ?1 AND finished = 0"
        )?.query_row([thread], |row| {
            let cursor = row.get::<_, i64>(0)?;
            let started_at_ms = row.get::<_, Option<i64>>(1)?;
            let request = row.get::<_, String>(2)?;
            let cancelling = row.get::<_, bool>(3)?;
            let mut desk = serde_json::json!({"cursor":cursor, "started_at_ms":started_at_ms});
            if cancelling {
                desk["cancelling"] = true.into();
            } else if let Some(entry) = self.2.lock().unwrap().get(thread).filter(|entry| {
                entry.cursor == cursor && entry.request == request
            }) {
                desk["request_id"] = request.into();
                desk["tasks"] = serde_json::to_value(&entry.tasks).expect("typed desk tasks");
            }
            desk["followups"] = serde_json::json!([]);
            if let Some(items) = row.get::<_, Option<String>>(4)? {
                desk["followups"] = serde_json::from_str(&items).map_err(|err| {
                    rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(err))
                })?;
            }
            Ok(desk)
        }).optional()?;
        let todo_counts = conn.prepare_cached(
            &format!("SELECT count(*) FILTER (WHERE todo.state = 'doing' OR {ACTIVE_JOB}), count(*)
                      FROM thread_todos todo WHERE todo.thread_id = ?1 AND todo.state != 'done'")
        )?.query_row(
            [thread],
            |row| Ok(serde_json::json!({"doing": row.get::<_, i64>(0)?, "total": row.get::<_, i64>(1)?})),
        )?;
        let mut work = serde_json::json!({"todos":todo_rows,"jobs":job_rows,"desk":desk,"todo_counts":todo_counts});
        // Transient UI state, independent of the paged event log. Reconnecting
        // clients see the same order without replaying messages as turns.
        let queued = conn.prepare_cached(
            "SELECT request_id, substr(text, 1, 80), json_array_length(attachments)
             FROM chat_followups WHERE thread_id = ?1 ORDER BY sequence",
        )?.query_map([thread], |row| Ok(serde_json::json!({
            "request_id": row.get::<_, String>(0)?,
            "preview": row.get::<_, String>(1)?,
            "files": row.get::<_, i64>(2)?,
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
        if !queued.is_empty() {
            work["chat_followups"] = queued.into();
        }
        let percent: Option<u8> = conn.prepare_cached(
            "SELECT percent FROM desk_context_usage WHERE thread_id = ?1"
        )?.query_row(
            [thread],
            |row| row.get(0),
        ).optional()?;
        if let Some(percent) = percent {
            work["context_used_percent"] = percent.into();
        }
        if let Some(compaction) = super::compaction::snapshot(conn, thread)? {
            work["context_compaction"] = compaction;
        }
        Ok(work)
    }

    // The model already receives all draft and active links in dispatch.jobs.
    // Avoid reading accumulated evidence and repeating draft queries per row.
    // Link only to an actual handoff, ordered by completion, not submission.
    pub(crate) fn prompt_todos(&self, thread: &str) -> Result<Value> {
        self.read(|conn| {
            let mut stmt = conn.prepare_cached(&format!("{VISIBLE_TODOS}
                SELECT todo.id, todo.text,
                    CASE WHEN {ACTIVE_JOB} THEN 'doing' ELSE todo.state END,
                    todo.spec, todo.waiting, todo.evidence IS NOT NULL,
                    (SELECT link.job_id FROM todo_worker_jobs link JOIN external_events event
                       ON event.thread_id = todo.thread_id AND event.worker
                       AND event.event_key = char(0) || 'worker:' || link.job_id
                     WHERE link.todo_id = todo.id AND link.eligible
                     ORDER BY event.id DESC LIMIT 1)
                FROM visible_todos visible JOIN thread_todos todo ON todo.id = visible.id
                WHERE todo.thread_id = ?1 ORDER BY todo.id"))?;
            let rows = stmt.query_map([thread], |row| {
                let mut item = serde_json::json!({
                    "id":row.get::<_,i64>(0)?, "text":row.get::<_,String>(1)?,
                    "state":row.get::<_,String>(2)?, "spec":row.get::<_,String>(3)?,
                    "waiting":row.get::<_,bool>(4)?,
                });
                if row.get::<_, bool>(5)? {
                    item["has_evidence"] = true.into();
                }
                if let Some(job) = row.get::<_, Option<String>>(6)? {
                    item["last_job_id"] = job.into();
                }
                Ok(item)
            })?;
            Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
        })
    }

    pub(crate) fn first_todo_title(&self, thread: &str, ids: &[i64]) -> Result<Option<String>> {
        self.read(|conn| {
            Ok(conn.query_row(
                "SELECT todo.text FROM json_each(?2) requested
                 JOIN thread_todos todo ON todo.id = requested.value
                 WHERE todo.thread_id = ?1 ORDER BY requested.key LIMIT 1",
                params![thread, serde_json::to_string(ids)?], |row| row.get(0),
            ).optional()?)
        })
    }

    #[cfg(test)]
    pub(crate) fn todo_list(&self, thread: &str, include_done: bool) -> Result<Vec<Todo>> {
        self.todo_list_for_ids(thread, include_done, None)
    }

    pub(crate) fn todo_list_for_ids(
        &self, thread: &str, include_done: bool, ids: Option<&[i64]>,
    ) -> Result<Vec<Todo>> {
        self.read(|conn| Self::list_todos(conn, thread, include_done, ids))
    }

    // Read the links and the displayed evidence together. Use the same order and
    // closing rule as refresh_worker_evidence, including done items still active.
    pub(crate) fn open_todos_with_reports(&self, thread: &str) -> Result<Option<Vec<TodoWithReports>>> {
        self.read(|conn| {
            // Small shared reports fit inline. Avoid loading long histories or
            // looking up each draft when the prompt only needs an index.
            let inline = conn.prepare_cached(&format!("{VISIBLE_TODOS}
                SELECT coalesce(sum(length(CAST(todo.evidence AS BLOB))), 0) BETWEEN 1 AND 8192
                FROM visible_todos visible JOIN thread_todos todo ON todo.id = visible.id"))?
                .query_row([thread], |row| row.get::<_, bool>(0))?;
            if !inline {
                return Ok(None);
            }
            let mut links = conn.prepare(
                "SELECT link.job_id, link.evidence FROM todo_worker_jobs link
                 JOIN thread_todos todo ON todo.id = link.todo_id
                 WHERE link.todo_id = ?1 AND link.eligible AND (link.closes OR todo.state != 'done')
                 ORDER BY link.rowid",
            )?;
            let mut items = Vec::new();
            for todo in Self::list_todos(conn, thread, false, None)? {
                let reports = if todo.evidence.is_some() {
                    links.query_map([todo.id], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()?
                } else {
                    Vec::new()
                };
                items.push(TodoWithReports { todo, reports });
            }
            Ok(Some(items))
        })
    }

    fn list_todos(conn: &rusqlite::Connection, thread: &str, include_done: bool, ids: Option<&[i64]>) -> Result<Vec<Todo>> {
        // Use primary-key lookups for targeted requests, even with a long history.
        let filter = if ids.is_some() {
            "todo.id IN (SELECT value FROM json_each(?3))"
        } else {
            "?3 IS NULL"
        };
        let ids = ids.map(serde_json::to_string).transpose()?;
        let mut stmt = conn.prepare(&format!("SELECT todo.id,todo.text,
            CASE WHEN {ACTIVE_JOB} THEN 'doing' ELSE todo.state END,
            todo.evidence,todo.spec,todo.waiting FROM thread_todos todo
            WHERE todo.thread_id = ?1 AND {filter} AND (?2 OR todo.state != 'done' OR {ACTIVE_JOB})
            ORDER BY todo.id"))?;
        let mut drafts = conn.prepare(
            "SELECT job.id FROM worker_job_drafts draft JOIN worker_jobs job ON job.id = draft.job_id
             WHERE job.thread_id = ?1 AND job.outcome IS NULL AND draft.start_origin IS NULL
             AND (EXISTS (SELECT 1 FROM json_each(job.spec, '$.closes') WHERE value = ?2)
                  OR EXISTS (SELECT 1 FROM json_each(job.spec, '$.refs') WHERE value = ?2))
             ORDER BY job.rowid",
        )?;
        let rows = stmt.query_map(params![thread, include_done, ids], |r| {
            let id: i64 = r.get(0)?;
            let draft_job_ids = drafts
                .query_map(params![thread, id], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(Todo {
                id, text: r.get(1)?, state: r.get(2)?, evidence: r.get(3)?,
                spec: r.get(4)?, waiting: r.get(5)?, draft_job_ids,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(crate) fn todo_add(&self, thread: &str, text: &str) -> Result<i64> {
        ensure!(!text.trim().is_empty() && text.len() <= 4096, "Supply 1 to 4096 bytes of text");
        let conn = self.0.lock().unwrap();
        conn.execute("INSERT INTO thread_todos(thread_id,text) VALUES (?1,?2)", params![thread,text.trim()])?;
        Ok(conn.last_insert_rowid())
    }

    pub(crate) fn add_literature_review_todos(
        &self,
        thread: &str,
        items: &[LiteratureReviewTodo],
    ) -> Result<Option<usize>> {
        ensure!((1..=MAX_LITERATURE_REVIEW_TODOS).contains(&items.len()), "Invalid review batch size");
        let mut keys = std::collections::HashSet::new();
        for item in items {
            ensure!(
                item.key.len() == 64 && item.key.bytes().all(|b| b.is_ascii_hexdigit())
                    && keys.insert(item.key.to_ascii_lowercase())
                    && !item.text.trim().is_empty() && item.text.len() <= 4096
                    && !item.text.chars().any(char::is_control),
                "Invalid review TODO"
            );
        }
        self.write(|tx| {
            let exists: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM threads WHERE id = ?1)",
                [thread],
                |row| row.get(0),
            )?;
            if !exists {
                return Ok(None);
            }
            let mut created = 0;
            for item in items {
                if tx.execute(
                    "INSERT INTO literature_review_todos(thread_id,key) VALUES (?1,lower(?2))
                     ON CONFLICT(thread_id,key) DO NOTHING",
                    params![thread, item.key],
                )? == 1 {
                    tx.execute(
                        "INSERT INTO thread_todos(thread_id,text) VALUES (?1,?2)",
                        params![thread, item.text.trim()],
                    )?;
                    created += 1;
                }
            }
            Ok(Some(created))
        })
    }

    pub(crate) fn todo_edit(&self, thread: &str, id: i64, text: &str) -> Result<()> {
        ensure!(!text.trim().is_empty() && text.len() <= 4096, "Supply 1 to 4096 bytes of text");
        let conn = self.0.lock().unwrap();
        ensure!(conn.execute("UPDATE thread_todos SET text=?3 WHERE thread_id=?1 AND id=?2", params![thread,id,text.trim()])? == 1, "Unknown TODO in this thread");
        Ok(())
    }

    pub(crate) fn todo_state(&self, thread: &str, id: i64, state: &str, evidence: Option<&str>) -> Result<()> {
        validate_state(state, evidence)?;
        self.write(|tx| set_state(tx, thread, id, state, evidence))
    }

    pub(crate) fn rollback_completed_todo(&self, thread: &str, id: i64, state: &str, job_id: &str) -> Result<()> {
        ensure!(state == "todo", "A completion can only be reopened as todo");
        self.write(|tx| {
            let still_auto_completed = tx.query_row(
                "SELECT EXISTS (
                   SELECT 1 FROM thread_todos AS todo JOIN todo_worker_jobs AS link ON link.todo_id = todo.id
                   WHERE todo.thread_id = ?1 AND todo.id = ?2 AND todo.state = 'done'
                   AND link.job_id = ?3 AND link.closes AND link.eligible
                 )",
                params![thread, id, job_id],
                |row| row.get::<_, bool>(0),
            )?;
            ensure!(still_auto_completed, "The TODO is no longer in the state set by this job");
            set_state(tx, thread, id, state, None)
        })
    }

    pub(crate) fn todo_spec(&self, thread: &str, id: i64, spec: &str, waiting: bool) -> Result<()> {
        ensure!(spec.len() <= 4096, "Specification must be at most 4096 bytes");
        self.write(|tx| {
            // A result against the old requirements must not complete a changed
            // item. Keep its link and evidence for independent desk review.
            tx.execute(
                "UPDATE todo_worker_jobs SET closes = 0 WHERE todo_id = ?2 AND closes
                 AND EXISTS (SELECT 1 FROM thread_todos WHERE thread_id = ?1 AND id = ?2
                             AND (spec != ?3 OR waiting != ?4))
                 AND EXISTS (SELECT 1 FROM worker_jobs WHERE id = job_id AND outcome IS NULL)",
                params![thread, id, spec.trim(), waiting],
            )?;
            ensure!(tx.execute(
                "UPDATE thread_todos SET spec=?3,waiting=?4 WHERE thread_id=?1 AND id=?2",
                params![thread, id, spec.trim(), waiting],
            )? == 1, "Unknown TODO in this thread");
            Ok(())
        })
    }

    pub(crate) fn todo_remove(&self, thread: &str, id: i64) -> Result<()> {
        let conn = self.0.lock().unwrap();
        ensure!(conn.execute("DELETE FROM thread_todos WHERE thread_id=?1 AND id=?2", params![thread,id])? == 1, "Unknown TODO in this thread");
        Ok(())
    }
}

fn validate_state(state: &str, evidence: Option<&str>) -> Result<()> {
    ensure!(matches!(state, "todo" | "done"), "Invalid TODO state");
    ensure!(state != "done" || evidence.is_some_and(|s| !s.trim().is_empty() && s.len() <= 4096), "Completion requires a short evidence note");
    Ok(())
}

fn set_state(tx: &Transaction<'_>, thread: &str, id: i64, state: &str, evidence: Option<&str>) -> Result<()> {
    let evidence = if state == "done" { evidence } else { None };
    ensure!(
        tx.execute("UPDATE thread_todos SET state=?3,evidence=?4 WHERE thread_id=?1 AND id=?2",
            params![thread, id, state, evidence])? == 1,
        "Unknown TODO in this thread"
    );
    tx.execute("UPDATE todo_worker_jobs SET eligible = 0 WHERE todo_id = ?1 AND eligible", [id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_work_context_usage_round_trips_for_an_idle_thread() -> Result<()> {
        use fuzukue_server_protocol::Response;

        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Context")?.id;
        let other = db.create("Other")?.id;
        db.set_desk_context_usage(&thread, Some(20))?;

        let work = db.open_work(&thread)?;
        assert!(work["desk"].is_null());
        let encoded = serde_json::to_string(&Response::OpenWork {
            thread_id: thread.clone(),
            work,
        })?;
        let Response::OpenWork { thread_id, work } = serde_json::from_str(&encoded)? else {
            panic!("expected OpenWork");
        };
        assert_eq!(thread_id, thread);
        assert_eq!(work["context_used_percent"], 20);
        assert!(db.open_work(&other)?.get("context_used_percent").is_none());

        db.set_desk_context_usage(&thread, None)?;
        assert!(db.open_work(&thread)?.get("context_used_percent").is_none());
        Ok(())
    }

    #[test]
    fn open_work_prioritizes_doing_todos_with_active_jobs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Work")?.id;
        db.admit(&thread, "go", "Work on TODOs")?;
        let closed = db.todo_add(&thread, "Closed")?;
        db.todo_state(&thread, closed, "done", Some("verified"))?;
        let first = db.todo_add(&thread, "Not started")?;
        let manual = db.todo_add(&thread, "Manual work")?;
        assert!(db.todo_state(&thread, manual, "doing", None).is_err());
        let linked = db.todo_add(&thread, "Delegated")?;
        db.todo_spec(&thread, linked, "参考資料と照合する。", false)?;
        let related = db.todo_add(&thread, "Related")?;
        let (job_id, _) = db.delegate_with_start(
            &thread, "project",
            &serde_json::json!({"instruction":"Review notes\nCheck references", "closes":[linked], "refs":[related]}),
            2, true, Some("queued-model".into()),
        )?;
        assert!(db.get(&thread)?.unwrap().events.iter().any(|event| matches!(
            &event.body, fuzukue_server_protocol::EventBody::WorkerStatus { title, model, status, .. }
                if title.as_deref() == Some("Review notes") && model.as_deref() == Some("queued-model") && status == "queued"
        )));
        assert_eq!(db.open_work(&thread)?["jobs"][0]["model"], "queued-model");
        let job = db.active_workers()?.into_iter().find(|job| job.id == job_id).unwrap();
        db.checkpoint_worker(&job, Some(r#"{"input":{"model":"actual-model"},"overview":{"plan":[1,3],"active":[["tool",{"kind":"tests"}]]}}"#), &[])?;
        let work = db.open_work(&thread)?;
        assert_eq!(work["jobs"][0]["todo_ids"], serde_json::json!([linked, related]));
        assert_eq!(work["jobs"][0]["workspace"], "project");
        assert_eq!(work["jobs"][0]["task_title"], "Review notes");
        assert_eq!(work["jobs"][0]["state"], "queued");
        assert_eq!(work["jobs"][0]["model"], "actual-model");
        assert_eq!(work["jobs"][0]["plan_progress"], serde_json::json!([1, 3]));
        let start = std::time::Instant::now();
        for _ in 0..100 {
            assert_eq!(db.open_work(&thread)?, work);
        }
        eprintln!("work_snapshot samples=100 mean_ms={:.3}", start.elapsed().as_secs_f64() * 10.);
        assert_eq!(work["jobs"][0]["activity"], serde_json::json!({"kind":"tests"}));
        let ids = work["todos"].as_array().unwrap().iter()
            .map(|todo| todo["id"].as_i64().unwrap()).collect::<Vec<_>>();
        assert_eq!(ids, [linked, related, first, manual]);
        assert_eq!(work["todos"][0]["spec"], "参考資料と照合する。");
        assert_eq!(work["todo_counts"], serde_json::json!({"doing":2,"total":4}));
        Ok(())
    }

    #[test]
    fn legacy_doing_is_normalized_and_live_jobs_still_derive_state() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("Work")?.id;
        db.admit(&thread, "go", "Work on TODOs")?;
        let idle = db.todo_add(&thread, "Idle")?;
        let active = db.todo_add(&thread, "Active")?;
        let (job_id, _) = db.delegate(&thread, "project", &serde_json::json!({
            "instruction": "Investigate", "refs": [active],
        }), 1)?;
        db.write(|tx| {
            tx.execute("UPDATE thread_todos SET state = 'doing' WHERE id IN (?1, ?2)", params![idle, active])?;
            tx.pragma_update(None, "user_version", 19)?;
            Ok(())
        })?;
        drop(db);
        let db = Store::open(&path)?;
        let todos = db.todo_list(&thread, false)?;
        assert_eq!(todos[0].state, "todo");
        assert_eq!(todos[1].state, "doing");
        db.read(|conn| {
            assert_eq!(conn.query_row(
                "SELECT count(*) FROM thread_todos WHERE state = 'doing'",
                [], |row| row.get::<_, i64>(0),
            )?, 0);
            Ok(())
        })?;
        let job = db.active_workers()?.pop().unwrap();
        db.checkpoint_worker(&job, Some(r#"{"job":"remote"}"#), &[])?;
        assert_eq!(db.open_work(&thread)?["jobs"][0]["state"], "queued");
        assert_eq!(serde_json::to_value(db.worker_status(&thread, None)?)?[0]["status"], "queued");
        db.checkpoint_worker(&job, Some(r#"{"job":"remote","started":true}"#), &[])?;
        assert_eq!(db.open_work(&thread)?["jobs"][0]["state"], "running");
        assert_eq!(serde_json::to_value(db.worker_status(&thread, None)?)?[0]["status"], "running");
        db.checkpoint_worker(&job, Some(r#"{"job":"remote","overview":{"queued":true}}"#), &[])?;
        assert_eq!(db.open_work(&thread)?["jobs"][0]["state"], "queued");
        let started = crate::jobs::overview::now_ms() - 65_000;
        let remote = serde_json::json!({"job":"remote","overview":{"queued":false,"started_at_ms":started}}).to_string();
        db.checkpoint_worker(&job, Some(&remote), &[])?;
        let work = db.open_work(&thread)?;
        assert_eq!(work["jobs"][0]["state"], "running");
        assert_eq!(work["jobs"][0]["started_at_ms"], started);
        assert!(work["desk"]["started_at_ms"].is_i64());
        db.checkpoint_worker(&job, Some(&remote), &[fuzukue_server_protocol::EventBody::WorkerPrompt {
            job_id, prompt_id: "approval".into(), kind: fuzukue_server_protocol::PromptKind::Approval,
            text: "Approve work".into(), approval_choices: None,
        }])?;
        let work = db.open_work(&thread)?;
        assert_eq!(work["jobs"][0]["state"], "approval");
        assert!(work["jobs"][0]["approval_since_ms"].as_i64().unwrap() >= started);
        assert_eq!(db.todo_list(&thread, false)?[1].state, "doing");
        db.finish_worker(&job, "completed", "", None, None, None)?;
        assert_eq!(db.todo_list(&thread, false)?[1].state, "todo");
        assert_eq!(db.open_work(&thread)?["jobs"], serde_json::json!([]));
        Ok(())
    }

    #[test]
    fn version_ten_upgrade_preserves_todos() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let thread = db.create("old")?.id;
        let id = db.todo_add(&thread, "preserve")?;
        drop(db);
        let conn = rusqlite::Connection::open(&path)?;
        crate::store::tabs::remove_schema(&conn)?;
        crate::store::documents::remove_schema(&conn)?;
        conn.execute_batch("ALTER TABLE thread_todos DROP COLUMN spec;
                            ALTER TABLE thread_todos DROP COLUMN waiting;
                            PRAGMA user_version = 10;")?;
        drop(conn);
        let db = Store::open(&path)?;
        let items = db.todo_list(&thread, false)?;
        assert_eq!(items[0].id, id);
        assert_eq!(items[0].spec, "");
        assert!(!items[0].waiting);
        Ok(())
    }

    #[test]
    fn open_view_with_large_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("benchmark")?.id;
        {
            let mut conn = db.0.lock().unwrap();
            let tx = conn.transaction()?;
            {
                let mut todo = tx.prepare("INSERT INTO thread_todos(thread_id,text,state,evidence) VALUES (?1,'old','done','checked')")?;
                let mut event = tx.prepare("INSERT INTO events(thread_id,cursor,body) VALUES (?1,?2,'{}')")?;
                for i in 1..=100_000_i64 {
                    todo.execute([&thread])?;
                    event.execute(params![thread, i])?;
                }
            }
            tx.commit()?;
        }
        db.todo_add(&thread, "open")?;
        let start = std::time::Instant::now();
        for _ in 0..100 {
            let view = db.open_work(&thread)?;
            assert_eq!(view["todos"].as_array().unwrap().len(), 1);
            assert!(view["jobs"].as_array().unwrap().is_empty());
        }
        eprintln!("open_work 100 queries, 100000 done TODOs and 100000 events: {:?}", start.elapsed());
        Ok(())
    }

    #[test]
    fn open_items_are_thread_scoped_and_survive_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let first = db.create("first")?.id;
        let second = db.create("second")?.id;
        let id = db.todo_add(&first, "repair")?;
        assert!(db.todo_edit(&second, id, "wrong thread").is_err());
        assert!(db.todo_state(&first, id, "done", None).is_err());
        assert!(db.todo_spec(&second, id, "wrong thread", true).is_err());
        db.todo_spec(&first, id, "Format: Markdown", true)?;
        assert!(db.todo_list(&first, false)?[0].waiting);
        db.todo_state(&first, id, "done", Some("test passed"))?;
        assert!(db.todo_list(&first, false)?.is_empty());
        assert!(db.todo_list(&second, true)?.is_empty());
        drop(db);
        let db = Store::open(&path)?;
        let history = db.todo_list(&first, true)?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].evidence.as_deref(), Some("test passed"));
        assert_eq!(history[0].spec, "Format: Markdown");
        assert!(history[0].waiting);
        Ok(())
    }
}
