use super::{Store, title};
use anyhow::Result;
use fuzukue_server_protocol::{EditorTab, EditorTabProtection, EditorTabTarget, EventBody, Memo};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TabChange {
    Open(EditorTabTarget),
    CreateMemo,
    Close(EditorTab),
    SetPinned(EditorTab, bool),
    Expire(EditorTab, i64),
    Restore,
}

pub(crate) enum MemoSave {
    Saved(Memo),
    Conflict,
    Closed,
}

pub(crate) enum TabOutcome {
    Applied(Option<EditorTab>),
    Missing,
    Stale,
    Deferred,
    RequestConflict,
}

fn change_tab(tx: &Transaction<'_>, request: &str, change: TabChange) -> Result<TabOutcome> {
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
    let opening = matches!(change, TabChange::Open(_) | TabChange::Restore);
    let tab = match change {
        TabChange::CreateMemo => {
            let memo_id = tx.query_row(
                "INSERT INTO memos(id) VALUES ('memo-' || lower(hex(randomblob(16)))) RETURNING id",
                [],
                |row| row.get::<_, String>(0),
            )?;
            tx.execute(
                "INSERT INTO editor_tabs(memo_id, generation, last_used_at) VALUES (?1, 1, unixepoch())",
                [&memo_id],
            )?;
            Some(EditorTab {
                target: EditorTabTarget::Memo { memo_id },
                generation: 1,
            })
        }
        TabChange::Open(target) => {
            let (thread, document, memo) = ids(&target);
            let exists = match &target {
                EditorTabTarget::Conversation { thread_id } => title(tx, thread_id)?.is_some(),
                EditorTabTarget::Document { document_id } => tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM documents WHERE id = ?1)",
                    [document_id],
                    |row| row.get(0),
                )?,
                EditorTabTarget::Memo { memo_id } => tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM memos WHERE id = ?1)",
                    [memo_id],
                    |row| row.get(0),
                )?,
            };
            if !exists {
                return Ok(TabOutcome::Missing);
            }
            let generation = tx.query_row(
                "INSERT INTO editor_tabs(thread_id, document_id, memo_id, generation, last_used_at)
                 VALUES (?1, ?2, ?3, 1, unixepoch())
                 ON CONFLICT DO UPDATE SET
                     generation = editor_tabs.generation + (editor_tabs.closed_sequence IS NOT NULL),
                     recovered_from = CASE WHEN editor_tabs.closed_sequence IS NULL
                         THEN editor_tabs.recovered_from END,
                     closed_sequence = NULL,
                     last_used_at = MAX(editor_tabs.last_used_at, excluded.last_used_at)
                 RETURNING generation",
                params![thread, document, memo],
                |row| row.get(0),
            )?;
            if let Some(thread) = thread {
                unarchive(tx, thread)?;
            }
            Some(EditorTab { target, generation })
        }
        TabChange::SetPinned(tab, pinned) => {
            let (thread, document, memo) = ids(&tab.target);
            let changed = tx.execute(
                "UPDATE editor_tabs SET pinned = ?5
                 WHERE thread_id IS ?1 AND document_id IS ?2 AND memo_id IS ?3
                       AND generation = ?4 AND closed_sequence IS NULL",
                params![thread, document, memo, tab.generation, pinned],
            )?;
            if changed == 0 {
                return Ok(TabOutcome::Stale);
            }
            Some(tab)
        }
        TabChange::Close(tab) | TabChange::Expire(tab, _) => {
            let (thread, document, memo) = ids(&tab.target);
            let position = tx.query_row(
                &format!(
                    "UPDATE editor_tabs AS tab SET closed_sequence = ?5,
                         last_explicit_close = CASE WHEN ?6 IS NULL THEN generation ELSE last_explicit_close END,
                         recovered_from = CASE WHEN ?6 IS NOT NULL THEN recovered_from END
                     WHERE thread_id IS ?1 AND document_id IS ?2 AND memo_id IS ?3
                       AND (
                           (?6 IS NULL AND (generation = ?4 OR recovered_from <= ?4 AND ?4 < generation)
                               AND (closed_sequence IS NULL OR last_explicit_close < generation))
                           OR (?6 IS NOT NULL AND generation = ?4 AND closed_sequence IS NULL
                               AND pinned = 0 AND last_used_at <= ?6
                               AND NOT {TAB_HAS_WORK} AND NOT {TAB_HAS_PROTECTION})
                       )
                     RETURNING position",
                ),
                params![thread, document, memo, tab.generation, sequence, expiry_cutoff],
                |row| row.get::<_, i64>(0),
            ).optional()?;
            if let Some(position) = position {
                if expiry_cutoff.is_none() {
                    tx.execute("DELETE FROM editor_tab_protection WHERE tab_position = ?1", [position])?;
                }
                if let Some(thread) = thread {
                    tx.execute(
                        "INSERT OR IGNORE INTO thread_archives(thread_id) VALUES (?1)",
                        [thread],
                    )?;
                } else if let (None, Some(memo)) = (expiry_cutoff, memo) {
                    // An automatic close must retain even an empty memo's identity.
                    let text: String = tx.query_row("SELECT text FROM memos WHERE id = ?1", [memo], |row| row.get(0))?;
                    if text.trim().is_empty() {
                        tx.execute("DELETE FROM editor_tabs WHERE memo_id = ?1", [memo])?;
                        tx.execute("DELETE FROM memos WHERE id = ?1", [memo])?;
                    }
                }
            } else {
                if expiry_cutoff.is_some() {
                    return Ok(TabOutcome::Deferred);
                }
                let same_opening: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM editor_tabs
                     WHERE thread_id IS ?1 AND document_id IS ?2 AND memo_id IS ?3 AND generation = ?4)",
                    params![thread, document, memo, tab.generation],
                    |row| row.get(0),
                )?;
                if !same_opening {
                    return Ok(TabOutcome::Stale);
                }
            }
            Some(tab)
        }
        TabChange::Restore => {
            let tab = tx.query_row(
                "UPDATE editor_tabs SET closed_sequence = NULL, generation = generation + 1,
                    recovered_from = NULL, last_used_at = MAX(last_used_at, unixepoch())
                 WHERE position = (
                     SELECT position FROM editor_tabs WHERE closed_sequence IS NOT NULL
                     ORDER BY closed_sequence DESC LIMIT 1
                 )
                 RETURNING thread_id, document_id, memo_id, generation",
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
    if opening {
        if let Some(EditorTab { target: EditorTabTarget::Document { document_id }, .. }) = &tab {
            super::documents::record_recent(tx, document_id)?;
        }
    }
    tx.execute(
        "INSERT INTO editor_tab_requests(sequence, request_id, action, result)
         VALUES (?1, ?2, ?3, ?4)",
        params![sequence, request, action, serde_json::to_string(&tab)?],
    )?;
    Ok(TabOutcome::Applied(tab))
}

fn has_thread(conn: &rusqlite::Connection, tab: &EditorTab, thread: &str) -> Result<bool> {
    let (tab_thread, document, _) = ids(&tab.target);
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

pub(super) fn migrate_memos(tx: &Transaction<'_>) -> Result<()> {
    let has_memos: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'memos')",
        [],
        |row| row.get(0),
    )?;
    if has_memos {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE memos (
             id TEXT PRIMARY KEY,
             text TEXT NOT NULL DEFAULT '',
             revision INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE editor_tabs_with_memos (
             position INTEGER PRIMARY KEY,
             thread_id TEXT UNIQUE REFERENCES threads(id),
             document_id TEXT UNIQUE REFERENCES documents(id),
             memo_id TEXT UNIQUE REFERENCES memos(id),
             generation INTEGER NOT NULL CHECK (generation > 0),
             closed_sequence INTEGER,
             CHECK ((thread_id IS NOT NULL) + (document_id IS NOT NULL) + (memo_id IS NOT NULL) = 1)
         );
         INSERT INTO editor_tabs_with_memos(position, thread_id, document_id, generation, closed_sequence)
             SELECT position, thread_id, document_id, generation, closed_sequence FROM editor_tabs;",
    )?;
    let has_last_use: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('editor_tabs') WHERE name = 'last_used_at')",
        [],
        |row| row.get(0),
    )?;
    if has_last_use {
        tx.execute_batch(
            "ALTER TABLE editor_tabs_with_memos ADD COLUMN last_used_at INTEGER NOT NULL DEFAULT 0;
             UPDATE editor_tabs_with_memos AS new SET last_used_at = (
                 SELECT old.last_used_at FROM editor_tabs AS old WHERE old.position = new.position
             );",
        )?;
    }
    tx.execute_batch(
        "DROP TABLE editor_tabs;
         ALTER TABLE editor_tabs_with_memos RENAME TO editor_tabs;
         CREATE INDEX editor_tabs_closed ON editor_tabs(closed_sequence) WHERE closed_sequence IS NOT NULL;
         PRAGMA user_version = 14;",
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

pub(super) fn init_inactivity(tx: &Transaction<'_>) -> Result<()> {
    let has_pinned: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('editor_tabs') WHERE name = 'pinned')",
        [],
        |row| row.get(0),
    )?;
    if !has_pinned {
        tx.execute_batch(
            "ALTER TABLE editor_tabs ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1));",
        )?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS editor_draft_windows (id TEXT PRIMARY KEY);
         CREATE TABLE IF NOT EXISTS editor_tab_protection (
             window_id TEXT NOT NULL REFERENCES editor_draft_windows(id) ON DELETE CASCADE,
             tab_position INTEGER NOT NULL REFERENCES editor_tabs(position) ON DELETE CASCADE,
             generation INTEGER NOT NULL,
             draft INTEGER NOT NULL,
             pending_save INTEGER NOT NULL,
             PRIMARY KEY (window_id, tab_position)
         );
         CREATE INDEX IF NOT EXISTS editor_tab_protection_opening
             ON editor_tab_protection(tab_position, generation);",
    )?;
    let has_revision: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('editor_draft_windows') WHERE name = 'revision')",
        [],
        |row| row.get(0),
    )?;
    if !has_revision {
        tx.execute_batch(
            "ALTER TABLE editor_draft_windows ADD COLUMN revision INTEGER NOT NULL DEFAULT -1;",
        )?;
    }
    let has_close_history: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('editor_tabs') WHERE name = 'last_explicit_close')",
        [],
        |row| row.get(0),
    )?;
    if !has_close_history {
        tx.execute_batch(
            "ALTER TABLE editor_tabs ADD COLUMN last_explicit_close INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE editor_tabs ADD COLUMN recovered_from INTEGER;
             UPDATE editor_tabs SET last_explicit_close = generation
             WHERE closed_sequence IS NOT NULL AND NOT EXISTS (
                 SELECT 1 FROM editor_tab_requests
                 WHERE sequence = closed_sequence AND json_type(action, '$.expire') IS NOT NULL
             );",
        )?;
    }
    Ok(())
}

pub(crate) const INACTIVITY_SECONDS: i64 = 7 * 24 * 60 * 60;
const TAB_HAS_PROTECTION: &str = "EXISTS (
    SELECT 1 FROM editor_tab_protection AS protection
    WHERE protection.tab_position = tab.position AND protection.generation = tab.generation
)";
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
    conn.execute_batch(
        "DROP TABLE editor_tabs; DROP TABLE editor_tab_requests; DROP TABLE memos;",
    )?;
    Ok(())
}

impl Store {
    pub(crate) fn memo(&self, id: &str) -> Result<Option<Memo>> {
        self.read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id, text, revision FROM memos WHERE id = ?1",
                    [id],
                    memo_row,
                )
                .optional()?)
        })
    }

    pub(crate) fn search_memos(&self, query: &str) -> Result<Vec<Memo>> {
        anyhow::ensure!(query.len() <= 512, "Memo search is limited to 512 bytes");
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, substr(text, 1, 600), revision FROM memos
                 WHERE trim(text) <> '' AND instr(lower(text), lower(?1)) > 0
                 ORDER BY rowid DESC LIMIT 20",
            )?;
            let rows = stmt.query_map([query.trim()], memo_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn list_memos(&self) -> Result<Vec<Memo>> {
        self.read(|conn| {
            let mut stmt =
                conn.prepare("SELECT id, text, revision FROM memos ORDER BY rowid DESC")?;
            let rows = stmt.query_map([], memo_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn save_memo(
        &self,
        tab: &EditorTab,
        expected: i64,
        text: &str,
    ) -> Result<MemoSave> {
        let EditorTabTarget::Memo { memo_id } = &tab.target else {
            return Ok(MemoSave::Closed);
        };
        self.write(|tx| {
            let memo = tx
                .query_row(
                    "UPDATE memos SET text = ?4, revision = ?3 + 1
                 WHERE id = ?1 AND EXISTS (
                     SELECT 1 FROM editor_tabs WHERE memo_id = ?1
                         AND generation = ?2 AND closed_sequence IS NULL
                 ) AND (revision = ?3 OR (revision = ?3 + 1 AND text = ?4))
                 RETURNING id, text, revision",
                    params![memo_id, tab.generation, expected, text],
                    memo_row,
                )
                .optional()?;
            if let Some(memo) = memo {
                tx.execute(
                    "UPDATE editor_tabs SET last_used_at = MAX(last_used_at, unixepoch())
                     WHERE memo_id = ?1 AND generation = ?2 AND closed_sequence IS NULL",
                    params![memo_id, tab.generation],
                )?;
                return Ok(MemoSave::Saved(memo));
            }
            let open: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM editor_tabs
                 WHERE memo_id = ?1 AND generation = ?2 AND closed_sequence IS NULL)",
                params![memo_id, tab.generation],
                |row| row.get(0),
            )?;
            Ok(if open { MemoSave::Conflict } else { MemoSave::Closed })
        })
    }

    pub(crate) fn editor_tab_snapshot(&self) -> Result<(Vec<EditorTab>, Vec<EditorTab>)> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT thread_id, document_id, memo_id, generation, pinned
                 FROM editor_tabs WHERE closed_sequence IS NULL ORDER BY position",
            )?;
            let rows = stmt.query_map([], |row| Ok((tab_row(row)?, row.get::<_, bool>(4)?)))?;
            let (mut tabs, mut pinned) = (Vec::new(), Vec::new());
            for row in rows {
                let (tab, is_pinned) = row?;
                if is_pinned {
                    pinned.push(tab.clone());
                }
                tabs.push(tab);
            }
            Ok((tabs, pinned))
        })
    }

    #[cfg(test)]
    pub(crate) fn open_editor_tabs(&self) -> Result<Vec<EditorTab>> {
        Ok(self.editor_tab_snapshot()?.0)
    }

    pub(crate) fn register_editor_draft_window(&self, id: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("INSERT OR IGNORE INTO editor_draft_windows(id) VALUES (?1)", [id])?;
            Ok(())
        })
    }

    pub(crate) fn close_editor_draft_window(&self, id: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM editor_draft_windows WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    pub(crate) fn sync_editor_tab_drafts(
        &self,
        window: &str,
        revision: i64,
        protected: &[EditorTabProtection],
    ) -> Result<bool> {
        self.write(|tx| {
            // A timed-out request can arrive after the window has reconnected.
            if tx.execute(
                "UPDATE editor_draft_windows SET revision = ?2 WHERE id = ?1 AND revision < ?2",
                params![window, revision],
            )? == 0 {
                return Ok(false);
            }

            tx.execute("DELETE FROM editor_tab_protection WHERE window_id = ?1", [window])?;
            let mut reopened = false;
            for protection in protected.iter().filter(|state| state.draft || state.pending_save) {
                let opening = &protection.tab;
                let (thread, document, memo) = ids(&opening.target);
                let Some((position, mut generation, closed)) = tx.query_row(
                    "SELECT position, generation, closed_sequence IS NOT NULL FROM editor_tabs
                     WHERE thread_id IS ?1 AND document_id IS ?2 AND memo_id IS ?3
                           AND generation >= ?4 AND last_explicit_close < ?4",
                    params![thread, document, memo, opening.generation],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, bool>(2)?)),
                ).optional()? else {
                    continue;
                };

                if closed {
                    // A pending operation alone does not reopen an editor.
                    if !protection.draft {
                        continue;
                    }
                    generation = tx.query_row(
                        "UPDATE editor_tabs SET closed_sequence = NULL, generation = generation + 1,
                             recovered_from = COALESCE(recovered_from, generation),
                             last_used_at = MAX(last_used_at, unixepoch())
                         WHERE position = ?1 RETURNING generation",
                        [position],
                        |row| row.get(0),
                    )?;
                    if let Some(thread) = thread {
                        unarchive(tx, thread)?;
                    }
                    reopened = true;
                }

                tx.execute(
                    "INSERT INTO editor_tab_protection VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(window_id, tab_position) DO UPDATE SET
                         draft = MAX(draft, excluded.draft),
                         pending_save = MAX(pending_save, excluded.pending_save)",
                    params![window, position, generation, protection.draft, protection.pending_save],
                )?;
            }
            Ok(reopened)
        })
    }

    pub(crate) fn inactive_editor_tabs(&self, now: i64) -> Result<Vec<EditorTab>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT thread_id, document_id, memo_id, generation FROM editor_tabs AS tab
                 WHERE closed_sequence IS NULL AND pinned = 0 AND last_used_at <= ?1
                       AND NOT {TAB_HAS_WORK} AND NOT {TAB_HAS_PROTECTION}
                 ORDER BY position",
            ))?;
            let rows = stmt.query_map([now - INACTIVITY_SECONDS], tab_row)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn record_editor_tab_use(&self, tab: &EditorTab) -> Result<bool> {
        let (thread, document, memo) = ids(&tab.target);
        self.write(|tx| {
            Ok(tx.execute(
                "UPDATE editor_tabs SET last_used_at = MAX(last_used_at, unixepoch())
                 WHERE thread_id IS ?1 AND document_id IS ?2 AND memo_id IS ?3 AND generation = ?4
                       AND closed_sequence IS NULL",
                params![thread, document, memo, tab.generation],
            )? != 0)
        })
    }

    pub(crate) fn change_editor_tab(&self, request: &str, change: TabChange) -> Result<TabOutcome> {
        self.write(|tx| change_tab(tx, request, change))
    }

    pub(crate) fn open_created_document(
        &self,
        source: &EditorTab,
        thread: &str,
        cursor: u64,
    ) -> Result<Option<(EditorTab, bool)>> {
        let Some(after) = cursor.checked_sub(1).and_then(|cursor| i64::try_from(cursor).ok()) else {
            return Ok(None);
        };
        self.write(|tx| {
            if !has_thread(tx, source, thread)? {
                return Ok(None);
            }
            let Some(event) = super::events_after(tx, thread, after, 1)?.pop() else {
                return Ok(None);
            };
            let EventBody::DocumentCreated { creation } = event.body else {
                return Ok(None);
            };
            if event.cursor != cursor || creation.conversation_id != thread {
                return Ok(None);
            }
            let Some(document_id) = creation.main_document_id else {
                return Ok(None);
            };
            let key = format!("worker:open-created-document:{}", creation.event_id);
            let replay: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM editor_tab_requests WHERE request_id = ?1)",
                [&key],
                |row| row.get(0),
            )?;
            if replay {
                tx.execute("DELETE FROM unopened_chat_documents WHERE request_id = ?1", [&key])?;
                // Read current state on replay so an explicitly closed tab stays closed.
                let tab = tx.query_row(
                    "SELECT thread_id, document_id, memo_id, generation FROM editor_tabs
                     WHERE document_id = ?1 AND closed_sequence IS NULL",
                    [&document_id],
                    tab_row,
                ).optional()?;
                return Ok(tab.map(|tab| (tab, false)));
            }
            let target = EditorTabTarget::Document { document_id };
            match change_tab(tx, &key, TabChange::Open(target))? {
                TabOutcome::Applied(tab) => Ok(tab.map(|tab| (tab, creation.main_explicit))),
                _ => anyhow::bail!("Could not apply generated document tab"),
            }
        })
    }

    pub(crate) fn paper_turn_active(&self, thread: &str, cursor: u64, generation: i64) -> Result<bool> {
        self.read(|conn| Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns
             WHERE thread_id = ?1 AND cursor = ?2 AND finished = 0 AND cancel_cursor IS NULL
             AND NOT EXISTS (SELECT 1 FROM thread_archives WHERE thread_id = ?1)
             AND EXISTS (SELECT 1 FROM editor_tabs WHERE thread_id = ?1
                         AND generation = ?3 AND closed_sequence IS NULL))",
            params![thread, i64::try_from(cursor)?, generation], |row| row.get(0),
        )?))
    }

    pub(crate) fn editor_tab_has_thread(&self, tab: &EditorTab, thread: &str) -> Result<bool> {
        self.read(|conn| has_thread(conn, tab, thread))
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

fn ids(target: &EditorTabTarget) -> (Option<&str>, Option<&str>, Option<&str>) {
    match target {
        EditorTabTarget::Conversation { thread_id } => (Some(thread_id), None, None),
        EditorTabTarget::Document { document_id } => (None, Some(document_id), None),
        EditorTabTarget::Memo { memo_id } => (None, None, Some(memo_id)),
    }
}

fn tab_row(row: &Row<'_>) -> rusqlite::Result<EditorTab> {
    let target = if let Some(thread_id) = row.get(0)? {
        EditorTabTarget::Conversation { thread_id }
    } else if let Some(document_id) = row.get(1)? {
        EditorTabTarget::Document { document_id }
    } else {
        EditorTabTarget::Memo {
            memo_id: row.get(2)?,
        }
    };
    Ok(EditorTab {
        target,
        generation: row.get(3)?,
    })
}

fn memo_row(row: &Row<'_>) -> rusqlite::Result<Memo> {
    Ok(Memo {
        id: row.get(0)?,
        text: row.get(1)?,
        revision: row.get(2)?,
    })
}

fn unarchive(tx: &Transaction<'_>, thread: &str) -> Result<()> {
    tx.execute("DELETE FROM thread_archives WHERE thread_id = ?1", [thread])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memo_migration_preserves_tab_order_and_last_use() -> Result<()> {
        let mut conn = rusqlite::Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let tx = conn.transaction()?;
        tx.execute_batch(
            "CREATE TABLE threads (id TEXT PRIMARY KEY);
             CREATE TABLE documents (id TEXT PRIMARY KEY);
             INSERT INTO threads VALUES ('conversation');
             INSERT INTO documents VALUES ('file');",
        )?;
        migrate(&tx)?;
        tx.execute_batch(
            "ALTER TABLE editor_tabs ADD COLUMN last_used_at INTEGER NOT NULL DEFAULT 0;
             INSERT INTO editor_tabs(position, thread_id, generation, closed_sequence, last_used_at)
                 VALUES (2, 'conversation', 3, 4, 400);
             INSERT INTO editor_tabs(position, document_id, generation, last_used_at)
                 VALUES (5, 'file', 2, 500);",
        )?;

        migrate_memos(&tx)?;
        init_inactivity(&tx)?;
        let mut stmt = tx.prepare(
            "SELECT thread_id, document_id, memo_id, generation, position, closed_sequence, last_used_at, pinned
             FROM editor_tabs ORDER BY position",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    tab_row(row)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, bool>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(
            rows,
            [
                (
                    EditorTab {
                        target: EditorTabTarget::Conversation {
                            thread_id: "conversation".into()
                        },
                        generation: 3
                    },
                    2,
                    Some(4),
                    400,
                    false,
                ),
                (
                    EditorTab {
                        target: EditorTabTarget::Document {
                            document_id: "file".into()
                        },
                        generation: 2
                    },
                    5,
                    None,
                    500,
                    false,
                ),
            ]
        );
        Ok(())
    }
}
