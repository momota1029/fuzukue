//! Question metadata belongs to the user. Only the producer of an event can
//! associate it with a handoff, in the same transaction as the event itself.
mod overview;
mod dispatch;
use super::*;
use fuzukue_server_protocol::research_desk::{QuestionContent, ResearchEvent, ResearchQuestion};

pub(super) fn init(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS research_plan_stops (
            thread_id TEXT NOT NULL REFERENCES threads(id),
            request_id TEXT NOT NULL,
            PRIMARY KEY (thread_id, request_id)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS research_questions (
            thread_id TEXT NOT NULL REFERENCES threads(id),
            question_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            content TEXT NOT NULL,
            PRIMARY KEY (thread_id, question_id)
         ) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS research_handoffs (
            thread_id TEXT NOT NULL,
            cursor INTEGER NOT NULL,
            question_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            PRIMARY KEY (thread_id, cursor),
            FOREIGN KEY (thread_id, question_id) REFERENCES research_questions(thread_id, question_id),
            FOREIGN KEY (thread_id, cursor) REFERENCES turns(thread_id, cursor)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS research_question_handoffs
            ON research_handoffs(thread_id, question_id, cursor);
         CREATE TABLE IF NOT EXISTS research_events (
            thread_id TEXT NOT NULL,
            cursor INTEGER NOT NULL,
            handoff_cursor INTEGER NOT NULL,
            turn_cursor INTEGER NOT NULL,
            job_id TEXT,
            PRIMARY KEY (thread_id, cursor),
            FOREIGN KEY (thread_id, cursor) REFERENCES events(thread_id, cursor) ON DELETE CASCADE,
            FOREIGN KEY (thread_id, handoff_cursor) REFERENCES research_handoffs(thread_id, cursor),
            FOREIGN KEY (thread_id, turn_cursor) REFERENCES turns(thread_id, cursor)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS research_handoff_events
            ON research_events(thread_id, handoff_cursor, cursor);",
    )?;
    overview::init(tx)
}

const QUESTIONS: &str = "SELECT q.question_id, q.revision, q.content,
    coalesce((SELECT max((SELECT max(e.cursor) FROM research_events e
                          WHERE e.thread_id=h.thread_id AND e.handoff_cursor=h.cursor))
              FROM research_handoffs h
              WHERE h.thread_id=q.thread_id AND h.question_id=q.question_id), 0)
    FROM research_questions q WHERE q.thread_id=?1";

fn question(row: &rusqlite::Row<'_>) -> Result<ResearchQuestion> {
    Ok(ResearchQuestion {
        question_id: row.get(0)?,
        revision: row.get::<_, i64>(1)?.try_into()?,
        content: serde_json::from_str(&row.get::<_, String>(2)?)?,
        latest_cursor: row.get::<_, i64>(3)?.try_into()?,
    })
}

fn lookup(conn: &Connection, thread: &str, id: &str) -> Result<Option<ResearchQuestion>> {
    let mut stmt = conn.prepare_cached(&format!("{QUESTIONS} AND q.question_id=?2"))?;
    let mut rows = stmt.query(params![thread, id])?;
    rows.next()?.map(question).transpose()
}

impl Store {
    pub(crate) fn save_question(
        &self,
        thread: &str,
        id: &str,
        expected: u64,
        content: &QuestionContent,
    ) -> Result<Action> {
        self.write(|tx| {
            if title(tx, thread)?.is_none() {
                return Ok(Action::Missing);
            }
            let current = lookup(tx, thread, id)?;
            let revision = current.as_ref().map_or(0, |q| q.revision);
            if revision != expected {
                // A lost acknowledgement may be retried, never overwrite a subsequent edit.
                return Ok(
                    if expected.checked_add(1) == Some(revision)
                        && current.as_ref().is_some_and(|q| q.content == *content)
                    {
                        Action::Accepted(revision)
                    } else {
                        Action::Conflict
                    },
                );
            }
            if content.reviewed_through != 0
                && !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM research_events e JOIN research_handoffs h
                   ON h.thread_id=e.thread_id AND h.cursor=e.handoff_cursor
                   WHERE e.thread_id=?1 AND h.question_id=?2 AND e.cursor=?3)",
                    params![thread, id, i64::try_from(content.reviewed_through)?],
                    |row| row.get::<_, bool>(0),
                )?
            {
                return Ok(Action::Conflict);
            }
            tx.execute(
                "INSERT INTO research_questions(thread_id,question_id,revision,content)
                 VALUES (?1,?2,?3,?4) ON CONFLICT(thread_id,question_id) DO UPDATE
                 SET revision=excluded.revision, content=excluded.content",
                params![
                    thread,
                    id,
                    i64::try_from(revision + 1)?,
                    serde_json::to_string(content)?
                ],
            )?;
            Ok(Action::Accepted(revision + 1))
        })
    }

    pub(crate) fn list_questions(
        &self,
        thread: &str,
        after: &str,
    ) -> Result<Option<(Vec<ResearchQuestion>, bool)>> {
        self.read(|conn| {
            if title(conn, thread)?.is_none() {
                return Ok(None);
            }
            let mut stmt = conn.prepare_cached(&format!(
                "{QUESTIONS} AND q.question_id>?2 ORDER BY q.question_id LIMIT 17"
            ))?;
            let mut rows = stmt.query(params![thread, after])?;
            let mut questions = Vec::new();
            while let Some(row) = rows.next()? {
                if questions.len() == 16 {
                    return Ok(Some((questions, true)));
                }
                questions.push(question(row)?);
            }
            Ok(Some((questions, false)))
        })
    }

    pub(crate) fn get_question(
        &self,
        thread: &str,
        id: &str,
        after: u64,
    ) -> Result<Option<(ResearchQuestion, Vec<ResearchEvent>, bool)>> {
        self.read(|conn| {
            // Keep the high-water mark and page on one snapshot across connections.
            let tx = conn.unchecked_transaction()?;
            let Some(question) = lookup(&tx, thread, id)? else {
                return Ok(None);
            };
            let mut stmt = tx.prepare_cached(
                "SELECT h.cursor,h.revision,e.turn_cursor,e.job_id,e.cursor,v.body
                 FROM research_handoffs h
                 JOIN research_events e ON e.thread_id=h.thread_id AND e.handoff_cursor=h.cursor
                 JOIN events v ON v.thread_id=e.thread_id AND v.cursor=e.cursor
                 WHERE h.thread_id=?1 AND h.question_id=?2 AND e.cursor>?3
                 ORDER BY e.cursor LIMIT 49",
            )?;
            let mut rows = stmt.query(params![thread, id, i64::try_from(after)?])?;
            let mut events = Vec::new();
            let mut bytes = 0;
            while let Some(row) = rows.next()? {
                let body: String = row.get(5)?;
                bytes += body.len();
                if events.len() == 48 || (!events.is_empty() && bytes > 256 * 1024) {
                    return Ok(Some((question, events, true)));
                }
                events.push(ResearchEvent {
                    handoff_cursor: row.get::<_, i64>(0)?.try_into()?,
                    revision: row.get::<_, i64>(1)?.try_into()?,
                    turn_cursor: row.get::<_, i64>(2)?.try_into()?,
                    job_id: row.get(3)?,
                    event: Event {
                        cursor: row.get::<_, i64>(4)?.try_into()?,
                        body: serde_json::from_str(&body)?,
                    },
                });
            }
            Ok(Some((question, events, false)))
        })
    }
}

pub(super) fn previous(
    tx: &Transaction<'_>,
    thread: &str,
    cursor: i64,
) -> Result<Option<(String, u64)>> {
    Ok(tx
        .prepare_cached(
            "SELECT question_id,revision FROM research_handoffs WHERE thread_id=?1 AND cursor=?2",
        )?
        .query_row(params![thread, cursor], |row| {
            Ok((row.get(0)?, row.get::<_, i64>(1)? as u64))
        })
        .optional()?)
}

pub(super) fn check_post(
    tx: &Transaction<'_>,
    thread: &str,
    id: &str,
    revision: u64,
) -> Result<Option<Admission>> {
    Ok(match lookup(tx, thread, id)? {
        None => Some(Admission::Missing),
        Some(q) if q.revision != revision || q.content.archived => Some(Admission::Conflict),
        Some(_) => None,
    })
}

pub(super) fn admit(
    tx: &Transaction<'_>,
    thread: &str,
    cursor: i64,
    id: &str,
    revision: u64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO research_handoffs(thread_id,cursor,question_id,revision) VALUES (?1,?2,?3,?4)",
        params![thread, cursor, id, i64::try_from(revision)?],
    )?;
    tx.execute(
        "INSERT INTO research_events(thread_id,cursor,handoff_cursor,turn_cursor) VALUES (?1,?2,?2,?2)",
        params![thread, cursor],
    )?;
    overview::linked(tx, thread, cursor)
}

/// The source is the exact admitted turn (or the original for regeneration).
pub(super) fn link_turn(
    tx: &Transaction<'_>,
    thread: &str,
    source: i64,
    turn: i64,
    cursor: i64,
) -> Result<()> {
    let count = tx.prepare_cached(
        "INSERT INTO research_events(thread_id,cursor,handoff_cursor,turn_cursor)
         SELECT thread_id,?4,handoff_cursor,?3 FROM research_events
         WHERE thread_id=?1 AND cursor=?2",
    )?
    .execute(params![thread, source, turn, cursor])?;
    if count > 0 {
        overview::linked(tx, thread, cursor)?;
    }
    Ok(())
}

/// Workers can finish during an unrelated desk turn. Always follow the local
/// job's origin, including when the result refers to a different remote ID.
pub(super) fn link_worker(
    tx: &Transaction<'_>,
    thread: &str,
    job: &str,
    cursor: i64,
    opens_turn: bool,
) -> Result<()> {
    let count = tx.prepare_cached(
        "INSERT INTO research_events(thread_id,cursor,handoff_cursor,turn_cursor,job_id)
         SELECT j.thread_id,?3,e.handoff_cursor,CASE WHEN ?4 THEN ?3 ELSE j.origin END,j.id
         FROM worker_jobs j JOIN research_events e ON e.thread_id=j.thread_id AND e.cursor=j.origin
         WHERE j.thread_id=?1 AND j.id=?2",
    )?
    .execute(params![thread, job, cursor, opens_turn])?;
    if count > 0 {
        overview::linked(tx, thread, cursor)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
