//! Persistent, thread-scoped work items.
use super::Store;
use anyhow::{ensure, Result};
use rusqlite::{params, Transaction};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub(crate) struct Todo {
    pub id: i64,
    pub text: String,
    pub state: String,
    pub evidence: Option<String>,
    pub spec: String,
    pub waiting: bool,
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

impl Store {
    pub(crate) fn open_work(&self, thread: &str) -> Result<serde_json::Value> {
        let conn = self.0.lock().unwrap();
        let mut todos = conn.prepare("SELECT id,text,state FROM thread_todos WHERE thread_id=?1 AND state != 'done' ORDER BY id")?;
        let todo_rows = todos.query_map([thread], |r| Ok(serde_json::json!({
            "id":r.get::<_,i64>(0)?, "text":r.get::<_,String>(1)?, "state":r.get::<_,String>(2)?
        })))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut jobs = conn.prepare("SELECT id,json_extract(spec,'$.instruction'),CASE WHEN cancelled THEN 'cancelling' WHEN json_extract(remote,'$.job') IS NOT NULL THEN 'running' ELSE 'queued' END FROM worker_jobs WHERE thread_id=?1 AND outcome IS NULL ORDER BY rowid")?;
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
        let rows = stmt.query_map([thread], |r| Ok(Todo {
            id: r.get(0)?, text: r.get(1)?, state: r.get(2)?, evidence: r.get(3)?, spec: r.get(4)?, waiting: r.get(5)?,
        }))?;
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
        let conn = self.0.lock().unwrap();
        ensure!(conn.execute("UPDATE thread_todos SET state=?3,evidence=?4 WHERE thread_id=?1 AND id=?2", params![thread,id,state,if state == "done" { evidence } else { None }])? == 1, "Unknown TODO in this thread");
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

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
