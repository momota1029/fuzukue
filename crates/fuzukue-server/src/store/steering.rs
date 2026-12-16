use super::*;
use fuzukue_server_protocol::Steering;

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_steers (
            thread_id TEXT NOT NULL,
            request_id TEXT NOT NULL,
            turn_cursor INTEGER NOT NULL,
            codex_thread TEXT,
            codex_turn TEXT,
            event_cursor INTEGER,
            PRIMARY KEY (thread_id, request_id),
            FOREIGN KEY (thread_id, turn_cursor) REFERENCES turns(thread_id, cursor) ON DELETE CASCADE
         );
         CREATE INDEX IF NOT EXISTS chat_steers_turn ON chat_steers(thread_id, turn_cursor);",
    )?;
    Ok(())
}

pub(super) fn target(tx: &Transaction<'_>, thread: &str, request: &str, cursor: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO chat_steers (thread_id, request_id, turn_cursor) VALUES (?1, ?2, ?3)",
        params![thread, request, cursor],
    )?;
    Ok(())
}

pub(super) fn owns_event(conn: &Connection, thread: &str, turn: i64, event: u64) -> Result<bool> {
    let Ok(event) = i64::try_from(event) else {
        return Ok(false);
    };
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM chat_steers
         WHERE thread_id = ?1 AND turn_cursor = ?2 AND event_cursor = ?3)",
        params![thread, turn, event],
        |row| row.get(0),
    )?)
}

impl Store {
    pub(crate) fn subscribe_chat_posts(&self) -> tokio::sync::broadcast::Receiver<String> {
        self.1.subscribe()
    }

    pub(crate) fn claim_steer(
        &self,
        turn: &Turn,
        codex_thread: &str,
        codex_turn: &str,
    ) -> Result<Option<(String, String)>> {
        self.write(|tx| {
            let thread = &turn.thread_id;
            let Some((cursor, None, None)) = active(tx, thread)? else {
                return Ok(None);
            };
            if cursor != turn.cursor
                || !Self::read_conversation(tx, thread)?
                    .is_some_and(|saved| saved.runtime == "codex" && saved.id == codex_thread)
            {
                return Ok(None);
            }
            let head: Option<(String, String)> = tx
                .query_row(
                    "SELECT request_id, text FROM chat_followups WHERE thread_id = ?1
                 ORDER BY sequence LIMIT 1",
                    [thread],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((request, text)) = head else {
                return Ok(None);
            };
            // Record the attempt before handing it to the transport. A process
            // crash in between must be treated as potentially delivered.
            let claimed = tx.execute(
                "UPDATE chat_steers SET codex_thread = ?4, codex_turn = ?5
                 WHERE thread_id = ?1 AND request_id = ?2 AND turn_cursor = ?3
                 AND codex_turn IS NULL",
                params![thread, request, cursor, codex_thread, codex_turn],
            )?;
            Ok((claimed == 1).then_some((request, text)))
        })
    }

    pub(crate) fn resolve_steer(
        &self,
        turn: &Turn,
        codex_thread: &str,
        codex_turn: &str,
        request: &str,
        accepted: bool,
    ) -> Result<()> {
        self.write(|tx| {
            let matched: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM chat_steers
                 JOIN turns USING (thread_id) WHERE thread_id = ?1 AND chat_steers.request_id = ?2
                 AND turn_cursor = ?3 AND codex_thread = ?4 AND codex_turn = ?5
                 AND turns.cursor = turn_cursor AND turns.finished = 0 AND event_cursor IS NULL)",
                params![
                    turn.thread_id,
                    request,
                    turn.cursor,
                    codex_thread,
                    codex_turn
                ],
                |row| row.get(0),
            )?;
            anyhow::ensure!(matched, "The Codex steering attempt is no longer active");
            if accepted {
                record(tx, turn, request, true)?;
            } else {
                // A definitive rejection leaves the text at the head of the
                // regular queue, with no further attempts at this turn.
                tx.execute(
                    "DELETE FROM chat_steers WHERE thread_id = ?1 AND request_id = ?2",
                    params![turn.thread_id, request],
                )?;
            }
            Ok(())
        })
    }

    /// A durable follow-up can predate the transport subscription (for
    /// example an attachment posted during startup). Do not let an automatic
    /// recovery or an empty-reply retry jump ahead of it.
    pub(crate) fn has_chat_followup(&self, turn: &Turn) -> Result<bool> {
        self.read(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM chat_followups WHERE thread_id = ?1)
                     OR EXISTS (SELECT 1 FROM chat_steers
                         WHERE thread_id = ?1 AND turn_cursor = ?2 AND codex_turn IS NOT NULL)",
                params![turn.thread_id, turn.cursor],
                |row| row.get(0),
            )?)
        })
    }
}

pub(super) fn finish(tx: &Transaction<'_>, turn: &Turn) -> Result<()> {
    // At most one attempted message can still be awaiting confirmation. The
    // terminal transaction preserves it without executing it again.
    let unconfirmed: Option<(String, String)> = tx.query_row(
        "SELECT request_id, codex_thread FROM chat_steers
         WHERE thread_id = ?1 AND turn_cursor = ?2 AND codex_turn IS NOT NULL AND event_cursor IS NULL",
        params![turn.thread_id, turn.cursor],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    if let Some((request, codex_thread)) = unconfirmed {
        record(tx, turn, &request, false)?;
        // Pending input may still exist on the native conversation. Start the
        // next local turn from the confirmed transcript.
        tx.execute(
            "UPDATE desk_conversations SET resumable = 0
             WHERE thread_id = ?1 AND runtime = 'codex' AND conversation_id = ?2",
            params![turn.thread_id, codex_thread],
        )?;
    }
    tx.execute(
        "DELETE FROM chat_steers WHERE thread_id = ?1 AND turn_cursor = ?2 AND event_cursor IS NULL",
        params![turn.thread_id, turn.cursor],
    )?;
    Ok(())
}

fn record(tx: &Transaction<'_>, turn: &Turn, request: &str, confirmed: bool) -> Result<()> {
    let text: String = tx.query_row(
        "DELETE FROM chat_followups WHERE thread_id = ?1 AND request_id = ?2 RETURNING text",
        params![turn.thread_id, request],
        |row| row.get(0),
    )?;
    let cursor = append(
        tx,
        &turn.thread_id,
        &EventBody::UserMessage {
            client_request_id: request.to_owned(),
            text,
            attachments: Vec::new(),
            regenerates: None,
            steering: Some(Steering {
                turn_cursor: turn.cursor as u64,
                confirmed,
            }),
        },
    )?;
    tx.execute(
        "UPDATE chat_steers SET event_cursor = ?3 WHERE thread_id = ?1 AND request_id = ?2",
        params![turn.thread_id, request, cursor],
    )?;
    Ok(())
}
