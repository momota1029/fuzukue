use std::collections::BTreeMap;

use fuzukue_server_protocol::ThreadPage;

use super::*;

// Use the same predicates in the indexes and in the seek queries.
const TURN_START: &str = "(json_extract(body, '$.type') = 'user_message'
    AND json_extract(body, '$.regenerates') IS NULL)
    OR json_extract(body, '$.type') = 'worker_event'";
pub(super) const PROMPT_EVENT: &str =
    "json_extract(body, '$.type') IN ('question', 'approval', 'worker_prompt')";
const MAIN_DOCUMENT: &str = "json_extract(body, '$.type') = 'document_created'
    AND json_extract(body, '$.main_document_id') IS NOT NULL";
const NEW_MAIN_DOCUMENT: &str = "json_extract(new.body, '$.type') = 'document_created'
    AND json_extract(new.body, '$.main_document_id') IS NOT NULL";
pub(super) const SCHEMA_VERSION: u32 = 16;
const PAGE_EVENTS: i64 = 96;
const LATEST_PAGE_EVENTS: i64 = 24;
const LATEST_PAGE_BODY_BYTES: i64 = 32 * 1024;

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(&format!(
        "CREATE INDEX IF NOT EXISTS event_turn_starts ON events(thread_id, cursor)
             WHERE {TURN_START};
         CREATE INDEX IF NOT EXISTS event_prompts
             ON events(thread_id, json_extract(body, '$.prompt_id'), cursor)
             WHERE {PROMPT_EVENT};
         CREATE TABLE IF NOT EXISTS unopened_chat_documents (
             thread_id TEXT NOT NULL,
             cursor INTEGER NOT NULL,
             request_id TEXT NOT NULL,
             PRIMARY KEY (thread_id, cursor),
             FOREIGN KEY (thread_id, cursor) REFERENCES events(thread_id, cursor) ON DELETE CASCADE
         );
         CREATE INDEX IF NOT EXISTS unopened_chat_documents_request
             ON unopened_chat_documents(request_id);
         INSERT OR IGNORE INTO unopened_chat_documents
             SELECT thread_id, cursor,
                 'worker:open-created-document:' || json_extract(body, '$.event_id')
             FROM events WHERE {MAIN_DOCUMENT}
                 AND json_extract(body, '$.conversation_id') = thread_id
                 AND NOT EXISTS (
                     SELECT 1 FROM editor_tab_requests WHERE request_id =
                         'worker:open-created-document:' || json_extract(body, '$.event_id')
                 );
         CREATE TRIGGER IF NOT EXISTS queue_unopened_chat_document
             AFTER INSERT ON events
             WHEN {NEW_MAIN_DOCUMENT} AND json_extract(new.body, '$.conversation_id') = new.thread_id
         BEGIN
             INSERT INTO unopened_chat_documents VALUES (
                 new.thread_id, new.cursor,
                 'worker:open-created-document:' || json_extract(new.body, '$.event_id')
             );
         END;
         CREATE TRIGGER IF NOT EXISTS dequeue_opened_chat_document
             AFTER INSERT ON editor_tab_requests
             WHEN new.request_id GLOB 'worker:open-created-document:*'
         BEGIN
             DELETE FROM unopened_chat_documents WHERE request_id = new.request_id;
         END;
         PRAGMA user_version = {SCHEMA_VERSION};",
    ))?;
    Ok(())
}

impl Store {
    // Keep the last eight exchanges even when unrelated work has filled many
    // transcript pages. Interleaved worker reports belong only in the UI.
    pub(crate) fn break_history(&self, id: &str) -> Result<Option<Thread>> {
        self.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            let Some(mut thread) = thread_snapshot(&tx, id)? else { return Ok(None) };
            let mut query = tx.prepare_cached(
                "WITH recent AS (
                   SELECT cursor, coalesce((SELECT min(n.cursor) FROM turns n
                     WHERE n.thread_id = ?1 AND n.cursor > t.cursor), 9223372036854775807) AS stop
                   FROM turns t WHERE thread_id = ?1 AND request_id GLOB 'break:*'
                   ORDER BY cursor DESC LIMIT 8
                 ), reports AS (
                   SELECT cursor, body FROM events WHERE thread_id = ?1
                     AND cursor > (SELECT coalesce(max(cursor),0)-512 FROM events WHERE thread_id = ?1)
                     AND (json_extract(body,'$.type') = 'result_linked' OR
                        (json_extract(body,'$.type') = 'progress' AND
                         json_extract(body,'$.worker_report.kind') IN ('milestone','outcome')))
                   ORDER BY cursor DESC LIMIT 24
                 )
                 SELECT e.cursor, e.body FROM recent r JOIN events e
                   ON e.thread_id = ?1 AND e.cursor >= r.cursor AND e.cursor < r.stop
                   WHERE json_extract(e.body,'$.type') IN ('user_message','reply_delta','turn_finished')
                 UNION ALL SELECT cursor, body FROM reports ORDER BY 1",
            )?;
            thread.events = query.query_map([id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?.map(decode_event).collect::<Result<_>>()?;
            Ok(Some(thread))
        })
    }


    /// Each original user message contributes at least one retained event.
    /// Include one extra source because a pending regeneration drops its own
    /// original message. Start at a whole turn, never at a replacement reply.
    pub(crate) fn desk_events(&self, turn: &Turn, limit: usize) -> Result<Vec<Event>> {
        self.read(|conn| {
            let id = &turn.thread_id;
            title(conn, id)?.context("Missing active thread")?;
            let start: i64 = conn
                .prepare_cached(&format!(
                    "SELECT cursor FROM events WHERE thread_id = ?1 AND cursor < ?2
                     AND ({TURN_START}) AND json_extract(body, '$.type') = 'user_message'
                     ORDER BY cursor DESC LIMIT 1 OFFSET ?3"
                ))?
                .query_row(params![id, turn.cursor, i64::try_from(limit)?], |row| {
                    row.get(0)
                })
                .optional()?
                .unwrap_or(0);
            let mut query = conn.prepare_cached(
                "SELECT cursor, body FROM events
                 WHERE thread_id = ?1 AND cursor >= ?2 AND cursor <= ?3
                   AND json_extract(body, '$.type') IN
                       ('user_message','reply_delta','question','answered','turn_finished')
                 ORDER BY cursor",
            )?;
            let rows = query.query_map(params![id, start, turn.cursor], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.map(decode_event).collect()
        })
    }

    pub(crate) fn thread_page(
        &self,
        id: &str,
        before: Option<u64>,
        pending_request: Option<&str>,
    ) -> Result<Option<ThreadPage>> {
        self.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            let page = thread_page(
                &tx, id, before, pending_request,
                if before.is_none() { LATEST_PAGE_EVENTS } else { PAGE_EVENTS },
                before.is_none().then_some(LATEST_PAGE_BODY_BYTES),
            )?;
            tx.commit()?;
            Ok(page)
        })
    }
}

fn thread_page(
    conn: &Connection,
    id: &str,
    before: Option<u64>,
    pending_request: Option<&str>,
    event_limit: i64,
    body_budget: Option<i64>,
) -> Result<Option<ThreadPage>> {
    let Some(thread) = thread_snapshot(conn, id)? else {
        return Ok(None);
    };
    let through = match before {
        Some(cursor) => i64::try_from(cursor)? - 1,
        None => last_cursor(conn, id)?,
    };
    // Seek from the upper bound using the existing (thread_id, cursor) primary key.
    // Choose a replay boundary at or before the target without decoding discarded rows.
    let target: Option<i64> = conn.query_row(
        "SELECT min(cursor) FROM (
             SELECT cursor FROM events WHERE thread_id = ?1 AND cursor <= ?2
             ORDER BY cursor DESC LIMIT ?3
         )",
        params![id, through, event_limit],
        |row| row.get(0),
    )?;
    let mut page = ThreadPage {
        thread,
        older: None,
        worker_context: Vec::new(),
        unopened_documents: Vec::new(),
        confirmed_post: None,
    };
    let Some(target) = target else {
        return Ok(Some(page));
    };
    let mut start: i64 = conn
        .prepare_cached(&format!(
            "SELECT cursor FROM events WHERE thread_id = ?1 AND cursor <= ?2 AND ({TURN_START})
         ORDER BY cursor DESC LIMIT 1",
        ))?
        .query_row(params![id, target], |row| row.get(0))
        .optional()?
        .unwrap_or(0);
    if let Some(budget) = body_budget {
        // Keep a replayable suffix of whole turns. Always include the latest turn,
        // even if its visible messages exceed the soft byte budget.
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT cursor, length(CAST(body AS BLOB)), ({TURN_START}) IS TRUE
             FROM events WHERE thread_id = ?1 AND cursor >= ?2 AND cursor <= ?3
             ORDER BY cursor DESC",
        ))?;
        let mut rows = stmt.query(params![id, start, through])?;
        let mut bytes = 0;
        let mut boundary = None;
        while let Some(row) = rows.next()? {
            bytes += row.get::<_, i64>(1)?;
            if bytes > budget {
                if let Some(cursor) = boundary {
                    start = cursor;
                    break;
                }
            }
            if row.get::<_, bool>(2)? {
                boundary = Some(row.get::<_, i64>(0)?);
            }
        }
    }
    let mut stmt = conn.prepare_cached(
        "SELECT cursor, body FROM events WHERE thread_id = ?1 AND cursor >= ?2 AND cursor <= ?3
         ORDER BY cursor",
    )?;
    page.thread.events = stmt
        .query_map(params![id, start, through], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .map(decode_event)
        .collect::<Result<_>>()?;
    let first = page
        .thread
        .events
        .first()
        .expect("the target event is in the page")
        .cursor as i64;
    let has_older: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE thread_id = ?1 AND cursor < ?2)",
        params![id, first],
        |row| row.get(0),
    )?;
    if has_older {
        page.older = Some(first as u64);
        page.worker_context = worker_context(conn, &page.thread, first, before.is_none())?;
        if before.is_none() {
            // Opening a generated document is already idempotent. Carry only work that
            // the client would otherwise miss by starting later in the conversation.
            let mut stmt = conn.prepare_cached(
                "SELECT cursor FROM unopened_chat_documents
                 WHERE thread_id = ?1 AND cursor < ?2 ORDER BY cursor",
            )?;
            page.unopened_documents = stmt
                .query_map(params![id, first], |row| Ok(row.get::<_, i64>(0)? as u64))?
                .collect::<rusqlite::Result<_>>()?;
            if let Some(request) = pending_request {
                page.confirmed_post = conn.query_row(
                    "SELECT request_id FROM turns WHERE thread_id = ?1 AND request_id = ?2 AND cursor < ?3",
                    params![id, request, first], |row| row.get(0),
                ).optional()?;
            }
        }
    }
    Ok(Some(page))
}

fn worker_context(
    conn: &Connection,
    thread: &Thread,
    first: i64,
    include_open: bool,
) -> Result<Vec<Event>> {
    let id = &thread.id;
    let mut open = Vec::new();
    if include_open {
        let mut stmt = conn.prepare_cached(
            "SELECT prompt.id FROM worker_jobs job JOIN worker_prompts prompt ON prompt.job_id = job.id
             WHERE job.thread_id = ?1 AND job.outcome IS NULL AND prompt.closed = 0",
        )?;
        open = stmt
            .query_map([id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
    }
    let resolutions = thread.events.iter().filter_map(|event| match &event.body {
        EventBody::ApprovalDecided { prompt_id, .. }
        | EventBody::WorkerAnswered { prompt_id, .. }
        | EventBody::Answered { prompt_id, .. }
        | EventBody::PromptClosed { prompt_id } => Some(prompt_id),
        _ => None,
    });
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT cursor, body FROM events
         WHERE thread_id = ?1 AND json_extract(body, '$.prompt_id') = ?2 AND cursor < ?3
         AND {PROMPT_EVENT} AND json_extract(body, '$.type') = 'worker_prompt'
         ORDER BY cursor DESC LIMIT 1",
    ))?;
    let mut events = BTreeMap::new();
    for prompt in open.iter().chain(resolutions) {
        if let Some(row) = stmt
            .query_row(params![id, prompt, first], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?
        {
            let event = decode_event(Ok(row))?;
            events.insert(event.cursor, event);
        }
    }
    Ok(events.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn complete_turn(store: &Store, id: &str, number: usize) -> Result<()> {
        assert!(matches!(
            store.admit(id, &format!("request-{number}"), "Question")?,
            Admission::New(_)
        ));
        let turn = store.active_turn(id)?.context("Missing admitted turn")?;
        store.checkpoint(
            &turn,
            None,
            None,
            &[
                EventBody::ReplyDelta {
                    text: "Answer".into(),
                    document_edit: None,
                },
                EventBody::TurnFinished {
                    outcome: "completed".into(),
                },
            ],
        )
    }

    #[test]
    fn desk_history_reads_only_the_relevant_suffix_of_a_long_thread() -> Result<()> {
        let store = Store::open(Path::new(":memory:"))?;
        let id = store.create("Long conversation")?.id;
        store.write(|tx| {
            tx.execute(
                "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x < 43200)
                 INSERT INTO events SELECT ?1, x, CASE x % 108
                   WHEN 1 THEN json_object('type','user_message','text','question','client_request_id',cast(x AS TEXT))
                   WHEN 107 THEN json_object('type','reply_delta','text','answer')
                   WHEN 0 THEN json_object('type','turn_finished','outcome','completed')
                   ELSE json_object('type','reply_preview','replace',json('false'),'text',printf('%0240d',x))
                 END FROM n", [&id],
            )?;
            Ok(())
        })?;
        store.admit(&id, "next", "another question")?;
        let turn = store.active_turn(&id)?.unwrap();
        let start = std::time::Instant::now();
        let all = store.get(&id)?.unwrap().events;
        let full = start.elapsed();
        let start = std::time::Instant::now();
        let history = crate::desk::history(&store, &turn)?;
        eprintln!(
            "Desk full read {full:?}, bounded history {:?}",
            start.elapsed()
        );
        let expected = all
            .iter()
            .rev()
            .skip(1)
            .filter(|event| {
                matches!(
                    event.body,
                    EventBody::UserMessage { .. } | EventBody::ReplyDelta { .. }
                )
            })
            .take(24)
            .map(|e| e.cursor)
            .collect::<Vec<_>>();
        assert_eq!(
            history.iter().rev().map(|e| e.cursor).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(store.desk_events(&turn, 24)?.len(), 25 * 3 + 1);
        store.write(|tx| {
            for job_id in ["first", "second"] {
                append(tx, &id, &EventBody::ResultLinked {
                    toryo_host: "fixture".into(), result_id: "result".into(), job_id: job_id.into(),
                })?;
            }
            Ok(())
        })?;
        let start = std::time::Instant::now();
        let link = store.result_link(&id, "result")?;
        eprintln!("result_link elapsed_ms={:.3}", start.elapsed().as_secs_f64() * 1000.);
        assert_eq!(link, Some(("fixture".into(), "first".into())));
        assert!(store.result_link("other-thread", "result")?.is_none());
        assert!(store.result_link(&id, "unknown")?.is_none());
        Ok(())
    }

    #[test]
    fn tab_switch_payload_stays_small_with_long_chat_and_worker_instructions() -> Result<()> {
        use fuzukue_server_protocol::Response;
        use std::time::Instant;

        let store = Store::open(Path::new(":memory:"))?;
        let id = store.create("Release planning")?.id;
        let instruction = format!(
            "Review the deployment plan\n{}",
            "Preserve rollback options and capture validation results. ".repeat(1000)
        );
        for number in 0..300 {
            complete_turn(&store, &id, number)?;
            if number == 296 {
                assert!(matches!(
                    store.admit(&id, "long-message", &instruction)?,
                    Admission::New(_)
                ));
                let turn = store.active_turn(&id)?.unwrap();
                store.delegate(
                    &id,
                    "project",
                    &serde_json::json!({"instruction": instruction}),
                    2,
                )?;
                store.checkpoint(
                    &turn,
                    None,
                    None,
                    &[EventBody::TurnFinished {
                        outcome: "completed".into(),
                    }],
                )?;
            }
        }

        let started = Instant::now();
        let previous_page = store.read(|conn| thread_page(conn, &id, None, None, PAGE_EVENTS, None))?.unwrap();
        let before = serde_json::to_vec(&Response::ThreadPage { page: previous_page })?.len()
            + serde_json::to_vec(&Response::OpenWork { thread_id: id.clone(), work: store.open_work(&id)? })?.len();
        let before_time = started.elapsed();
        let started = Instant::now();
        let page = store.thread_page(&id, None, None)?.unwrap();
        let older = page.older.unwrap();
        assert_eq!(page.thread.events.last().unwrap().cursor, store.last_cursor(&id)?.unwrap());
        let after = serde_json::to_vec(&Response::ThreadPage { page })?.len();
        eprintln!("Tab switch history and work JSON: {before} -> {after} bytes ({before_time:?} -> {:?})", started.elapsed());
        assert!(before > 100 * 1024, "fixture yielded only {before} bytes");
        assert!(after < 8 * 1024 && after < before / 10, "switch yielded {after} bytes");
        let previous = store.thread_page(&id, Some(older), None)?.unwrap();
        assert!(previous.thread.events.iter().any(|event| matches!(
            &event.body, EventBody::UserMessage { text, .. } if text == &instruction
        )));
        Ok(())
    }

    #[test]
    fn history_pages_migrate_v15_and_keep_turns_and_cursor_identity() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let store = Store::open(&path)?;
        let id = store.create("Old conversation")?.id;
        store.write(|tx| {
            for name in ["opened", "unopened"] {
                let document = fuzukue_server_protocol::Document {
                    id: name.into(), display_name: format!("{name}.md"), parent: None,
                    locator: fuzukue_server_protocol::DocumentLocator {
                        toryo_id: "test".into(), root_id: "documents".into(),
                        relative_path: format!("{name}.md"),
                    },
                };
                append(tx, &id, &EventBody::DocumentCreated {
                    creation: fuzukue_server_protocol::DocumentCreation {
                        event_id: name.into(), conversation_id: id.clone(), operation_id: name.into(),
                        main_document_id: Some(document.id.clone()), documents: vec![document],
                        main_explicit: true,
                    },
                })?;
            }
            tx.execute(
                "INSERT INTO editor_tab_requests VALUES (1, 'worker:open-created-document:opened', '', '')",
                [],
            )?;
            Ok(())
        })?;
        for number in 0..100 {
            complete_turn(&store, &id, number)?;
        }
        let original = serde_json::to_value(store.get(&id)?.unwrap())?;
        store.write(|tx| {
            // Remove the later schema additions to build the old database fixture.
            tx.execute_batch(
                "DROP INDEX event_turn_starts;
                 DROP INDEX event_prompts;
                 DROP TRIGGER queue_unopened_chat_document;
                 DROP TRIGGER dequeue_opened_chat_document;
                 DROP TABLE unopened_chat_documents;
                 ALTER TABLE conversation_models DROP COLUMN backend;
                 ALTER TABLE conversation_models DROP COLUMN effort;
                 ALTER TABLE desk_conversations DROP COLUMN resumable;
                 PRAGMA user_version = 15;",
            )?;
            Ok(())
        })?;
        drop(store);

        let store = Store::open(&path)?;
        let backups = std::fs::read_dir(path.parent().unwrap())?
            .collect::<std::io::Result<Vec<_>>>()?;
        let backup = backups
            .iter()
            .find(|entry| entry.file_name().to_string_lossy().contains(".pre-schema-15-"))
            .expect("schema 15 backup");
        let snapshot = rusqlite::Connection::open(backup.path().join(path.file_name().unwrap()))?;
        let previous: u32 = snapshot.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let events: i64 = snapshot.query_row("SELECT count(*) FROM events", [], |row| row.get(0))?;
        assert_eq!(previous, 15);
        assert_eq!(usize::try_from(events)?, original["events"].as_array().unwrap().len());
        assert_eq!(serde_json::to_value(store.get(&id)?.unwrap())?, original);
        assert_eq!(
            store.admit(&id, "request-0", "Question")?,
            Admission::Replay(3)
        );
        let latest = store.thread_page(&id, None, Some("request-0"))?.unwrap();
        assert_eq!(latest.confirmed_post.as_deref(), Some("request-0"));
        assert_eq!(latest.thread.events.len(), LATEST_PAGE_EVENTS as usize);
        assert_eq!(latest.thread.events.last().unwrap().cursor, 302);
        assert_eq!(latest.unopened_documents, [2]);
        store.write(|tx| {
            tx.execute(
                "INSERT INTO editor_tab_requests VALUES (2, 'worker:open-created-document:unopened', '', '')",
                [],
            )?;
            Ok(())
        })?;
        assert!(store
            .thread_page(&id, None, None)?
            .unwrap()
            .unopened_documents
            .is_empty());
        let mut reconstructed = latest.thread.events;
        let mut before = latest.older;
        while let Some(cursor) = before {
            let mut page = store.thread_page(&id, before, None)?.unwrap();
            assert_eq!(page.thread.events.last().unwrap().cursor + 1, cursor);
            if page.older.is_some() {
                assert!(matches!(
                    page.thread.events[0].body,
                    EventBody::UserMessage {
                        regenerates: None,
                        ..
                    }
                ));
            }
            page.thread.events.append(&mut reconstructed);
            reconstructed = page.thread.events;
            before = page.older;
        }
        assert_eq!(serde_json::to_value(reconstructed)?, original["events"]);
        store.read(|conn| {
            let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
            assert_eq!(version, crate::store::SCHEMA_VERSION);
            let violation = conn.prepare("PRAGMA foreign_key_check")?.exists([])?;
            assert!(!violation);
            let plan: String = conn.query_row(
                &format!(
                    "EXPLAIN QUERY PLAN SELECT cursor FROM events
                 WHERE thread_id = ?1 AND cursor <= ?2 AND ({TURN_START})
                 ORDER BY cursor DESC LIMIT 1",
                ),
                params![id, 250],
                |row| row.get(3),
            )?;
            assert!(plan.contains("event_turn_starts"), "{plan}");
            Ok(())
        })?;
        drop(store);
        assert_eq!(
            serde_json::to_value(Store::open(&path)?.get(&id)?.unwrap())?,
            original
        );
        Ok(())
    }

    #[test]
    fn history_pages_include_regeneration_origin_and_cross_page_worker_prompts() -> Result<()> {
        let store = Store::open(Path::new(":memory:"))?;
        let id = store.create("Current conversation")?.id;
        assert!(matches!(
            store.admit(&id, "first", "Delegate")?,
            Admission::New(1)
        ));
        let turn = store.active_turn(&id)?.unwrap();
        let (job, _) =
            store.delegate(&id, "test", &serde_json::json!({"instruction":"Work"}), 2)?;
        let worker = store
            .active_workers()?
            .into_iter()
            .find(|worker| worker.id == job)
            .unwrap();
        store.checkpoint_worker(
            &worker,
            None,
            &[
                EventBody::WorkerPrompt {
                    job_id: job.clone(),
                    prompt_id: "approval".into(),
                    kind: PromptKind::Approval,
                    text: "Approve?".into(),
                    approval_choices: Some(vec![true, false]),
                },
                EventBody::WorkerPrompt {
                    job_id: job,
                    prompt_id: "question".into(),
                    kind: PromptKind::Question,
                    text: "Continue?".into(),
                    approval_choices: None,
                },
            ],
        )?;
        store.checkpoint(
            &turn,
            None,
            None,
            &[EventBody::TurnFinished {
                outcome: "completed".into(),
            }],
        )?;
        for number in 0..100 {
            complete_turn(&store, &id, number)?;
        }
        assert!(matches!(
            store.approve(&id, "approval", true)?,
            Action::Accepted(_)
        ));
        let last = store.last_cursor(&id)?.unwrap();
        assert!(matches!(
            store.regenerate_reply(&id, last)?,
            Action::Accepted(_)
        ));
        let regenerated = store.active_turn(&id)?.unwrap();
        store.checkpoint(
            &regenerated,
            None,
            None,
            &[
                EventBody::ReplyDelta {
                    text: "Edited answer".into(),
                    document_edit: None,
                },
                EventBody::Question {
                    prompt_id: "desk".into(),
                    text: "More?".into(),
                },
            ],
        )?;
        // Leave an active reply with more than one page of deltas.
        let deltas = vec![
            EventBody::ReplyDelta {
                text: ".".into(),
                document_edit: None
            };
            PAGE_EVENTS as usize
        ];
        store.checkpoint(&regenerated, None, Some("desk"), &deltas)?;
        let page = store.thread_page(&id, None, None)?.unwrap();
        assert!(page.thread.active);
        assert_eq!(page.thread.pending.unwrap().id, "desk");
        assert!(page.older.is_some());
        assert!(page.thread.events.len() > PAGE_EVENTS as usize);
        assert!(matches!(
            page.thread.events[0].body,
            EventBody::UserMessage {
                regenerates: None,
                ..
            }
        ));
        assert!(page.thread.events.iter().any(|event| matches!(
            event.body,
            EventBody::UserMessage {
                regenerates: Some(_),
                ..
            }
        )));
        assert_eq!(page.worker_context.len(), 2);
        assert!(page
            .worker_context
            .iter()
            .all(|event| event.cursor < page.older.unwrap()));
        Ok(())
    }
}
