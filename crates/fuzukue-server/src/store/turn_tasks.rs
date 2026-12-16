//! In-memory activity for the current desk turn. This never enters the event log.
use super::{Store, Turn};
use anyhow::Result;
use fuzukue_server_protocol::turn_tasks::DeskTasks;
use rusqlite::params;

pub(super) struct ActiveTasks {
    pub(super) cursor: i64,
    pub(super) request: String,
    pub(super) tasks: DeskTasks,
}

impl Store {
    pub(crate) fn publish_desk_tasks(&self, turn: &Turn, tasks: &DeskTasks) -> Result<bool> {
        self.read(|conn| {
            let active: bool = conn
                .prepare_cached(
                    "SELECT EXISTS (SELECT 1 FROM turns WHERE thread_id = ?1 AND cursor = ?2
                 AND request_id = ?3 AND finished = 0 AND cancel_cursor IS NULL)",
                )?
                .query_row(
                    params![turn.thread_id, turn.cursor, turn.request_id],
                    |row| row.get(0),
                )?;
            if !active {
                return Ok(false);
            }
            let mut current = self.2.lock().unwrap();
            if current.get(&turn.thread_id).is_some_and(|entry| {
                entry.cursor == turn.cursor
                    && entry.request == turn.request_id
                    && entry.tasks == *tasks
            }) {
                return Ok(false);
            }
            current.insert(
                turn.thread_id.clone(),
                ActiveTasks {
                    cursor: turn.cursor,
                    request: turn.request_id.clone(),
                    tasks: tasks.clone(),
                },
            );
            Ok(true)
        })
    }

    pub(crate) fn clear_desk_tasks(&self, turn: &Turn) -> bool {
        let mut current = self.2.lock().unwrap();
        if current
            .get(&turn.thread_id)
            .is_some_and(|entry| entry.cursor == turn.cursor && entry.request == turn.request_id)
        {
            current.remove(&turn.thread_id);
            true
        } else {
            false
        }
    }
}
