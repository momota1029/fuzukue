//! Explicitly addressed stops take effect in the chat admission transaction.
//! Leave other prose, grouped work and ambiguous targets to the desk.
use anyhow::Result;
use rusqlite::{params, Transaction};

pub(super) fn stop_target(text: &str) -> Option<i64> {
    let text = text.trim();
    let digits = text.strip_prefix("/stop #").or_else(|| {
        text.strip_prefix('#')?
            .strip_suffix("を止めて")
            .map(|s| s.trim_end_matches(' '))
    })?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|&n| n > 0)
}

pub(super) fn stop_todo(tx: &Transaction<'_>, thread: &str, todo: i64) -> Result<Vec<String>> {
    let mut stmt = tx.prepare_cached(
        "SELECT j.id, EXISTS(SELECT 1 FROM todo_worker_jobs other
             WHERE other.job_id = j.id AND other.todo_id != ?2)
             OR json_extract(j.remote, '$.integration') IS NOT NULL
             OR json_extract(j.remote, '$.publication_report') IS NOT NULL
         FROM worker_jobs j JOIN todo_worker_jobs l ON j.id = l.job_id
         JOIN thread_todos t ON t.id = l.todo_id AND t.thread_id = j.thread_id
         WHERE j.thread_id = ?1 AND t.id = ?2 AND t.state = 'todo'
         AND j.outcome IS NULL AND l.eligible",
    )?;
    let mut jobs = Vec::new();
    let mut rows = stmt.query(params![thread, todo])?;
    while let Some(row) = rows.next()? {
        if row.get::<_, bool>(1)? {
            // Never stop a second TODO sharing this job, or claim a publication
            // already in progress was stopped. The desk can explain the conflict.
            return Ok(Vec::new());
        }
        jobs.push(row.get::<_, String>(0)?);
    }
    drop(rows);
    tx.execute(
        "UPDATE thread_todos SET waiting = 1 WHERE thread_id = ?1 AND id = ?2 AND state = 'todo'",
        params![thread, todo],
    )?;
    for job in &jobs {
        tx.execute(
            "UPDATE worker_jobs SET cancelled = 1 WHERE id = ?1 AND outcome IS NULL",
            [job],
        )?;
    }
    Ok(jobs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Admission, Store};
    use serde_json::json;

    #[test]
    fn direct_stop_is_exact_and_scoped_to_this_thread() -> Result<()> {
        for text in [
            "#1 を止めて、Bを進めて",
            "/stop #0",
            "/stop #2?",
            "例 /stop #1",
            "＃1",
            "#1\nを止めて",
        ] {
            assert_eq!(stop_target(text), None, "{text}");
        }
        assert_eq!(stop_target("#31 を止めて"), Some(31));
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("A")?.id;
        let other = db.create("B")?.id;
        db.admit(&thread, "go", "A and B")?;
        let a = db.todo_add(&thread, "A")?;
        let b = db.todo_add(&thread, "B")?;
        let (first, _) = db.delegate(
            &thread,
            "workspace",
            &json!({"instruction":"A","closes":[a]}),
            3,
        )?;
        let (second, _) = db.delegate(
            &thread,
            "workspace",
            &json!({"instruction":"B","closes":[b]}),
            3,
        )?;
        let mut changes = db.subscribe_worker_controls();
        let text = format!("/stop #{a}");
        db.admit(&other, "foreign", &text)?;
        assert!(!db.worker_cancelled(&first)?);
        assert_eq!(
            db.admit_message(&thread, "stop", &text, &[], true)?,
            Admission::Queued
        );
        assert_eq!(changes.try_recv()?, first);
        assert!(db.worker_cancelled(&first)?);
        assert!(!db.worker_cancelled(&second)?);
        assert!(db.todo_list(&thread, false)?[0].waiting);
        assert!(db
            .delegate(
                &thread,
                "workspace",
                &json!({"instruction":"retry","refs":[a]}),
                3
            )
            .is_err());
        // The client may retry its post after a network drop. It must not
        // cancel a new owner that has since picked up the same TODO.
        assert_eq!(
            db.admit_message(&thread, "stop", &text, &[], true)?,
            Admission::Queued
        );
        assert!(changes.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn a_shared_job_is_not_stopped_by_a_single_todo_command() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let thread = db.create("A")?.id;
        db.admit(&thread, "go", "A and B")?;
        let a = db.todo_add(&thread, "A")?;
        let b = db.todo_add(&thread, "B")?;
        let (shared, _) = db.delegate(
            &thread,
            "workspace",
            &json!({"instruction":"both","closes":[a,b]}),
            1,
        )?;
        db.admit_message(&thread, "stop", &format!("/stop #{a}"), &[], true)?;
        assert!(!db.worker_cancelled(&shared)?);
        assert!(!db.todo_list(&thread, false)?[0].waiting);
        Ok(())
    }
}
