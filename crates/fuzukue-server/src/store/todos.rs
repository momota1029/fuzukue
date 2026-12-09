//! Persistent, thread-scoped work items.
use super::Store;
use anyhow::{ensure, Result};
use rusqlite::{params, Transaction};
use serde::Serialize;
use serde_json::Value;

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
            tx.execute(
                "UPDATE todo_worker_jobs SET eligible = 0 WHERE todo_id = ?2 AND eligible
                 AND EXISTS (SELECT 1 FROM thread_todos WHERE thread_id = ?1 AND id = ?2 AND state = 'done')",
                params![thread, id],
            )?;
            ensure!(
                tx.execute(
                    "UPDATE thread_todos SET state = 'doing' WHERE thread_id = ?1 AND id = ?2",
                    params![thread, id],
                )? == 1,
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
    may_close: bool,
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
        if eligible && refresh_worker_evidence(tx, id, closes && may_close)? {
            completed_todos.push(id);
        }
    }
    completed_todos.sort_unstable();
    Ok(completed_todos)
}

fn refresh_worker_evidence(tx: &Transaction<'_>, id: i64, may_close: bool) -> Result<bool> {
    let done = may_close && tx.query_row(
        "SELECT NOT EXISTS (
            SELECT 1 FROM todo_worker_jobs AS link JOIN worker_jobs AS job ON job.id = link.job_id
            WHERE link.todo_id = ?1 AND link.eligible AND link.closes
            AND (job.outcome IS NULL OR job.outcome = 'cancelled' OR job.cancelled)
        )",
        [id],
        |row| row.get::<_, bool>(0),
    )?;
    let updated = tx.execute(
        "UPDATE thread_todos SET state = CASE WHEN ?2 THEN 'done' ELSE 'doing' END,
         evidence = (
            SELECT group_concat(evidence, char(10)) FROM (
                SELECT evidence FROM todo_worker_jobs
                WHERE todo_id = ?1 AND eligible AND (closes OR NOT ?2) ORDER BY rowid
            )
         )
         WHERE id = ?1 AND state = 'doing'",
        params![id, done],
    )?;
    Ok(done && updated == 1)
}

impl Store {
    pub(crate) fn open_work(&self, thread: &str) -> Result<serde_json::Value> {
        let conn = self.0.lock().unwrap();
        let mut todos = conn.prepare("SELECT todo.id,todo.text,todo.state FROM thread_todos todo
            WHERE todo.thread_id=?1 AND todo.state != 'done'
            ORDER BY (todo.state = 'doing' AND EXISTS (
                SELECT 1 FROM todo_worker_jobs link JOIN worker_jobs job ON job.id = link.job_id
                WHERE link.todo_id = todo.id AND link.eligible AND job.outcome IS NULL
            )) DESC, todo.id")?;
        let todo_rows = todos.query_map([thread], |r| Ok(serde_json::json!({
            "id":r.get::<_,i64>(0)?, "text":r.get::<_,String>(1)?, "state":r.get::<_,String>(2)?
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut jobs = conn.prepare(
            "SELECT job.id, json_extract(job.spec, '$.instruction'),
                    CASE WHEN draft.job_id IS NOT NULL AND draft.start_origin IS NULL THEN 'draft'
                         WHEN job.cancelled THEN 'cancelling'
                         WHEN json_extract(job.remote, '$.job') IS NOT NULL THEN 'running'
                         ELSE 'queued' END
             FROM worker_jobs job LEFT JOIN worker_job_drafts draft ON draft.job_id = job.id
             WHERE job.thread_id = ?1 AND job.outcome IS NULL ORDER BY job.rowid",
        )?;
        let job_rows = jobs.query_map([thread], |r| Ok(serde_json::json!({
            "id":r.get::<_,String>(0)?, "text":r.get::<_,String>(1)?, "state":r.get::<_,String>(2)?
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(serde_json::json!({"todos":todo_rows,"jobs":job_rows}))
    }

    pub(crate) fn todo_list(&self, thread: &str, include_done: bool) -> Result<Vec<Todo>> {
        let conn = self.0.lock().unwrap();
        let sql = if include_done {
            "SELECT id,text,state,evidence,spec,waiting FROM thread_todos WHERE thread_id=?1 ORDER BY id"
        } else {
            "SELECT id,text,state,evidence,spec,waiting FROM thread_todos WHERE thread_id=?1 AND state != 'done' ORDER BY id"
        };
        let mut stmt = conn.prepare(sql)?;
        let mut drafts = conn.prepare(
            "SELECT job.id FROM worker_job_drafts draft JOIN worker_jobs job ON job.id = draft.job_id
             WHERE job.thread_id = ?1 AND job.outcome IS NULL AND draft.start_origin IS NULL
             AND (EXISTS (SELECT 1 FROM json_each(job.spec, '$.closes') WHERE value = ?2)
                  OR EXISTS (SELECT 1 FROM json_each(job.spec, '$.refs') WHERE value = ?2))
             ORDER BY job.rowid",
        )?;
        let rows = stmt.query_map([thread], |r| {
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

    pub(crate) fn todo_edit(&self, thread: &str, id: i64, text: &str) -> Result<()> {
        ensure!(!text.trim().is_empty() && text.len() <= 4096, "Supply 1 to 4096 bytes of text");
        let conn = self.0.lock().unwrap();
        ensure!(conn.execute("UPDATE thread_todos SET text=?3 WHERE thread_id=?1 AND id=?2", params![thread,id,text.trim()])? == 1, "Unknown TODO in this thread");
        Ok(())
    }

    pub(crate) fn todo_state(&self, thread: &str, id: i64, state: &str, evidence: Option<&str>) -> Result<()> {
        ensure!(matches!(state, "todo" | "doing" | "done"), "Invalid TODO state");
        ensure!(state != "done" || evidence.is_some_and(|s| !s.trim().is_empty() && s.len() <= 4096), "Completion requires a short evidence note");
        self.write(|tx| set_state(tx, thread, id, state, evidence))
    }

    pub(crate) fn rollback_completed_todo(&self, thread: &str, id: i64, state: &str, job_id: &str) -> Result<()> {
        ensure!(matches!(state, "todo" | "doing"), "A completion can only be reopened as todo or doing");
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
        let conn = self.0.lock().unwrap();
        ensure!(conn.execute("UPDATE thread_todos SET spec=?3,waiting=?4 WHERE thread_id=?1 AND id=?2", params![thread,id,spec.trim(),waiting])? == 1, "Unknown TODO in this thread");
        Ok(())
    }

    pub(crate) fn todo_remove(&self, thread: &str, id: i64) -> Result<()> {
        let conn = self.0.lock().unwrap();
        ensure!(conn.execute("DELETE FROM thread_todos WHERE thread_id=?1 AND id=?2", params![thread,id])? == 1, "Unknown TODO in this thread");
        Ok(())
    }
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
    fn open_work_prioritizes_doing_todos_with_active_jobs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("Work")?.id;
        db.admit(&thread, "go", "Work on TODOs")?;
        let first = db.todo_add(&thread, "Not started")?;
        let manual = db.todo_add(&thread, "Manual work")?;
        db.todo_state(&thread, manual, "doing", None)?;
        let linked = db.todo_add(&thread, "Delegated")?;
        let related = db.todo_add(&thread, "Related")?;
        db.delegate(&thread, "project", &serde_json::json!({"instruction":"Work", "closes":[linked], "refs":[related]}), 2)?;
        let ids = db.open_work(&thread)?["todos"].as_array().unwrap().iter()
            .map(|todo| todo["id"].as_i64().unwrap()).collect::<Vec<_>>();
        assert_eq!(ids, [linked, related, first, manual]);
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
        db.todo_state(&first, id, "doing", None)?;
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
