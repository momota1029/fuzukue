//! A manual operation on provider state, outside the visible transcript.
use super::{active, last_cursor, permission_mode, title, Conversation, Store};
use anyhow::{ensure, Result};
use fuzukue_server_protocol::PermissionMode;
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};

pub(super) fn init(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS desk_compactions (
            thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
            revision TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
            state TEXT NOT NULL DEFAULT 'ready'
         );
         INSERT OR IGNORE INTO desk_compactions(thread_id) SELECT thread_id FROM desk_conversations;",
    )?;
    Ok(())
}

// Rotate the single-use revision even if the provider reuses the session ID.
pub(super) fn reset(tx: &Transaction<'_>, thread: &str) -> Result<()> {
    let changed = tx.execute(
        "INSERT INTO desk_compactions(thread_id) VALUES (?1)
         ON CONFLICT(thread_id) DO UPDATE SET revision = excluded.revision, state = 'ready'
         WHERE state != 'running'",
        [thread],
    )?;
    ensure!(changed == 1, "The conversation is busy");
    Ok(())
}

pub(super) fn running(conn: &Connection, thread: &str) -> Result<bool> {
    Ok(conn.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM desk_compactions WHERE thread_id = ?1 AND state = 'running')",
    )?.query_row([thread], |row| row.get(0))?)
}

pub(super) fn desk_busy(conn: &Connection, thread: &str) -> Result<bool> {
    Ok(active(conn, thread)?.is_some() || running(conn, thread)?)
}

pub(super) fn snapshot(conn: &Connection, thread: &str) -> Result<Option<Value>> {
    Ok(conn.prepare_cached(
        "SELECT c.revision, c.state, d.runtime
         FROM desk_compactions c JOIN desk_conversations d USING(thread_id)
         WHERE c.thread_id = ?1 AND d.resumable = 1",
    )?.query_row([thread], |row| {
        let state: String = row.get(1)?;
        let runtime: String = row.get(2)?;
        if !matches!(runtime.as_str(), "codex" | "claude") {
            return Ok(json!({"state":"unsupported"}));
        }
        if matches!(state.as_str(), "running" | "unsupported") {
            return Ok(json!({"state":state}));
        }
        Ok(json!({"revision":row.get::<_, String>(0)?, "state":state}))
    }).optional()?)
}

#[derive(Debug)]
pub(crate) struct Claim {
    pub thread: String,
    pub session: Conversation,
    pub mode: PermissionMode,
    pub cursor: u64,
    revision: String,
}

#[derive(Debug)]
pub(crate) enum Admission {
    Started(Claim),
    Missing,
    Busy,
    Unavailable,
    Stale,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Completed(Option<u8>),
    Unsupported,
    Failed,
}

impl Store {
    /// Only the service holding the home lease performs recovery. A lost
    /// acknowledgement must never cause another provider operation on restart.
    pub(crate) fn recover_compactions(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute("UPDATE desk_compactions SET state = 'failed' WHERE state = 'running'", [])?;
            Ok(())
        })
    }

    pub(crate) fn claim_compaction(&self, thread: &str, revision: &str) -> Result<Admission> {
        self.write(|tx| {
            if title(tx, thread)?.is_none() {
                return Ok(Admission::Missing);
            }
            if desk_busy(tx, thread)? {
                return Ok(Admission::Busy);
            }
            let Some(session) = Self::read_conversation(tx, thread)? else {
                return Ok(Admission::Unavailable);
            };
            if session.id.is_empty() || !matches!(session.runtime.as_str(), "codex" | "claude") {
                return Ok(Admission::Unavailable);
            }
            let next = tx.query_row(
                "UPDATE desk_compactions SET revision = lower(hex(randomblob(16))), state = 'running'
                 WHERE thread_id = ?1 AND revision = ?2 AND state != 'unsupported' RETURNING revision",
                params![thread, revision], |row| row.get(0),
            ).optional()?;
            let Some(revision) = next else { return Ok(Admission::Stale) };
            Ok(Admission::Started(Claim {
                thread: thread.to_owned(), session, revision,
                mode: permission_mode(tx, thread)?,
                cursor: last_cursor(tx, thread)? as u64,
            }))
        })
    }

    pub(crate) fn finish_compaction(&self, claim: &Claim, outcome: Outcome) -> Result<()> {
        self.write(|tx| {
            let state = match outcome {
                Outcome::Completed(Some(_)) => "completed",
                Outcome::Completed(None) => "awaiting_usage",
                Outcome::Unsupported => "unsupported",
                Outcome::Failed => "failed",
            };
            let changed = tx.execute(
                "UPDATE desk_compactions SET state = ?3
                 WHERE thread_id = ?1 AND revision = ?2 AND state = 'running'",
                params![claim.thread, claim.revision, state],
            )?;
            ensure!(changed == 1, "Stale compaction result");
            if let Outcome::Completed(percent) = outcome {
                Self::write_context_usage(tx, &claim.thread, percent)?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Action, Admission as TurnAdmission};
    use fuzukue_server_protocol::EventBody;
    use std::sync::Barrier;

    fn session(id: &str) -> Conversation {
        Conversation {
            id: id.to_owned(), runtime: "codex".into(), model: Some("fixture".into()),
            model_provider: None, effort: None, fast: false,
        }
    }

    fn revision(db: &Store, thread: &str) -> Result<String> {
        Ok(db.open_work(thread)?["context_compaction"]["revision"].as_str().unwrap().to_owned())
    }

    fn claim(db: &Store, thread: &str) -> Result<Claim> {
        match db.claim_compaction(thread, &revision(db, thread)?)? {
            Admission::Started(claim) => Ok(claim),
            denied => anyhow::bail!("unexpected admission: {denied:?}"),
        }
    }

    #[test]
    fn competing_clients_consume_one_revision_and_exclude_turns() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Store::open(&dir.path().join("db"))?;
        let id = db.create("First")?.id;
        let other = db.create("Other")?.id;
        db.set_conversation(&id, &session("one"))?;
        db.set_conversation(&other, &session("two"))?;
        let key = revision(&db, &id)?;
        assert!(matches!(db.claim_compaction(&other, &key)?, Admission::Stale));
        let barrier = Barrier::new(2);
        let attempt = || {
            barrier.wait();
            db.claim_compaction(&id, &key).unwrap()
        };
        let (a, b) = std::thread::scope(|scope| {
            let peer = scope.spawn(attempt);
            (attempt(), peer.join().unwrap())
        });
        let first = match (a, b) {
            (Admission::Started(claim), Admission::Busy) | (Admission::Busy, Admission::Started(claim)) => claim,
            _ => anyhow::bail!("expected exactly one claim"),
        };
        let second = claim(&db, &other)?;
        assert_eq!(db.admit(&id, "send", "draft")?, TurnAdmission::Busy);
        assert_eq!(db.admit_message(&id, "queue", "draft", &[], true)?, TurnAdmission::Busy);
        assert!(db.open_work(&id)?.get("chat_followups").is_none());
        assert_eq!(db.regenerate_reply(&id, 0)?, Action::Conflict);
        assert_eq!(db.set_permission_mode(&id, PermissionMode::Plan)?, Action::Conflict);
        assert!(db.set_conversation(&id, &session("replacement")).is_err());
        db.enqueue_external_event(&id, "key", "later")?;
        assert!(!db.admit_external_events()?);
        db.finish_compaction(&first, Outcome::Completed(Some(22)))?;
        assert!(matches!(db.claim_compaction(&id, &key)?, Admission::Stale));
        assert_eq!(db.open_work(&other)?["context_compaction"]["state"], "running");
        assert!(db.admit_external_events()?);
        assert!(matches!(db.claim_compaction(&id, &revision(&db, &id)?)?, Admission::Busy));
        db.finish_compaction(&second, Outcome::Failed)?;
        assert_eq!(db.open_work(&id)?["context_used_percent"], 22);
        assert!(matches!(db.admit(&other, "send", "draft")?, TurnAdmission::New(_)));
        Ok(())
    }

    #[test]
    fn keeps_history_todos_and_session_and_never_replays_after_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let id = db.create("Chat")?.id;
        assert!(matches!(db.claim_compaction(&id, "")?, Admission::Unavailable));
        db.admit(&id, "start", "previous question")?;
        let turn = db.active_turn(&id)?.unwrap();
        db.checkpoint(&turn, None, None, &[
            EventBody::ReplyDelta { text: "previous answer".into(), document_edit: None },
            EventBody::TurnFinished { outcome: "completed".into() },
        ])?;
        db.todo_add(&id, "Follow up")?;
        db.set_conversation(&id, &session("native"))?;
        db.set_desk_context_usage(&id, Some(92))?;
        let history = serde_json::to_value(db.get(&id)?)?;
        let initial = db.open_work(&id)?;
        assert_eq!(initial["context_compaction"]["state"], "ready");
        let key = revision(&db, &id)?;
        db.finish_compaction(&claim(&db, &id)?, Outcome::Completed(Some(19)))?;
        drop(db);
        let db = Store::open(&path)?;
        assert_eq!(db.open_work(&id)?["context_used_percent"], 19);
        assert!(matches!(db.claim_compaction(&id, &key)?, Admission::Stale));
        let interrupted = claim(&db, &id)?;
        drop(db);
        let db = Store::open(&path)?;
        db.recover_compactions()?;
        assert_eq!(db.open_work(&id)?["context_compaction"]["state"], "failed");
        assert_eq!(db.open_work(&id)?["context_used_percent"], 19);
        let retry = claim(&db, &id)?;
        assert!(db.finish_compaction(&interrupted, Outcome::Completed(Some(1))).is_err());
        db.finish_compaction(&retry, Outcome::Completed(None))?;
        let work = db.open_work(&id)?;
        assert_eq!(work["context_compaction"]["state"], "awaiting_usage");
        assert!(work.get("context_used_percent").is_none());
        assert_eq!(work["todos"], initial["todos"]);
        assert_eq!(serde_json::to_value(db.get(&id)?)?, history);
        assert_eq!(db.conversation(&id)?, Some(session("native")));
        assert_eq!(db.admit(&id, "next", "continue")?, TurnAdmission::New(4));
        Ok(())
    }

    #[test]
    fn old_database_and_changed_or_unsupported_sessions_do_not_retarget_a_click() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("db");
        let db = Store::open(&path)?;
        let id = db.create("Older desk")?.id;
        db.set_conversation(&id, &session("old"))?;
        db.set_desk_context_usage(&id, Some(99))?;
        db.write(|tx| Ok(tx.execute_batch("DROP TABLE desk_compactions")?))?;
        drop(db);
        let db = Store::open(&path)?;
        let key = revision(&db, &id)?;
        db.set_conversation(&id, &session("new"))?;
        assert!(matches!(db.claim_compaction(&id, &key)?, Admission::Stale));
        let unknown = Conversation { runtime: "other".into(), ..session("new") };
        db.set_conversation(&id, &unknown)?;
        assert!(matches!(db.claim_compaction(&id, &key)?, Admission::Unavailable));
        assert_eq!(db.open_work(&id)?["context_compaction"]["state"], "unsupported");
        assert_eq!(db.open_work(&id)?["context_used_percent"], 99);
        Ok(())
    }
}
