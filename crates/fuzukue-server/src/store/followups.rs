//! Keep queued text out of the provider's Turn and out of immutable history.
//! The existing per-turn JSON checkpoint also survives tab changes and restarts.
use super::*;
use fuzukue_server_protocol::{ChatFollowup, FollowupChange, MAX_MESSAGE_ATTACHMENTS};

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Queue {
    pub(super) items: Vec<ChatFollowup>,
    // Only keep the IDs until this turn ends. A delayed retry of a queued
    // message must never bring back a correction the user already cancelled.
    cancelled: Vec<String>,
}

pub(super) fn load(conn: &Connection, thread: &str, cursor: i64) -> Result<Queue> {
    let value: Option<String> = conn.query_row(
        "SELECT json_extract(work, '$.chat_followups') FROM turns
         WHERE thread_id = ?1 AND cursor = ?2 AND finished = 0",
        params![thread, cursor],
        |row| row.get(0),
    )?;
    Ok(value.map(|value| serde_json::from_str(&value)).transpose()?.unwrap_or_default())
}

impl Store {
    // Only a server-generated follow-up can point at the turn it interrupted.
    // Preserve that context even if the desk resumes with a different model.
    pub(crate) fn reporting_job(&self, turn: &Turn) -> Result<Option<String>> {
        let Some(cursor) = turn.request_id.strip_prefix("followups:") else {
            return Ok(None);
        };
        self.read(|conn| Ok(conn.query_row(
            "SELECT json_extract(body, '$.job_id') FROM events
             WHERE thread_id = ?1 AND cursor = ?2 AND cursor < ?3
               AND json_extract(body, '$.type') = 'worker_event'",
            params![turn.thread_id, cursor.parse::<i64>()?, turn.cursor],
            |row| row.get(0),
        ).optional()?))
    }

    pub(crate) fn change_followup(
        &self,
        thread: &str,
        cursor: u64,
        id: &str,
        change: FollowupChange,
    ) -> Result<Action> {
        self.write(|tx| {
            let Some((current, _, _)) = active(tx, thread)? else {
                return Ok(if title(tx, thread)?.is_some() { Action::Conflict } else { Action::Missing });
            };
            if current as u64 != cursor {
                return Ok(Action::Conflict);
            }
            let mut saved = load(tx, thread, current)?;
            if saved.cancelled.iter().any(|cancelled| cancelled == id) {
                return Ok(Action::Conflict);
            }
            let queue = &mut saved.items;
            let index = queue.iter().position(|entry| entry.id == id);
            match change {
                FollowupChange::Queue { text, attachment_ids } => {
                    if let Some(index) = index {
                        let entry = &queue[index];
                        return Ok(
                            if entry.text == text
                                && entry.attachments.iter().map(|file| &file.id).eq(&attachment_ids)
                            {
                                Action::Accepted(cursor)
                            } else {
                                Action::Conflict
                            },
                        );
                    }
                    let mut attachments = Vec::new();
                    let mut ids: std::collections::HashSet<_> =
                        queue.iter().flat_map(|entry| entry.attachments.iter().map(|file| &file.id)).collect();
                    for file in &attachment_ids {
                        if !ids.insert(file) || ids.len() > MAX_MESSAGE_ATTACHMENTS {
                            return Ok(Action::Conflict);
                        }
                        let Some(file) = attachments::get(tx, thread, file, true)? else {
                            return Ok(Action::Missing);
                        };
                        attachments.push(file);
                    }
                    queue.push(ChatFollowup { id: id.into(), revision: 1, text, attachments });
                }
                FollowupChange::Edit { revision, text } => {
                    let Some(index) = index.filter(|&i| queue[i].revision == revision) else {
                        return Ok(Action::Conflict);
                    };
                    queue[index].text = text;
                    queue[index].revision += 1;
                }
                FollowupChange::Cancel { revision } => {
                    let Some(index) = index.filter(|&i| queue[i].revision == revision) else {
                        return Ok(Action::Conflict);
                    };
                    saved.cancelled.push(queue.remove(index).id);
                }
            }
            let encoded = serde_json::to_string(&saved)?;
            // Keep the combined message within the normal input budget.
            if encoded.len() > 1024 * 1024 {
                return Ok(Action::Conflict);
            }
            tx.execute(
                "UPDATE turns SET work = json_set(coalesce(work, '{}'), '$.chat_followups', json(?3))
                 WHERE thread_id = ?1 AND cursor = ?2",
                params![thread, current, encoded],
            )?;
            Ok(Action::Accepted(cursor))
        })
    }
}

/// Called only after appending TurnFinished and before releasing the write lock.
pub(super) fn deliver(tx: &Transaction<'_>, turn: &Turn, queue: Vec<ChatFollowup>) -> Result<()> {
    let request = format!("followups:{}", turn.cursor);
    let text = queue.iter().map(|entry| entry.text.as_str()).collect::<Vec<_>>().join("\n\n");
    let attachments: Vec<_> = queue.into_iter().flat_map(|entry| entry.attachments).collect();
    for file in &attachments {
        tx.execute("UPDATE attachments SET sent = 1 WHERE id = ?1", [&file.id])?;
    }
    create_turn(tx, &turn.thread_id, &request, &request, &text, attachments)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn queue(text: &str) -> FollowupChange {
        FollowupChange::Queue { text: text.into(), attachment_ids: Vec::new() }
    }

    fn finished(outcome: &str) -> EventBody {
        EventBody::TurnFinished { outcome: outcome.into() }
    }

    #[test]
    fn followups_survive_checkpoints_and_deliver_once_in_order_before_external_events() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("chat.db");
        let store = Store::open(&path)?;
        let thread = &store.create("Corrections")?.id;
        store.admit(thread, "original", "start")?;
        let turn = store.active_turn(thread)?.unwrap();
        for (id, text) in [("z", "first"), ("a", "cancel me"), ("c", "third"), ("c", "third")] {
            assert_eq!(store.change_followup(thread, 1, id, queue(text))?, Action::Accepted(1));
        }
        assert_eq!(store.change_followup(thread, 1, "c", queue("different"))?, Action::Conflict);
        assert_eq!(
            store.change_followup(thread, 1, "z", FollowupChange::Edit { revision: 1, text: "edited".into() })?,
            Action::Accepted(1)
        );
        assert_eq!(
            store.change_followup(thread, 1, "z", FollowupChange::Cancel { revision: 1 })?,
            Action::Conflict
        );
        assert_eq!(
            store.change_followup(thread, 1, "a", FollowupChange::Cancel { revision: 1 })?,
            Action::Accepted(1)
        );
        assert_eq!(store.change_followup(thread, 1, "a", queue("cancel me"))?, Action::Conflict);
        let work = json!({"desk_backend":"codex"});
        store.checkpoint(
            &turn,
            Some(&work),
            None,
            &[EventBody::ReplyPreview { text: "live".into(), replace: true }],
        )?;
        store.enqueue_external_event(thread, "later", "notification")?;
        drop(store);

        let store = Store::open(&path)?;
        let recovered = store.active_turn(thread)?.unwrap();
        assert_eq!(recovered.work, Some(work));
        assert_eq!(recovered.text, "start");
        assert_eq!(
            store.open_work(thread)?["desk"]["followups"],
            json!([
                {"id":"z","revision":2,"text":"edited"}, {"id":"c","revision":1,"text":"third"}
            ])
        );
        assert_eq!(store.events_after(thread, 0)?.len(), 2);
        store.checkpoint(&recovered, None, None, &[finished("completed")])?;
        assert!(!store.admit_external_events()?);
        assert!(store.checkpoint(&turn, None, None, &[finished("completed")]).is_err());
        let events = store.events_after(thread, 2)?;
        assert_eq!(events.len(), 2);
        assert!(matches!(events[0].body, EventBody::TurnFinished { .. }));
        assert!(matches!(&events[1].body, EventBody::UserMessage { text, .. } if text == "edited\n\nthird"));
        assert_eq!(store.change_followup(thread, 1, "late", queue("late"))?, Action::Conflict);
        let next = store.active_turn(thread)?.unwrap();
        assert_eq!(next.source(), "user");
        assert_eq!(next.text, "edited\n\nthird");
        assert_eq!(store.open_work(thread)?["desk"]["followups"], json!([]));
        store.checkpoint(&next, None, None, &[finished("completed")])?;
        assert!(store.admit_external_events()?);
        Ok(())
    }

    #[test]
    fn followups_cancel_last_and_isolate_threads_on_failure_or_stop() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let one = &db.create("One")?.id;
        let two = &db.create("Two")?.id;
        for id in [one, two] {
            db.admit(id, "request", "start")?;
            db.change_followup(id, 1, "id", queue(id))?;
        }
        db.change_followup(one, 1, "id", FollowupChange::Cancel { revision: 1 })?;
        db.checkpoint(&db.active_turn(one)?.unwrap(), None, None, &[finished("failed")])?;
        assert!(db.active_turn(one)?.is_none());
        db.cancel(two)?;
        db.checkpoint(&db.active_turn(two)?.unwrap(), None, None, &[finished("cancelled")])?;
        assert_eq!(db.active_turn(two)?.unwrap().text, *two);
        Ok(())
    }

    #[test]
    fn followup_during_approval_cannot_answer_the_prompt_or_steer_the_turn() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let id = &db.create("Approval")?.id;
        db.admit(id, "request", "start")?;
        let turn = db.active_turn(id)?.unwrap();
        db.checkpoint(
            &turn,
            None,
            Some("choice"),
            &[EventBody::Approval { prompt_id: "choice".into(), text: "Allow?".into() }],
        )?;
        assert_eq!(db.change_followup(id, 1, "correction", queue("later"))?, Action::Accepted(1));
        assert_eq!(db.get(id)?.unwrap().pending.unwrap().id, "choice");
        assert!(db.prompt_decision(&turn, "choice")?.is_none());
        db.approve(id, "choice", false)?;
        assert_eq!(db.active_turn(id)?.unwrap().text, "start");
        db.checkpoint(&turn, None, None, &[finished("completed")])?;
        assert_eq!(db.active_turn(id)?.unwrap().text, "later");
        Ok(())
    }

    #[test]
    fn followup_attachments_are_protected_until_delivery_or_cancel() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let id = &db.create("Files")?.id;
        db.admit(id, "request", "start")?;
        let file = Attachment {
            thread_id: id.clone(),
            id: "image".into(),
            name: "file.png".into(),
            media_type: "image/png".into(),
            size: 4,
            uploaded_at: 100,
        };
        db.insert_attachment(&file)?;
        let change = FollowupChange::Queue { text: "attached".into(), attachment_ids: vec![file.id.clone()] };
        assert_eq!(db.change_followup(id, 1, "next", change)?, Action::Accepted(1));
        assert!(matches!(db.remove_attachment(id, &file.id)?, AttachmentRemoval::Queued));
        db.checkpoint(&db.active_turn(id)?.unwrap(), None, None, &[finished("failed")])?;
        assert_eq!(db.attachment(id, &file.id)?, Some(file.clone()));
        assert_eq!(db.active_turn(id)?.unwrap().attachments, vec![file.clone()]);
        assert!(matches!(db.remove_attachment(id, &file.id)?, AttachmentRemoval::Unlinked));
        assert!(db.attachment(id, &file.id)?.is_some());
        Ok(())
    }
}
