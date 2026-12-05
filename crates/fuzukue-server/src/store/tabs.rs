use super::{Store, title};
use anyhow::Result;
use fuzukue_server_protocol::{EditorTab, EditorTabTarget};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TabChange {
    Open(EditorTabTarget),
    Close(EditorTab),
    Expire(EditorTab, i64),
    Restore,
}

pub(crate) enum TabOutcome {
    Applied(Option<EditorTab>),
    Missing,
    Stale,
    Deferred,
    RequestConflict,
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE editor_tabs (
            position INTEGER PRIMARY KEY,
            thread_id TEXT UNIQUE REFERENCES threads(id),
            document_id TEXT UNIQUE REFERENCES documents(id),
            generation INTEGER NOT NULL CHECK (generation > 0),
            closed_sequence INTEGER,
            CHECK ((thread_id IS NULL) != (document_id IS NULL))
         );
         CREATE TABLE editor_tab_requests (
            sequence INTEGER PRIMARY KEY,
            request_id TEXT NOT NULL UNIQUE,
            action TEXT NOT NULL,
            result TEXT NOT NULL
         );
         CREATE INDEX editor_tabs_closed ON editor_tabs(closed_sequence) WHERE closed_sequence IS NOT NULL;
         PRAGMA user_version = 13;",
    )?;
    Ok(())
}

pub(super) fn init_usage(tx: &Transaction<'_>) -> Result<()> {
    let has_last_use: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('editor_tabs') WHERE name = 'last_used_at')",
        [],
        |row| row.get(0),
    )?;
    if !has_last_use {
        tx.execute_batch(
            "ALTER TABLE editor_tabs ADD COLUMN last_used_at INTEGER NOT NULL DEFAULT 0;
             UPDATE editor_tabs SET last_used_at = unixepoch();",
        )?;
    }
    Ok(())
}

const INACTIVITY_SECONDS: i64 = 7 * 24 * 60 * 60;
const TAB_HAS_WORK: &str = "EXISTS (
    SELECT 1 FROM (
        SELECT COALESCE(tab.thread_id, (SELECT parent_thread_id
            FROM documents WHERE id = tab.document_id)) AS owner
    )
    WHERE EXISTS (SELECT 1 FROM turns WHERE thread_id = owner AND finished = 0)
       OR EXISTS (SELECT 1 FROM worker_jobs WHERE thread_id = owner AND outcome IS NULL)
       OR EXISTS (SELECT 1 FROM external_events WHERE thread_id = owner AND delivered = 0)
)";

#[cfg(test)]
pub(super) fn remove_schema(conn: &rusqlite::Connection) -> Result<()> {
    conn.execute_batch("DROP TABLE editor_tabs; DROP TABLE editor_tab_requests;")?;
    Ok(())
}

impl Store {
    pub(crate) fn open_editor_tabs(&self) -> Result<Vec<EditorTab>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT thread_id, document_id, generation
                 FROM editor_tabs WHERE closed_sequence IS NULL ORDER BY position",
            )?;
            let rows = stmt.query_map([], tab_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn inactive_editor_tabs(&self, now: i64) -> Result<Vec<EditorTab>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT thread_id, document_id, generation FROM editor_tabs AS tab
                 WHERE closed_sequence IS NULL AND last_used_at <= ?1
                       AND NOT {TAB_HAS_WORK}
                 ORDER BY position",
            ))?;
            let rows = stmt.query_map([now - INACTIVITY_SECONDS], tab_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn record_editor_tab_use(&self, tab: &EditorTab) -> Result<()> {
        let (thread, document) = ids(&tab.target);
        self.write(|tx| {
            tx.execute(
                "UPDATE editor_tabs SET last_used_at = MAX(last_used_at, unixepoch())
                 WHERE thread_id IS ?1 AND document_id IS ?2 AND generation = ?3
                       AND closed_sequence IS NULL AND last_used_at < unixepoch()",
                params![thread, document, tab.generation],
            )?;
            Ok(())
        })
    }

    pub(crate) fn change_editor_tab(&self, request: &str, change: TabChange) -> Result<TabOutcome> {
        self.write(|tx| {
            let action = serde_json::to_string(&change)?;
            let receipt = tx
                .query_row(
                    "SELECT action, result FROM editor_tab_requests WHERE request_id = ?1",
                    [request],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()?;
            if let Some((previous, result)) = receipt {
                return Ok(if previous == action {
                    TabOutcome::Applied(serde_json::from_str(&result)?)
                } else {
                    TabOutcome::RequestConflict
                });
            }

            let sequence: i64 = tx.query_row(
                "SELECT COALESCE(MAX(sequence), 0) + 1 FROM editor_tab_requests",
                [],
                |row| row.get(0),
            )?;
            let expiry_cutoff = match &change {
                TabChange::Expire(_, now) => Some(now - INACTIVITY_SECONDS),
                _ => None,
            };
            let tab = match change {
                TabChange::Open(target) => {
                    let (thread, document) = ids(&target);
                    let exists = match &target {
                        EditorTabTarget::Conversation { thread_id } => title(tx, thread_id)?.is_some(),
                        EditorTabTarget::Document { document_id } => tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM documents WHERE id = ?1)",
                            [document_id],
                            |row| row.get(0),
                        )?,
                    };
                    if !exists {
                        return Ok(TabOutcome::Missing);
                    }
                    let generation = tx.query_row(
                        "INSERT INTO editor_tabs(thread_id, document_id, generation, last_used_at)
                         VALUES (?1, ?2, 1, unixepoch())
                         ON CONFLICT DO UPDATE SET
                             generation = editor_tabs.generation + (editor_tabs.closed_sequence IS NOT NULL),
                             closed_sequence = NULL,
                             last_used_at = MAX(editor_tabs.last_used_at, excluded.last_used_at)
                         RETURNING generation",
                        params![thread, document],
                        |row| row.get(0),
                    )?;
                    if let Some(thread) = thread {
                        unarchive(tx, thread)?;
                    }
                    Some(EditorTab { target, generation })
                }
                TabChange::Close(tab) | TabChange::Expire(tab, _) => {
                    let (thread, document) = ids(&tab.target);
                    let changed = tx.execute(
                        &format!(
                            "UPDATE editor_tabs AS tab SET closed_sequence = ?4
                             WHERE thread_id IS ?1 AND document_id IS ?2 AND generation = ?3
                                   AND closed_sequence IS NULL
                                   AND (?5 IS NULL OR (last_used_at <= ?5 AND NOT {TAB_HAS_WORK}))",
                        ),
                        params![thread, document, tab.generation, sequence, expiry_cutoff],
                    )?;
                    if changed == 0 {
                        if expiry_cutoff.is_some() {
                            return Ok(TabOutcome::Deferred);
                        }
                        let same_opening: bool = tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM editor_tabs
                             WHERE thread_id IS ?1 AND document_id IS ?2 AND generation = ?3)",
                            params![thread, document, tab.generation],
                            |row| row.get(0),
                        )?;
                        if !same_opening {
                            return Ok(TabOutcome::Stale);
                        }
                    } else if let Some(thread) = thread {
                        tx.execute(
                            "INSERT OR IGNORE INTO thread_archives(thread_id) VALUES (?1)",
                            [thread],
                        )?;
                    }
                    Some(tab)
                }
                TabChange::Restore => {
                    let tab = tx.query_row(
                        "UPDATE editor_tabs SET closed_sequence = NULL, generation = generation + 1,
                            last_used_at = MAX(last_used_at, unixepoch())
                         WHERE position = (
                             SELECT position FROM editor_tabs WHERE closed_sequence IS NOT NULL
                             ORDER BY closed_sequence DESC LIMIT 1
                         )
                         RETURNING thread_id, document_id, generation",
                        [],
                        tab_row,
                    ).optional()?;
                    if let Some(EditorTab {
                        target: EditorTabTarget::Conversation { thread_id },
                        ..
                    }) = &tab
                    {
                        unarchive(tx, thread_id)?;
                    }
                    tab
                }
            };
            tx.execute(
                "INSERT INTO editor_tab_requests(sequence, request_id, action, result)
                 VALUES (?1, ?2, ?3, ?4)",
                params![sequence, request, action, serde_json::to_string(&tab)?],
            )?;
            Ok(TabOutcome::Applied(tab))
        })
    }

    pub(crate) fn editor_tab_has_thread(&self, tab: &EditorTab, thread: &str) -> Result<bool> {
        let (tab_thread, document) = ids(&tab.target);
        self.read(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM editor_tabs tab LEFT JOIN documents doc ON doc.id = tab.document_id
                    WHERE tab.thread_id IS ?1 AND tab.document_id IS ?2
                        AND tab.generation = ?3 AND tab.closed_sequence IS NULL
                        AND COALESCE(tab.thread_id, doc.parent_thread_id) = ?4
                 )",
                params![tab_thread, document, tab.generation, thread],
                |row| row.get(0),
            )?)
        })
    }

    pub(crate) fn release_closed_desk_threads(
        &self,
        runtime: &str,
        mut release_idle: impl FnMut(String),
    ) -> Result<()> {
        // Keep the eligibility check and queuing of unsubscribe ordered with reopen and admission.
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT desk.conversation_id FROM editor_tabs tab
                 JOIN desk_conversations desk ON desk.thread_id = tab.thread_id
                 WHERE tab.closed_sequence IS NOT NULL AND desk.runtime = ?1
                   AND NOT EXISTS (
                       SELECT 1 FROM editor_tabs view
                       JOIN documents doc ON doc.id = view.document_id
                       WHERE doc.parent_thread_id = tab.thread_id AND view.closed_sequence IS NULL
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM turns WHERE thread_id = tab.thread_id AND finished = 0
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM worker_jobs WHERE thread_id = tab.thread_id AND outcome IS NULL
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM external_events WHERE thread_id = tab.thread_id AND delivered = 0
                   )",
            )?;
            let rows = stmt.query_map([runtime], |row| row.get(0))?;
            for id in rows {
                release_idle(id?);
            }
            Ok(())
        })
    }
}

fn ids(target: &EditorTabTarget) -> (Option<&str>, Option<&str>) {
    match target {
        EditorTabTarget::Conversation { thread_id } => (Some(thread_id), None),
        EditorTabTarget::Document { document_id } => (None, Some(document_id)),
    }
}

fn tab_row(row: &Row<'_>) -> rusqlite::Result<EditorTab> {
    let target = match row.get(0)? {
        Some(thread_id) => EditorTabTarget::Conversation { thread_id },
        None => EditorTabTarget::Document {
            document_id: row.get(1)?,
        },
    };
    Ok(EditorTab {
        target,
        generation: row.get(2)?,
    })
}

fn unarchive(tx: &Transaction<'_>, thread: &str) -> Result<()> {
    tx.execute("DELETE FROM thread_archives WHERE thread_id = ?1", [thread])?;
    Ok(())
}
