//! The server's conversation store. Each visible transition is committed with its events.

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::Value;
use std::{path::Path, sync::Mutex};
use fuzukue_server_protocol::{
    Attachment, ConversationBackend, ConversationModelSelection, Event, EventBody, Pending,
    PermissionMode, PromptKind, Thread, ThreadSummary,
};

mod attachments;
pub(crate) use attachments::AttachmentRemoval;
mod followups;
pub(crate) mod compaction;
use compaction::desk_busy;
mod history_pages;
mod github;
pub(crate) mod document_renames;
pub(crate) mod documents;
mod jobs;
pub(crate) mod tabs;
pub(crate) use jobs::{DocumentPublication, WorkerJob, WorkerOutcome};

pub(crate) mod memory;
pub(crate) mod todos;

mod model_roles;
mod steering;
mod turn_tasks;
mod worker_control;

const SCHEMA_VERSION: u32 = 26;

pub struct Store(
    Mutex<Connection>,
    tokio::sync::broadcast::Sender<String>,
    Mutex<std::collections::HashMap<String, turn_tasks::ActiveTasks>>,
    tokio::sync::broadcast::Sender<String>,
);

#[derive(Debug, Default, PartialEq)]
pub(crate) struct PendingWork {
    pub external: bool,
    pub turns: bool,
    pub worker: Option<String>,
}

fn model_backend(runtime: Option<&str>) -> Option<ConversationBackend> {
    match runtime {
        Some("codex") => Some(ConversationBackend::Codex),
        Some("claude") => Some(ConversationBackend::Claude),
        _ => None,
    }
}

pub(crate) fn valid_model_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/' | b'[' | b']')
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub fast: bool,
    pub id: String,
    pub runtime: String,
    pub model_provider: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Admission {
    New(u64),
    Replay(u64),
    Queued,
    Busy,
    Conflict,
    Missing,
    AttachmentMissing,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Accepted(u64),
    Conflict,
    Missing,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ExternalEventAdmission {
    Accepted,
    Conflict,
    Missing,
}

pub struct Turn {
    pub thread_id: String,
    pub cursor: i64,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub request_id: String,
    pub work: Option<Value>,
    pub cancel: bool,
    pub permission_mode: PermissionMode,
}

impl Turn {
    pub fn source(&self) -> &'static str {
        if self.request_id.starts_with("worker:") {
            "worker_event"
        } else if self.request_id.starts_with("external:") {
            "external_event"
        } else if self.request_id.starts_with("scheduled:") {
            "scheduled"
        } else {
            "user"
        }
    }

    pub fn had_desk_approval(&self) -> bool {
        self.work.as_ref().is_some_and(|work| work["desk_approval"] == true)
    }

    pub fn desk_backend(&self) -> Option<ConversationBackend> {
        model_backend(self.work.as_ref()?["desk_backend"].as_str())
    }

}

fn back_up_before_migration(path: &Path, version: u32) -> Result<()> {
    let file = path.file_name().context("missing conversation database filename")?;
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let prefix = format!("{}.pre-schema-{version}-", file.to_string_lossy());
    let backup = tempfile::Builder::new().prefix(&prefix).tempdir_in(parent)?;
    let destination = backup.path().join(file);
    // The migration connection holds the write reservation. Read the committed
    // snapshot with a second connection, including transactions in the WAL.
    let reader = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    reader.execute("VACUUM INTO ?1", [destination.to_str().context("invalid backup path")?])
        .context("back up the conversation database before migration")?;
    std::fs::OpenOptions::new().write(true).open(&destination)?.sync_all()?;
    let _ = backup.keep();
    Ok(())
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Keep the TEBK application ID so existing conversation databases can be reopened.
        const APPLICATION_ID: u32 = 0x5445_424b;
        let app = tx.pragma_query_value(None, "application_id", |row| row.get::<_, u32>(0))?;
        let version = tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;
        match (app, version) {
            (0, 0) => {
                let tables: i64 =
                    tx.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
                anyhow::ensure!(
                    tables == 0,
                    "Expected an empty fuzukue-server conversation database"
                );
                tx.pragma_update(None, "application_id", APPLICATION_ID)?;
                tx.execute_batch(
                    "CREATE TABLE threads (
                        id TEXT PRIMARY KEY,
                        title TEXT NOT NULL
                    );
                    CREATE TABLE events (
                        thread_id TEXT NOT NULL REFERENCES threads(id),
                        cursor INTEGER NOT NULL,
                        body TEXT NOT NULL,
                        PRIMARY KEY (thread_id, cursor)
                    );
                    CREATE TABLE turns (
                        thread_id TEXT NOT NULL,
                        cursor INTEGER NOT NULL,
                        request_id TEXT NOT NULL,
                        text TEXT NOT NULL,
                        work TEXT,
                        pending TEXT,
                        cancel_cursor INTEGER,
                        finished INTEGER NOT NULL DEFAULT 0,
                        PRIMARY KEY (thread_id, cursor),
                        UNIQUE (thread_id, request_id),
                        FOREIGN KEY (thread_id, cursor) REFERENCES events(thread_id, cursor)
                    );
                    CREATE UNIQUE INDEX active_turn ON turns(thread_id) WHERE finished = 0;
                    CREATE TABLE schedules (
                        name TEXT PRIMARY KEY,
                        thread_id TEXT NOT NULL REFERENCES threads(id),
                        next_at INTEGER NOT NULL
                    );
                    PRAGMA user_version = 1;",
                )?;
            }
            (APPLICATION_ID, 1..=SCHEMA_VERSION) => {
                if version < SCHEMA_VERSION {
                    back_up_before_migration(path, version)?;
                }
            }
            (APPLICATION_ID, version) => {
                bail!("Unsupported conversation database version {version}")
            }
            _ => bail!("Expected a fuzukue-server conversation database"),
        }
        if version < 2 {
            tx.execute_batch(
                "CREATE TABLE codex_threads (
                    thread_id TEXT PRIMARY KEY REFERENCES threads(id),
                    codex_id TEXT NOT NULL
                );
                PRAGMA user_version = 2;",
            )?;
        }
        if version < 3 {
            tx.execute_batch(
                "ALTER TABLE codex_threads RENAME TO desk_conversations;
                 ALTER TABLE desk_conversations RENAME COLUMN codex_id TO conversation_id;
                 ALTER TABLE desk_conversations ADD COLUMN runtime TEXT NOT NULL DEFAULT 'codex';
                 ALTER TABLE desk_conversations ADD COLUMN model_provider TEXT;
                 ALTER TABLE desk_conversations ADD COLUMN model TEXT;
                 ALTER TABLE desk_conversations ADD COLUMN effort TEXT;
                 PRAGMA user_version = 3;",
            )?;
        }
        if version < 5 {
            tx.execute_batch(
                "CREATE TABLE external_events (
                    id INTEGER PRIMARY KEY,
                    thread_id TEXT NOT NULL REFERENCES threads(id),
                    event_key TEXT NOT NULL,
                    text TEXT NOT NULL,
                    delivered INTEGER NOT NULL DEFAULT 0,
                    UNIQUE (thread_id, event_key)
                 );
                 CREATE INDEX pending_external_events ON external_events(id) WHERE delivered = 0;
                 PRAGMA user_version = 5;",
            )?;
        }
        if version < 6 {
            tx.execute_batch(
                "DROP TABLE IF EXISTS git_watch_wakeups;
                 DROP TABLE IF EXISTS git_watches;
                 PRAGMA user_version = 6;",
            )?;
        }
        if version < 7 {
            tx.execute_batch(
                "CREATE TABLE attachments (
                    id TEXT PRIMARY KEY,
                    thread_id TEXT NOT NULL REFERENCES threads(id),
                    name TEXT NOT NULL,
                    media_type TEXT NOT NULL,
                    size INTEGER NOT NULL,
                    uploaded_at INTEGER NOT NULL,
                    in_inbox INTEGER NOT NULL DEFAULT 1,
                    sent INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE INDEX attachment_inbox ON attachments(thread_id, in_inbox);
                 PRAGMA user_version = 7;",
            )?;
        }
        if version < 8 {
            jobs::migrate(&tx)?;
        }
        if version < 9 {
            tx.execute_batch(
                r#"ALTER TABLE threads ADD COLUMN permission_mode TEXT NOT NULL DEFAULT '"confirm"';
                   ALTER TABLE turns ADD COLUMN permission_mode TEXT NOT NULL DEFAULT '"confirm"';
                   PRAGMA user_version = 9;"#,
            )?;
        }
        if version < 10 {
            todos::migrate(&tx)?;
        }
        if version < 11 {
            tx.execute_batch("ALTER TABLE thread_todos ADD COLUMN spec TEXT NOT NULL DEFAULT '';
                              ALTER TABLE thread_todos ADD COLUMN waiting INTEGER NOT NULL DEFAULT 0;
                              PRAGMA user_version = 11;")?;
        }
        if version < 12 {
            documents::migrate(&tx)?;
        }
        if version < 13 {
            tabs::migrate(&tx)?;
        }
        // Memo tabs and document renames both introduced version 14, so check the tables.
        tabs::init_usage(&tx)?;
        tabs::migrate_memos(&tx)?;
        tabs::init_inactivity(&tx)?;
        document_renames::migrate(&tx)?;
        todos::init_worker_links(&tx)?;
        todos::init_literature_reviews(&tx)?;
        if version < 15 {
            // Earlier servers would see a draft's worker job as queued.
            jobs::migrate_drafts(&tx)?;
        }
        if version < 20 {
            todos::migrate_derived_state(&tx)?;
        }
        memory::init(&tx)?;
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS permission_change_cursors ON events(thread_id, cursor)
             WHERE json_extract(body, '$.type') = 'permission_mode_changed';
             CREATE INDEX IF NOT EXISTS event_result_links
             ON events(thread_id, json_extract(body, '$.result_id'), cursor)
             WHERE json_extract(body, '$.type') = 'result_linked';",
        )?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS running_work_cursors (
            host TEXT NOT NULL, job_id TEXT NOT NULL, cursor TEXT NOT NULL,
            PRIMARY KEY (host, job_id)
        );")?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('running_work_cursors') WHERE name = 'expires_at')",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            tx.execute_batch("ALTER TABLE running_work_cursors ADD COLUMN expires_at INTEGER;")?;
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS conversation_models (
              thread_id TEXT PRIMARY KEY REFERENCES threads(id), model TEXT NOT NULL
          );
          CREATE TABLE IF NOT EXISTS desk_context_usage (
              thread_id TEXT PRIMARY KEY REFERENCES threads(id) ON DELETE CASCADE,
              percent INTEGER NOT NULL
          );
          CREATE TABLE IF NOT EXISTS reference_folders (
              toryo_id TEXT NOT NULL, path TEXT NOT NULL, UNIQUE(toryo_id, path)
          );")?;
        if version < history_pages::SCHEMA_VERSION {
            history_pages::migrate(&tx)?;
        }
        if version < 23 {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('desk_conversations') WHERE name = 'resumable')",
                [],
                |row| row.get::<_, bool>(0),
            )? {
                tx.execute_batch(
                    "ALTER TABLE conversation_models ADD COLUMN backend TEXT;
                     ALTER TABLE conversation_models ADD COLUMN effort TEXT;
                     ALTER TABLE desk_conversations ADD COLUMN resumable INTEGER NOT NULL DEFAULT 1;",
                )?;
            }
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('threads') WHERE name = 'title_origin')",
                [],
                |row| row.get::<_, bool>(0),
            )? {
                // Older databases did not distinguish renamed titles from placeholders.
                tx.execute_batch(
                    "ALTER TABLE threads ADD COLUMN title_origin TEXT NOT NULL DEFAULT 'manual'
                         CHECK (title_origin IN ('initial', 'automatic', 'manual'));
                     ALTER TABLE threads ADD COLUMN title_attempted INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
            for (table, column) in [
                ("turns", "started_at_ms"),
                ("worker_prompts", "opened_at_ms"),
                ("worker_jobs", "completed_duration_ms"),
            ] {
                if !tx.query_row(
                    &format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)"),
                    [column], |row| row.get::<_, bool>(0),
                )? {
                    tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} INTEGER;"))?;
                }
            }
            tx.execute_batch(
                "CREATE INDEX IF NOT EXISTS timed_worker_completions ON worker_jobs(thread_id)
                 WHERE outcome = 'completed' AND completed_duration_ms IS NOT NULL;",
            )?;
            jobs::migrate_integration_status(&tx)?;
            jobs::migrate_conflict_resolution(&tx)?;
        }
        model_roles::init(&tx)?;
        if version < 24 {
            github::migrate(&tx)?;
        }
        if version < 25 {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS chat_followups (
                    sequence INTEGER PRIMARY KEY,
                    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
                    request_id TEXT NOT NULL,
                    text TEXT NOT NULL,
                    attachments TEXT NOT NULL,
                    UNIQUE (thread_id, request_id)
                 );
                 CREATE INDEX IF NOT EXISTS chat_delivery ON chat_followups(thread_id, sequence);",
            )?;
        }
        if version < 26 {
            steering::migrate(&tx)?;
            history_pages::index_turn_starts(&tx)?;
        }
        // The legacy, idempotent tab/rename initializers also write version 14.
        // Keep the current marker on reopen so older servers cannot skip the queue.
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS runnable_workers ON worker_jobs(id)
             WHERE outcome IS NULL OR json_extract(remote, '$.integration_retry') = 1;",
        )?;
        compaction::init(&tx)?;
        tx.commit()?;
        Ok(Self(Mutex::new(conn), tokio::sync::broadcast::channel(64).0, Mutex::default(),
            tokio::sync::broadcast::channel(64).0))
    }

    pub(crate) fn running_work_aliases(&self) -> Result<Vec<(String, String, String)>> {
        self.read(|conn| {
            let mut statement = conn.prepare(
                "SELECT id, json_extract(remote, '$.host'), json_extract(remote, '$.job')
                 FROM worker_jobs WHERE outcome IS NULL AND json_extract(remote, '$.job') IS NOT NULL",
            )?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn running_work_cursor(&self, host: &str, job: &str) -> Result<Option<toryo_core::work_activity::Cursor>> {
        self.read(|conn| {
            let cursor: Option<String> = conn.query_row(
                "SELECT cursor FROM running_work_cursors WHERE host = ?1 AND job_id = ?2",
                params![host, job], |row| row.get(0),
            ).optional()?;
            Ok(cursor.map(|value| serde_json::from_str(&value)).transpose()?)
        })
    }

    pub(crate) fn save_running_work_cursor(&self, host: &str, job: &str, cursor: toryo_core::work_activity::Cursor) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO running_work_cursors (host, job_id, cursor) VALUES (?1, ?2, ?3)
                 ON CONFLICT(host, job_id) DO UPDATE SET cursor = excluded.cursor",
                params![host, job, serde_json::to_string(&cursor)?],
            )?;
            Ok(())
        })
    }

    pub(crate) fn running_work_cursors_awaiting_expiry(&self) -> Result<Vec<(String, String)>> {
        self.read(|conn| {
            let mut query = conn.prepare(
                "SELECT host, job_id FROM running_work_cursors WHERE expires_at IS NULL ORDER BY host, job_id",
            )?;
            let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn expire_running_work_cursors(
        &self,
        now: i64,
        deadlines: &[(String, String, toryo_core::Time)],
    ) -> Result<()> {
        if deadlines.is_empty() && !self.read(|conn| Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM running_work_cursors WHERE expires_at <= ?1)",
            [now], |row| row.get::<_, bool>(0),
        )?))? {
            return Ok(());
        }
        self.write(|tx| {
            let mut update = tx.prepare(
                "UPDATE running_work_cursors SET expires_at = ?3 WHERE host = ?1 AND job_id = ?2",
            )?;
            for (host, job, deadline) in deadlines {
                update.execute(params![host, job, i64::try_from(deadline.0)?])?;
            }
            tx.execute("DELETE FROM running_work_cursors WHERE expires_at <= ?1", [now])?;
            Ok(())
        })
    }

    pub(crate) fn conversation_model(&self, thread: &str) -> Result<Option<String>> {
        Ok(self.conversation_selection(thread)?.map(|selection| selection.model))
    }

    pub(crate) fn conversation_model_setting(&self, thread: &str) -> Result<Option<Option<String>>> {
        self.read(|conn| {
            Ok(conn.query_row(
                "SELECT model FROM threads LEFT JOIN conversation_models ON threads.id = thread_id
                 WHERE threads.id = ?1",
                [thread],
                |row| row.get(0),
            ).optional()?)
        })
    }

    pub(crate) fn conversation_selection(&self, thread: &str) -> Result<Option<ConversationModelSelection>> {
        self.read(|conn| Self::read_conversation_selection(conn, thread))
    }

    fn read_conversation_selection(conn: &Connection, thread: &str) -> Result<Option<ConversationModelSelection>> {
        Ok(conn.query_row(
            "SELECT backend, model, effort,
                EXISTS(SELECT 1 FROM automatic_roles WHERE scope = ?1 AND role = 'front'),
                EXISTS(SELECT 1 FROM fast_roles WHERE scope = ?1 AND role = 'front'),
                EXISTS(SELECT 1 FROM auto_fast_roles WHERE scope = ?1 AND role = 'front')
             FROM conversation_models WHERE thread_id = ?1",
            [thread],
            |row| Ok(ConversationModelSelection {
                auto_fast: row.get(5)?,
                fast: row.get(4)?,
                automatic: row.get(3)?,
                backend: model_backend(row.get::<_, Option<String>>(0)?.as_deref()),
                model: row.get(1)?,
                effort: row.get(2)?,
            }),
        ).optional()?)
    }

    pub(crate) fn last_conversation_model(&self, thread: &str) -> Result<Option<ConversationModelSelection>> {
        self.read(|conn| Ok(conn.query_row(
            "SELECT runtime, model, effort, EXISTS(SELECT 1 FROM fast_desk_sessions WHERE thread_id = ?1)
             FROM desk_conversations WHERE thread_id = ?1 AND model IS NOT NULL",
            [thread],
            |row| Ok(ConversationModelSelection {
                auto_fast: false,
                fast: row.get(3)?,
                automatic: false,
                backend: model_backend(Some(&row.get::<_, String>(0)?)),
                model: row.get(1)?,
                effort: row.get(2)?,
            }),
        ).optional()?))
    }

    pub(crate) fn conversation_models(
        &self, thread: &str, runtime: &str,
    ) -> Result<Option<(Option<String>, Option<String>)>> {
        self.read(|conn| {
            Ok(conn.query_row(
                "SELECT preference.model, session.model FROM threads
                 LEFT JOIN conversation_models AS preference ON threads.id = preference.thread_id
                 LEFT JOIN desk_conversations AS session ON threads.id = session.thread_id AND session.runtime = ?2 AND session.resumable = 1
                 WHERE threads.id = ?1",
                params![thread, runtime],
                |row| Ok((row.get(0)?, row.get(1)?)),
            ).optional()?)
        })
    }

    pub(crate) fn set_conversation_model(&self, thread: &str, model: Option<&str>) -> Result<()> {
        let selection = model.map(|model| ConversationModelSelection {
            auto_fast: false,
            fast: false,
            automatic: false,
            backend: None,
            model: model.to_owned(),
            effort: None,
        });
        self.set_conversation_selection(thread, selection.as_ref())
    }

    pub(crate) fn set_conversation_selection(
        &self, thread: &str, selection: Option<&ConversationModelSelection>,
    ) -> Result<()> {
        self.write_conversation_selection(thread, selection, true)
    }

    pub(crate) fn write_conversation_selection(
        &self, thread: &str, selection: Option<&ConversationModelSelection>, legacy: bool,
    ) -> Result<()> {
        self.write(|tx| {
            anyhow::ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM threads WHERE id = ?1)", [thread], |r| r.get::<_, bool>(0))?,
                "Unknown conversation");
            anyhow::ensure!(!compaction::running(tx, thread)? && (!legacy || active(tx, thread)?.is_none()),
                "The conversation is busy");
            let values = selection.map(|choice| {
                let backend = choice.backend.map(|backend| backend.as_str());
                (choice.model.as_str(), backend, choice.effort.as_deref())
            });
            anyhow::ensure!(values.is_none_or(|(model, _, effort)| valid_model_id(model)
                && effort.is_none_or(valid_model_id)), "Invalid model or effort");
            let before = Self::read_conversation_selection(tx, thread)?;
            if before.as_ref() == selection {
                return Ok(());
            }
            if legacy {
                tx.execute("UPDATE desk_conversations SET resumable = 0 WHERE thread_id = ?1", [thread])?;
            }
            if let Some((model, backend, effort)) = values {
                tx.execute("INSERT INTO conversation_models(thread_id, model, backend, effort) VALUES (?1, ?2, ?3, ?4)
                    ON CONFLICT(thread_id) DO UPDATE SET model = excluded.model,
                    backend = excluded.backend, effort = excluded.effort",
                    params![thread, model, backend, effort])?;
                model_roles::opt_in(tx, thread, fuzukue_server_protocol::ModelRole::Front, selection)?;
            } else {
                tx.execute("DELETE FROM conversation_models WHERE thread_id = ?1", [thread])?;
            }
            Ok(())
        })
    }

    pub(crate) fn reference_folders(&self) -> Result<Vec<fuzukue_server_protocol::ReferenceFolder>> {
        self.read(|conn| {
            let mut stmt = conn.prepare("SELECT toryo_id, path FROM reference_folders ORDER BY rowid")?;
            let folders = stmt.query_map([], |r| Ok(fuzukue_server_protocol::ReferenceFolder {
                toryo_id: r.get(0)?, path: r.get(1)?,
            }))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(folders)
        })
    }

    pub(crate) fn add_reference_folder(&self, folder: &fuzukue_server_protocol::ReferenceFolder) -> Result<()> {
        self.write(|tx| {
            tx.execute("INSERT OR IGNORE INTO reference_folders(toryo_id, path) VALUES (?1, ?2)",
                params![folder.toryo_id, folder.path])?;
            Ok(())
        })
    }

    pub fn conversation(&self, thread_id: &str) -> Result<Option<Conversation>> {
        self.read(|conn| Self::read_conversation(conn, thread_id))
    }

    fn read_conversation(conn: &Connection, thread_id: &str) -> Result<Option<Conversation>> {
        Ok(conn
            .query_row(
                "SELECT conversation_id, runtime, model_provider, model, effort,
                        EXISTS(SELECT 1 FROM fast_desk_sessions WHERE thread_id = ?1)
                 FROM desk_conversations WHERE thread_id = ?1 AND resumable = 1",
                [thread_id],
                |row| {
                    Ok(Conversation {
                        fast: row.get(5)?,
                        id: row.get(0)?,
                        runtime: row.get(1)?,
                        model_provider: row.get(2)?,
                        model: row.get(3)?,
                        effort: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub(crate) fn set_desk_context_usage(&self, thread: &str, percent: Option<u8>) -> Result<()> {
        self.write(|tx| Self::write_context_usage(tx, thread, percent))
    }

    fn write_context_usage(tx: &Transaction<'_>, thread: &str, percent: Option<u8>) -> Result<()> {
        if let Some(percent) = percent {
            tx.execute(
                "INSERT INTO desk_context_usage (thread_id, percent) VALUES (?1, ?2)
                 ON CONFLICT(thread_id) DO UPDATE SET percent = excluded.percent",
                params![thread, percent],
            )?;
        } else {
            tx.execute("DELETE FROM desk_context_usage WHERE thread_id = ?1", [thread])?;
        }
        Ok(())
    }

    // A turn-level effort change retains the native context and its
    // compaction state. Updating conversation_id would clear the Fast marker.
    pub(crate) fn update_conversation_effort(&self, thread: &str, session: &Conversation) -> Result<()> {
        self.write(|tx| {
            anyhow::ensure!(!compaction::running(tx, thread)?, "The conversation is busy");
            let changed = tx.execute(
                "UPDATE desk_conversations SET effort = ?2, model_provider = ?5
                 WHERE thread_id = ?1 AND resumable = 1 AND conversation_id = ?3
                   AND runtime = ?4 AND (model_provider IS NULL OR model_provider = ?5) AND model IS ?6
                   AND EXISTS(SELECT 1 FROM fast_desk_sessions WHERE thread_id = ?1) = ?7",
                params![thread, session.effort, session.id, session.runtime,
                    session.model_provider, session.model, session.fast],
            )?;
            anyhow::ensure!(changed == 1, "The desk session changed");
            Ok(())
        })
    }

    pub fn set_conversation(&self, thread_id: &str, conversation: &Conversation) -> Result<()> {
        self.write(|tx| {
            compaction::reset(tx, thread_id)?;
            tx.execute(
                "INSERT INTO desk_conversations
                     (thread_id, conversation_id, runtime, model_provider, model, effort)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(thread_id) DO UPDATE SET conversation_id = excluded.conversation_id,
                     runtime = excluded.runtime, model_provider = excluded.model_provider,
                     model = excluded.model, effort = excluded.effort, resumable = 1",
                params![
                    thread_id,
                    conversation.id,
                    conversation.runtime,
                    conversation.model_provider,
                    conversation.model,
                    conversation.effort
                ],
            )?;
            if conversation.fast {
                tx.execute("INSERT INTO fast_desk_sessions(thread_id) VALUES (?1)", [thread_id])?;
            }
            Ok(())
        })
    }

    #[track_caller]
    fn access<T>(&self, operation: &str, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let start = fuzukue_server_protocol::trace_ms().then(std::time::Instant::now);
        let mut conn = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Conversation database lock poisoned"))?;
        let acquired = start.map(|_| std::time::Instant::now());
        let result = f(&mut conn);
        drop(conn);
        if let (Some(start), Some(acquired)) = (start, acquired) {
            let duration = acquired.elapsed();
            let caller = std::panic::Location::caller();
            let source = Path::new(caller.file()).file_name().and_then(|s| s.to_str()).unwrap_or("unknown");
            eprintln!("store_access mode={operation} source={source} line={} lock_ms={:.3} work_ms={:.3} ok={}",
                caller.line(), (acquired - start).as_secs_f64() * 1000.,
                duration.as_secs_f64() * 1000., result.is_ok());
        }
        result
    }

    #[track_caller]
    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.access("read", |conn| f(conn))
    }

    #[track_caller]
    pub(super) fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.access("write", |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let value = f(&tx)?;
            tx.commit()?;
            Ok(value)
        })
    }

    // A stale selection is an ordinary conflict, not a database error. Commit
    // only if every item passed the same checks as its single-action request.
    fn write_batch(&self, f: impl FnOnce(&Transaction<'_>) -> Result<Action>) -> Result<Action> {
        self.access("write", |conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let action = f(&tx)?;
            if matches!(action, Action::Accepted(_)) {
                tx.commit()?;
            } else {
                tx.rollback()?;
            }
            Ok(action)
        })
    }

    #[cfg(test)]
    pub fn create(&self, title: &str) -> Result<Thread> {
        self.create_with_permission(title, PermissionMode::default())
    }

    pub(crate) fn create_with_permission(
        &self,
        title: &str,
        permission_mode: PermissionMode,
    ) -> Result<Thread> {
        // The existing clients send the localized placeholder in CreateThread.
        let origin = match title {
            "New chat" | "新しいチャット" => "initial",
            _ => "manual",
        };
        self.write(|tx| create(tx, title, origin, permission_mode))
    }

    pub(crate) fn rename(&self, id: &str, title: &str) -> Result<bool> {
        self.write(|tx| {
            Ok(tx.execute(
                "UPDATE threads SET title = ?2, title_origin = 'manual' WHERE id = ?1",
                [id, title],
            )? != 0)
        })
    }

    pub(crate) fn save_generated_title(&self, id: &str, title: &str) -> Result<bool> {
        self.write(|tx| {
            Ok(tx.execute(
                "UPDATE threads SET title = ?2, title_origin = 'automatic'
                 WHERE id = ?1 AND title_origin = 'initial' AND title_attempted = 1",
                [id, title],
            )? == 1)
        })
    }

    pub(crate) fn thread_titles(&self) -> Result<std::collections::BTreeMap<String, String>> {
        self.read(|conn| {
            let mut stmt = conn.prepare("SELECT id, title FROM threads")?;
            let titles = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(titles.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn list(&self) -> Result<Vec<ThreadSummary>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, title, EXISTS(SELECT 1 FROM turns WHERE thread_id = id AND finished = 0)
                 FROM threads ORDER BY rowid DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(ThreadSummary {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    active: row.get(2)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub fn get(&self, id: &str) -> Result<Option<Thread>> {
        self.read(|conn| {
            let Some(mut thread) = thread_snapshot(conn, id)? else {
                return Ok(None);
            };
            thread.events = events_after(conn, id, 0, i64::MAX)?;
            Ok(Some(thread))
        })
    }

    pub fn set_permission_mode(&self, id: &str, mode: PermissionMode) -> Result<Action> {
        self.write(|tx| {
            if title(tx, id)?.is_none() {
                return Ok(Action::Missing);
            }
            // A desk turn keeps the permission selected at admission.
            if desk_busy(tx, id)? {
                return Ok(Action::Conflict);
            }
            if permission_mode(tx, id)? == mode {
                return Ok(Action::Accepted(last_cursor(tx, id)? as u64));
            }
            tx.execute(
                "UPDATE threads SET permission_mode = ?2 WHERE id = ?1",
                params![id, serde_json::to_string(&mode)?],
            )?;
            Ok(Action::Accepted(append(tx, id, &EventBody::PermissionModeChanged { mode })? as u64))
        })
    }

    #[cfg(unix)]
    pub(crate) fn desk_turn_active(&self, turn: &Turn) -> Result<bool> {
        self.read(|conn| Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND cursor=?2
             AND finished=0 AND cancel_cursor IS NULL AND NOT EXISTS
             (SELECT 1 FROM thread_archives WHERE thread_id=?1))",
            params![turn.thread_id,turn.cursor], |row| row.get(0),
        )?))
    }

    pub(crate) fn active_turn(&self, thread: &str) -> Result<Option<Turn>> {
        self.read(|conn| {
            let sql = format!("{SELECT_TURN} WHERE turns.thread_id = ?1 AND finished = 0");
            conn.query_row(&sql, [thread], turn_row).optional()?.map(decode_turn).transpose()
        })
    }

    pub(crate) fn result_link(&self, thread: &str, result: &str) -> Result<Option<(String, String)>> {
        self.read(|conn| {
            Ok(conn.prepare_cached(
                "SELECT json_extract(body, '$.toryo_host'), json_extract(body, '$.job_id')
                 FROM events WHERE thread_id = ?1 AND json_extract(body, '$.result_id') = ?2
                   AND json_extract(body, '$.type') = 'result_linked'
                 ORDER BY cursor LIMIT 1",
            )?.query_row(params![thread, result], |row| Ok((row.get(0)?, row.get(1)?))).optional()?)
        })
    }

    pub fn last_cursor(&self, id: &str) -> Result<Option<u64>> {
        self.read(|conn| {
            title(conn, id)?
                .map(|_| Ok(last_cursor(conn, id)? as u64))
                .transpose()
        })
    }

    pub(crate) fn conversation_event_tail(&self) -> Result<i64> {
        self.read(|conn| {
            Ok(conn.query_row("SELECT coalesce(max(rowid), 0) FROM events", [], |row| row.get(0))?)
        })
    }

    #[cfg(test)]
    pub(crate) fn has_conversation_alert(&self, after: i64, through: i64) -> Result<bool> {
        Ok(!self.conversation_alerts(after, through)?.is_empty())
    }

    pub(crate) fn conversation_alerts(&self, after: i64, through: i64) -> Result<Vec<(String, bool)>> {
        self.read(|conn| {
            let mut statement = conn.prepare(
                "SELECT DISTINCT thread_id, json_extract(body, '$.type') IN ('approval', 'worker_prompt')
                     FROM events WHERE rowid > ?1 AND rowid <= ?2
                     AND (json_extract(body, '$.type') = 'approval'
                         OR (json_extract(body, '$.type') = 'turn_finished'
                             AND json_extract(body, '$.outcome') = 'completed')
                         OR (json_extract(body, '$.type') = 'worker_status'
                             AND json_extract(body, '$.status') = 'completed')
                         OR (json_extract(body, '$.type') = 'worker_prompt'
                             AND json_extract(body, '$.kind') = 'approval'))",
            )?;
            let rows = statement.query_map(params![after, through], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn events_after(&self, id: &str, after: u64) -> Result<Vec<Event>> {
        self.read(|conn| events_after(conn, id, i64::try_from(after)?, 128))
    }

    #[cfg(test)]
    pub fn admit(&self, id: &str, request: &str, text: &str) -> Result<Admission> {
        self.admit_message(id, request, text, &[], false)
    }

    pub fn admit_message(
        &self, id: &str, request: &str, text: &str, attachment_ids: &[String], queue_if_busy: bool,
    ) -> Result<Admission> {
        let mut stopped = Vec::new();
        let admission = self.write(|tx| {
            admit_message(tx, id, request, text, attachment_ids, queue_if_busy, Some(&mut stopped))
        })?;
        for job in stopped {
            let _ = self.3.send(job);
        }
        if admission == Admission::Queued {
            let _ = self.1.send(id.to_owned());
        }
        Ok(admission)
    }

    pub(crate) fn regenerate_reply(&self, id: &str, expected_cursor: u64) -> Result<Action> {
        self.write(|tx| {
            if title(tx, id)?.is_none() {
                return Ok(Action::Missing);
            }
            let request_id = format!("regenerate:{expected_cursor}");
            if let Some(cursor) = tx.query_row(
                "SELECT cursor FROM turns WHERE thread_id = ?1 AND request_id = ?2",
                params![id, request_id], |row| row.get::<_, i64>(0),
            ).optional()? {
                return Ok(Action::Accepted(cursor as u64));
            }
            if desk_busy(tx, id)? || last_cursor(tx, id)? as u64 != expected_cursor {
                return Ok(Action::Conflict);
            }
            let Some((previous, previous_request)) = tx.query_row(
                "SELECT cursor, request_id FROM turns WHERE thread_id = ?1 ORDER BY cursor DESC LIMIT 1",
                [id], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            ).optional()? else {
                return Ok(Action::Conflict);
            };
            if ["worker:", "external:", "scheduled:"].iter().any(|prefix| previous_request.starts_with(prefix)) {
                return Ok(Action::Conflict);
            }
            let events = events_after(tx, id, previous - 1, i64::MAX)?;
            let Some(EventBody::UserMessage { text, attachments, regenerates, .. }) = events.first().map(|event| &event.body)
                else { return Ok(Action::Conflict) };
            let completed = events.iter().any(|event| {
                matches!(&event.body, EventBody::TurnFinished { outcome } if outcome == "completed")
            });
            let has_reply = events.iter().any(|event| {
                matches!(&event.body, EventBody::ReplyDelta { text, document_edit: None } if !text.is_empty())
            });
            let edited_document = events.iter().any(|event| matches!(event.body,
                EventBody::ReplyDelta { document_edit: Some(_), .. } | EventBody::DocumentCreated { .. }));
            let steered = events.iter().any(|event| matches!(event.body,
                EventBody::UserMessage { steering: Some(_), .. }));
            if !completed || !has_reply || edited_document || steered {
                return Ok(Action::Conflict);
            }
            let cursor = append(tx, id, &EventBody::UserMessage {
                client_request_id: request_id.clone(),
                text: text.clone(),
                attachments: attachments.clone(),
                regenerates: Some(regenerates.unwrap_or(previous as u64)),
                steering: None,
            })?;
            record_turn(tx, id, cursor, &request_id, text)?;
            // The previous model session includes the answer being replaced.
            tx.execute("UPDATE desk_conversations SET resumable = 0 WHERE thread_id = ?1", [id])?;
            Ok(Action::Accepted(cursor as u64))
        })
    }

    pub fn enqueue_external_event(
        &self,
        thread: &str,
        key: &str,
        text: &str,
    ) -> Result<ExternalEventAdmission> {
        self.write(|tx| {
            anyhow::ensure!(!key.contains('\0'), "Invalid external event key");
            if title(tx, thread)?.is_none() {
                return Ok(ExternalEventAdmission::Missing);
            }
            enqueue_external_event(tx, thread, key, text)
        })
    }

    // The periodic wake-up is a safety net for durable work. Use a single
    // read-only probe before opening transactions or decoding checkpoints.
    // The normal dispatch queries still revalidate everything after a hit.
    pub(crate) fn pending_work(
        &self,
        running: &std::collections::HashSet<String>,
        running_workers: &std::collections::HashSet<String>,
    ) -> Result<PendingWork> {
        let turns = serde_json::to_string(running)?;
        let workers = serde_json::to_string(running_workers)?;
        self.read(|conn| {
            Ok(conn.prepare_cached(
                "SELECT
                 EXISTS (SELECT 1 FROM external_events AS event
                    WHERE delivered = 0 AND NOT EXISTS (
                        SELECT 1 FROM desk_compactions WHERE thread_id = event.thread_id AND state = 'running'
                     ) AND NOT EXISTS (
                        SELECT 1 FROM turns WHERE thread_id = event.thread_id AND finished = 0)),
                 EXISTS (SELECT 1 FROM turns WHERE finished = 0
                    AND thread_id NOT IN (SELECT value FROM json_each(?1))),
                 (SELECT job.id FROM worker_jobs AS job INDEXED BY runnable_workers
                    WHERE (job.outcome IS NULL OR json_extract(job.remote, '$.integration_retry') = 1)
                      AND json_extract(job.remote, '$.dependency_state') IS NULL
                      AND job.id NOT IN (SELECT value FROM json_each(?2))
                      AND NOT EXISTS (SELECT 1 FROM worker_job_drafts d
                                      WHERE d.job_id = job.id AND d.start_origin IS NULL) LIMIT 1)"
            )?.query_row(params![turns, workers], |row| Ok(PendingWork {
                external: row.get(0)?, turns: row.get(1)?, worker: row.get(2)?,
            }))?)
        })
    }

    pub fn admit_external_events(&self) -> Result<bool> {
        self.write(|tx| {
            let mut admitted = false;
            loop {
                let next = tx.query_row(
                    "SELECT id, thread_id, text, worker, event_key FROM external_events AS event
                     WHERE delivered = 0 AND NOT EXISTS (
                        SELECT 1 FROM desk_compactions WHERE thread_id = event.thread_id AND state = 'running'
                     ) AND NOT EXISTS (
                         SELECT 1 FROM turns WHERE thread_id = event.thread_id AND finished = 0
                     ) ORDER BY id LIMIT 1",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, bool>(3)?, row.get::<_, String>(4)?)),
                ).optional()?;
                let Some((id, thread, text, worker, key)) = next else {
                    return Ok(admitted);
                };
                if worker {
                    jobs::admit_notices(tx, &thread, id, &text)?;
                } else {
                    let request = if crate::github::reserved_key(&key) {
                        tx.execute("UPDATE desk_conversations SET resumable = 0 WHERE thread_id = ?1", [&thread])?;
                        format!("{}{id}", fuzukue_server_protocol::GITHUB_COMMENT_REQUEST_PREFIX)
                    } else {
                        tx.query_row("SELECT 'external:' || lower(hex(randomblob(16)))", [], |row| row.get(0))?
                    };
                    anyhow::ensure!(
                        matches!(admit(tx, &thread, &request, &text)?, Admission::New(_)),
                        "Could not admit external event"
                    );
                }
                tx.execute("UPDATE external_events SET delivered = 1 WHERE id = ?1", [id])?;
                admitted = true;
            }
        })
    }

    /// A due occurrence is admitted in the same transaction that advances its clock.
    /// After downtime, run one occurrence and continue the cadence from its admission.
    pub fn schedule(&self, name: &str, text: &str, interval: i64, now: i64) -> Result<bool> {
        self.write(|tx| {
            let schedule = tx
                .query_row(
                    "SELECT thread_id, next_at FROM schedules WHERE name = ?1",
                    [name],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                )
                .optional()?;
            let (id, due) = match schedule {
                Some(schedule) => schedule,
                None => {
                    let thread = create(tx, name, "manual", PermissionMode::default())?;
                    tx.execute(
                        "INSERT INTO schedules VALUES (?1, ?2, ?3)",
                        params![name, thread.id, now],
                    )?;
                    (thread.id, now)
                }
            };
            if due <= now && !desk_busy(tx, &id)? {
                let request: String = tx.query_row(
                    "SELECT 'scheduled:' || lower(hex(randomblob(16)))",
                    [],
                    |row| row.get(0),
                )?;
                if !matches!(admit(tx, &id, &request, text)?, Admission::New(_)) {
                    bail!("Could not admit scheduled occurrence {name}");
                }
                tx.execute(
                    "UPDATE schedules SET next_at = ?2 WHERE name = ?1",
                    params![
                        name,
                        now.checked_add(interval)
                            .context("Schedule time overflow")?
                    ],
                )?;
                return Ok(true);
            }
            Ok(false)
        })
    }

    pub fn active_turns(&self) -> Result<Vec<Turn>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(&format!("{SELECT_TURN} WHERE finished = 0"))?;
            let rows = stmt.query_map([], turn_row)?;
            rows.map(|row| decode_turn(row?)).collect()
        })
    }

    /// Update an active turn's checkpoint and publish its events in one transaction.
    pub fn checkpoint(
        &self,
        turn: &Turn,
        work: Option<&Value>,
        pending: Option<&str>,
        events: &[EventBody],
    ) -> Result<()> {
        self.checkpoint_with_title_claim(turn, work, pending, events, false)?;
        Ok(())
    }

    pub(crate) fn checkpoint_with_title_claim(
        &self,
        turn: &Turn,
        work: Option<&Value>,
        pending: Option<&str>,
        events: &[EventBody],
        claim_title: bool,
    ) -> Result<bool> {
        self.write(|tx| {
            let finished = events
                .iter()
                .any(|event| matches!(event, EventBody::TurnFinished { .. }));
            let closed = events.iter().find_map(|event| match event {
                EventBody::PromptClosed { prompt_id } => Some(prompt_id),
                _ => None,
            });
            // A provider checkpoint may predate a queue edit. Keep the queue from
            // the row until the transaction that consumes it, never from Turn.
            let batch = if finished {
                followups::load(tx, &turn.thread_id, turn.cursor)?.items
            } else {
                Vec::new()
            };
            let work = work.map(serde_json::to_string).transpose()?;
            let changed = tx.execute(
                "UPDATE turns SET work = CASE
                    WHEN ?5 OR json_type(work, '$.chat_followups') IS NULL THEN ?3
                    ELSE json_set(coalesce(?3, '{}'), '$.chat_followups', json_extract(work, '$.chat_followups')) END,
                    pending = coalesce(?4, CASE WHEN ?5 OR pending = ?6 THEN NULL ELSE pending END),
                    finished = ?5
                 WHERE thread_id = ?1 AND cursor = ?2 AND finished = 0
                   AND (?4 IS NULL OR pending IS NULL OR pending = ?4)",
                params![turn.thread_id, turn.cursor, work, pending, finished, closed],
            )?;
            if changed != 1 {
                bail!("Turn is no longer active");
            }
            if finished {
                steering::finish(tx, turn)?;
            }
            for event in events {
                append(tx, &turn.thread_id, event)?;
            }
            // The terminal event and the next turn commit together, so no
            // competing post, compaction, or restart can overtake this queue.
            if !batch.is_empty() {
                followups::deliver(tx, turn, batch)?;
            } else if finished {
                promote_followup(tx, &turn.thread_id)?;
            }
            Ok(claim_title && tx.execute(
                "UPDATE threads SET title_attempted = 1
                 WHERE id = ?1 AND title_origin = 'initial' AND title_attempted = 0",
                [&turn.thread_id],
            )? == 1)
        })
    }

    pub(crate) fn answer_worker(&self, id: &str, prompt_id: &str, text: &str) -> Result<Action> {
        self.decide(id, prompt_id, PromptKind::Question, EventBody::WorkerAnswered {
            prompt_id: prompt_id.to_owned(),
            text: text.to_owned(),
        })
    }

    pub fn answer(&self, id: &str, prompt_id: &str, text: &str) -> Result<Action> {
        self.decide(id, prompt_id, PromptKind::Question, EventBody::Answered {
            prompt_id: prompt_id.to_owned(),
            text: text.to_owned(),
        })
    }

    pub fn approve(&self, id: &str, prompt_id: &str, approved: bool) -> Result<Action> {
        self.decide(id, prompt_id, PromptKind::Approval, EventBody::ApprovalDecided {
            prompt_id: prompt_id.to_owned(),
            approved,
        })
    }

    pub(crate) fn approve_batch(&self, thread: &str, prompt_ids: &[String], approved: bool) -> Result<Action> {
        let mut workers = std::collections::BTreeSet::new();
        let action = self.write_batch(|tx| {
            let mut last = Action::Conflict;
            let mut seen = std::collections::HashSet::new();
            for prompt_id in prompt_ids {
                if !seen.insert(prompt_id) {
                    return Ok(Action::Conflict);
                }
                let mut wake = None;
                let event = EventBody::ApprovalDecided { prompt_id: prompt_id.clone(), approved };
                last = Self::decide_in(tx, thread, prompt_id, &PromptKind::Approval, &event, &mut wake)?;
                if !matches!(last, Action::Accepted(_)) {
                    return Ok(last);
                }
                if let Some(job) = wake {
                    // An approval answered in this group no longer needs its
                    // own desk turn or a reminder queued before the answer.
                    tx.execute(
                        "UPDATE external_events SET delivered = 1 WHERE thread_id = ?1 AND worker
                         AND delivered = 0 AND event_key IN (?2, ?3)
                         AND json_extract(text, '$.prompt_id') = ?4",
                        params![thread, format!("\0worker:{prompt_id}"), format!("\0worker:reminder:{prompt_id}"), prompt_id],
                    )?;
                    workers.insert(job);
                }
            }
            Ok(last)
        })?;
        if matches!(action, Action::Accepted(_)) {
            for job in workers {
                let _ = self.3.send(job);
            }
        }
        Ok(action)
    }

    fn decide(&self, id: &str, prompt_id: &str, kind: PromptKind, event: EventBody) -> Result<Action> {
        let mut wake = None;
        let action = self.write(|tx| Self::decide_in(tx, id, prompt_id, &kind, &event, &mut wake))?;
        // Notify only after the worker can read the committed answer.
        if let Some(job) = wake {
            let _ = self.3.send(job);
        }
        Ok(action)
    }

    fn decide_in(
        tx: &Transaction<'_>, id: &str, prompt_id: &str, kind: &PromptKind, event: &EventBody,
        wake: &mut Option<String>,
    ) -> Result<Action> {
        if title(tx, id)?.is_none() {
            return Ok(Action::Missing);
        }
        if matches!(event, EventBody::WorkerAnswered { .. }) {
            return jobs::decide(tx, id, prompt_id, kind, event, wake);
        }
        let Some((turn, Some(pending), None)) = active(tx, id)? else {
            return jobs::decide(tx, id, prompt_id, kind, event, wake);
        };
        if pending != prompt_id {
            return jobs::decide(tx, id, prompt_id, kind, event, wake);
        }
        if prompt_kind(tx, id, turn, prompt_id)? != *kind {
            return Ok(Action::Conflict);
        }
        let cursor = append(tx, id, event)?;
        tx.execute(
            "UPDATE turns SET pending = NULL WHERE thread_id = ?1 AND cursor = ?2",
            params![id, turn],
        )?;
        Ok(Action::Accepted(cursor as u64))
    }

    pub fn prompt_decision(&self, turn: &Turn, prompt_id: &str) -> Result<Option<EventBody>> {
        self.read(|conn| {
            let body: Option<String> = conn.query_row(
                "SELECT body FROM events WHERE thread_id = ?1 AND cursor > ?2
                   AND json_extract(body, '$.prompt_id') = ?3
                   AND json_extract(body, '$.type') IN ('answered', 'worker_answered', 'approval_decided', 'auto_approved')",
                params![turn.thread_id, turn.cursor, prompt_id],
                |row| row.get(0),
            ).optional()?;
            Ok(body.map(|body| serde_json::from_str(&body)).transpose()?)
        })
    }

    pub fn cancel_requested(&self, turn: &Turn) -> Result<bool> {
        self.read(|conn| {
            Ok(conn.query_row(
                "SELECT cancel_cursor IS NOT NULL FROM turns WHERE thread_id = ?1 AND cursor = ?2",
                params![turn.thread_id, turn.cursor],
                |row| row.get(0),
            )?)
        })
    }

    /// Persist cancellation intent. A worker confirms the terminal outcome.
    #[cfg(test)]
    pub fn cancel(&self, id: &str) -> Result<Action> {
        self.cancel_turn(id, None)
    }

    pub fn cancel_turn(&self, id: &str, expected: Option<u64>) -> Result<Action> {
        self.write(|tx| {
            if title(tx, id)?.is_none() {
                return Ok(Action::Missing);
            }
            let Some((turn, _, previous)) = active(tx, id)? else {
                return Ok(Action::Conflict);
            };
            if let Some(cursor) = expected.filter(|&cursor| cursor != turn as u64) {
                // Clients predating the steering field use the last user
                // message as the stop cursor.
                if !steering::owns_event(tx, id, turn, cursor)? {
                    return Ok(Action::Conflict);
                }
            }
            if let Some(cursor) = previous {
                return Ok(Action::Accepted(cursor as u64));
            }
            let cursor = append(
                tx,
                id,
                &EventBody::Progress {
                    text: "Cancellation requested".into(),
                    worker_report: None,
                },
            )?;
            tx.execute(
                "UPDATE turns SET cancel_cursor = ?3 WHERE thread_id = ?1 AND cursor = ?2",
                params![id, turn, cursor],
            )?;
            Ok(Action::Accepted(cursor as u64))
        })
    }
}

const SELECT_TURN: &str =
    "SELECT turns.thread_id, turns.cursor, text, json_remove(work, '$.chat_followups'),
            cancel_cursor IS NOT NULL, request_id,
            COALESCE(json_extract(body, '$.attachments'), '[]'), turns.permission_mode
     FROM turns JOIN events USING (thread_id, cursor)";

type TurnRow = (String, i64, String, Option<String>, bool, String, String, String);

fn turn_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TurnRow> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?,
        row.get(4)?, row.get(5)?, row.get(6)?, row.get(7)?))
}

fn decode_turn(row: TurnRow) -> Result<Turn> {
    let (thread_id, cursor, text, work, cancel, request_id, attachments, mode) = row;
    Ok(Turn {
        thread_id, cursor, text, cancel, request_id,
        work: work.map(|work| serde_json::from_str(&work)).transpose()?,
        attachments: serde_json::from_str(&attachments)?,
        permission_mode: serde_json::from_str(&mode)?,
    })
}

fn create(
    tx: &Transaction<'_>,
    title: &str,
    origin: &str,
    permission_mode: PermissionMode,
) -> Result<Thread> {
    let id = tx.query_row(
        "INSERT INTO threads(id, title, permission_mode, title_origin)
         VALUES ('thread-' || lower(hex(randomblob(16))), ?1, ?2, ?3) RETURNING id",
        params![title, serde_json::to_string(&permission_mode)?, origin],
        |row| row.get(0),
    )?;
    Ok(Thread {
        id,
        title: title.to_owned(),
        active: false,
        pending: None,
        permission_mode,
        events: Vec::new(),
    })
}

fn title(conn: &Connection, id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row("SELECT title FROM threads WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?)
}

type Active = (i64, Option<String>, Option<i64>);

fn active(conn: &Connection, id: &str) -> Result<Option<Active>> {
    Ok(conn.query_row(
        "SELECT cursor, pending, cancel_cursor FROM turns WHERE thread_id = ?1 AND finished = 0", [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    ).optional()?)
}

fn admit(tx: &Transaction<'_>, id: &str, request: &str, text: &str) -> Result<Admission> {
    admit_message(tx, id, request, text, &[], false, None)
}

fn enqueue_external_event(tx: &Transaction<'_>, thread: &str, key: &str, text: &str) -> Result<ExternalEventAdmission> {
    tx.execute(
        "INSERT INTO external_events (thread_id, event_key, text) VALUES (?1, ?2, ?3)
         ON CONFLICT(thread_id, event_key) DO NOTHING",
        params![thread, key, text],
    )?;
    let same_text = tx.query_row(
        "SELECT text = ?3 FROM external_events WHERE thread_id = ?1 AND event_key = ?2",
        params![thread, key, text], |row| row.get::<_, bool>(0),
    )?;
    Ok(if same_text { ExternalEventAdmission::Accepted } else { ExternalEventAdmission::Conflict })
}

fn admit_message(
    tx: &Transaction<'_>, id: &str, request: &str, text: &str, attachment_ids: &[String],
    queue_if_busy: bool, direct_post: Option<&mut Vec<String>>,
) -> Result<Admission> {
    if title(tx, id)?.is_none() {
        return Ok(Admission::Missing);
    }
    let previous = tx
        .query_row(
            "SELECT turns.cursor, text, COALESCE(json_extract(body, '$.attachments'), '[]')
             FROM turns JOIN events USING (thread_id, cursor)
             WHERE thread_id = ?1 AND request_id = ?2
             UNION ALL
             SELECT NULL, text, attachments FROM chat_followups
             WHERE thread_id = ?1 AND request_id = ?2
             UNION ALL
             SELECT events.cursor, json_extract(body, '$.text'), '[]'
             FROM chat_steers JOIN events ON events.thread_id = chat_steers.thread_id
                  AND events.cursor = chat_steers.event_cursor
             WHERE chat_steers.thread_id = ?1 AND request_id = ?2",
            params![id, request],
            |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
        )
        .optional()?;
    if let Some((cursor, previous, attachments)) = previous {
        let attachments: Vec<Attachment> = serde_json::from_str(&attachments)?;
        let same_attachments = attachments.iter().map(|file| &file.id).eq(attachment_ids);
        return Ok(if previous == text && same_attachments {
            cursor.map_or(Admission::Queued, |cursor| Admission::Replay(cursor as u64))
        } else {
            Admission::Conflict
        });
    }
    let queued = match active(tx, id)? {
        // A pending question or approval must go through its own decision path.
        Some((cursor, pending, cancel)) if queue_if_busy => {
            Some((cursor, pending.is_none() && cancel.is_none()))
        }
        Some(_) => return Ok(Admission::Busy),
        None if compaction::running(tx, id)? => return Ok(Admission::Busy),
        None => None,
    };
    let mut attachments = Vec::with_capacity(attachment_ids.len());
    for attachment_id in attachment_ids {
        let Some(attachment) = attachments::get(tx, id, attachment_id, true)? else {
            return Ok(Admission::AttachmentMissing);
        };
        attachments.push(attachment);
    }
    for attachment in &attachments {
        tx.execute("UPDATE attachments SET sent = 1 WHERE id = ?1", [&attachment.id])?;
    }
    // Only a fresh direct chat post may stop a worker. Never parse a replay,
    // attachment, schedule, forwarded message or a worker's own report as a command.
    if let Some(stopped) = direct_post.filter(|_| attachments.is_empty()) {
        if let Some(todo) = worker_control::stop_target(text) {
            *stopped = worker_control::stop_todo(tx, id, todo)?;
        }
    }
    if let Some((cursor, steerable)) = queued {
        tx.execute(
            "INSERT INTO chat_followups(thread_id, request_id, text, attachments)
             VALUES (?1, ?2, ?3, ?4)",
            params![id, request, text, serde_json::to_string(&attachments)?],
        )?;
        if steerable && attachments.is_empty() && !text.trim().is_empty() {
            steering::target(tx, id, request, cursor)?;
        }
        return Ok(Admission::Queued);
    }
    let cursor = create_turn(tx, id, request, request, text, attachments)?;
    Ok(Admission::New(cursor as u64))
}

fn promote_followup(tx: &Transaction<'_>, id: &str) -> Result<()> {
    let next = tx.query_row(
        "DELETE FROM chat_followups WHERE sequence = (
            SELECT sequence FROM chat_followups WHERE thread_id = ?1 ORDER BY sequence LIMIT 1
         ) RETURNING request_id, text, attachments",
        [id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
    ).optional()?;
    if let Some((request, text, attachments)) = next {
        create_turn(tx, id, &request, &request, &text, serde_json::from_str(&attachments)?)?;
    }
    Ok(())
}

fn create_turn(
    tx: &Transaction<'_>, id: &str, request: &str, client_request: &str, text: &str,
    attachments: Vec<Attachment>,
) -> Result<i64> {
    // Background turns continue independently of the tab and its archive state.
    if !["external:", "scheduled:"].iter().any(|prefix| request.starts_with(prefix)) {
        tx.execute("DELETE FROM thread_archives WHERE thread_id = ?1", [id])?;
    }
    let cursor = append(
        tx,
        id,
        &EventBody::UserMessage {
            client_request_id: client_request.to_owned(),
            text: text.to_owned(),
            attachments,
            regenerates: None,
            steering: None,
        },
    )?;
    record_turn(tx, id, cursor, request, text)?;
    Ok(cursor)
}

fn record_turn(tx: &Transaction<'_>, id: &str, cursor: i64, request: &str, text: &str) -> Result<()> {
    compaction::reset(tx, id)?;
    tx.execute(
        "INSERT INTO turns(thread_id, cursor, request_id, text, permission_mode, started_at_ms)
         SELECT id, ?2, ?3, ?4, permission_mode, ?5 FROM threads WHERE id = ?1",
        params![id, cursor, request, text, crate::jobs::overview::now_ms()],
    )?;
    Ok(())
}

fn permission_mode(conn: &Connection, id: &str) -> Result<PermissionMode> {
    let mode: String = conn.query_row("SELECT permission_mode FROM threads WHERE id = ?1", [id], |row| row.get(0))?;
    Ok(serde_json::from_str(&mode)?)
}

fn thread_snapshot(conn: &Connection, id: &str) -> Result<Option<Thread>> {
    let Some(title) = title(conn, id)? else {
        return Ok(None);
    };
    let turn = active(conn, id)?;
    let pending = match turn.as_ref() {
        Some((cursor, Some(prompt), _)) => Some(Pending {
            id: prompt.clone(),
            kind: prompt_kind(conn, id, *cursor, prompt)?,
        }),
        _ => None,
    };
    Ok(Some(Thread {
        id: id.to_owned(),
        title,
        active: turn.is_some(),
        pending,
        permission_mode: permission_mode(conn, id)?,
        events: Vec::new(),
    }))
}

fn prompt_kind(conn: &Connection, id: &str, turn: i64, prompt_id: &str) -> Result<PromptKind> {
    let kind: String = conn.prepare_cached(&format!(
        "SELECT json_extract(body, '$.type') FROM events WHERE thread_id = ?1 AND cursor > ?2
           AND json_extract(body, '$.prompt_id') = ?3
           AND {} AND json_extract(body, '$.type') != 'worker_prompt'",
        history_pages::PROMPT_EVENT,
    ))?.query_row(params![id, turn, prompt_id], |row| row.get(0))?;
    Ok(if kind == "approval" { PromptKind::Approval } else { PromptKind::Question })
}

fn last_cursor(conn: &Connection, id: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT coalesce(max(cursor), 0) FROM events WHERE thread_id = ?1",
        [id],
        |row| row.get(0),
    )?)
}

fn append(tx: &Transaction<'_>, id: &str, body: &EventBody) -> Result<i64> {
    let cursor = last_cursor(tx, id)? + 1;
    tx.execute(
        "INSERT INTO events VALUES (?1, ?2, ?3)",
        params![id, cursor, serde_json::to_string(body)?],
    )?;
    Ok(cursor)
}

fn events_after(conn: &Connection, id: &str, after: i64, limit: i64) -> Result<Vec<Event>> {
    let mut stmt = conn.prepare(
        "SELECT cursor, body FROM events WHERE thread_id = ?1 AND cursor > ?2 ORDER BY cursor LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![id, after, limit], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.map(decode_event).collect()
}

fn decode_event(row: rusqlite::Result<(i64, String)>) -> Result<Event> {
    let (cursor, body) = row?;
    let body = serde_json::from_str(&body).context("Invalid stored conversation event")?;
    Ok(Event { cursor: cursor as u64, body })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_followup_order_and_duplicate_protection_survive_reopen() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("chat.sqlite3");
        let db = Store::open(&path)?;
        let id = db.create_with_permission("Notes", PermissionMode::Plan)?.id;
        let other = db.create("Other")?.id;
        db.admit(&id, "first", "Start")?;
        // Upgrade an active pre-queue conversation.
        db.write(|tx| {
            tx.execute_batch("DROP TABLE chat_followups; PRAGMA user_version = 24;")?;
            Ok(())
        })?;
        drop(db);
        let db = Store::open(&path)?;
        let post = |db: &Store, key: &str, text: &str| db.admit_message(&id, key, text, &[], true);
        let source = "  **次**  \n\n```rs\n  let x = 1;\n```\n";
        assert_eq!(post(&db, "second", source)?, Admission::Queued);
        assert_eq!(post(&db, "third", "End")?, Admission::Queued);
        assert_eq!(db.admit(&other, "second", "Independent")?, Admission::New(1));
        drop(db);

        let db = Store::open(&path)?;
        let version = db.read(|conn| Ok(conn.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))?))?;
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(post(&db, "second", source)?, Admission::Queued);
        assert_eq!(post(&db, "second", "Changed")?, Admission::Conflict);
        let work = db.open_work(&id)?;
        assert_eq!(work["chat_followups"][0]["preview"], source);
        assert_eq!(work["chat_followups"][1]["request_id"], "third");
        assert_eq!(db.events_after(&id, 0)?.len(), 1);
        let first = db.active_turn(&id)?.unwrap();
        assert!(!db.cancel_requested(&first)?);
        let finished = || EventBody::TurnFinished { outcome: "completed".into() };
        db.checkpoint(&first, None, None, &[
            EventBody::ReplyDelta { text: "First reply".into(), document_edit: None }, finished(),
        ])?;
        let second = db.active_turn(&id)?.unwrap();
        assert_eq!(second.request_id, "second");
        assert_eq!(second.permission_mode, PermissionMode::Plan);
        assert_eq!(second.text, source);
        assert_eq!(post(&db, "second", source)?, Admission::Replay(4));
        assert_eq!(post(&db, "second", "Changed")?, Admission::Conflict);
        assert!(db.checkpoint(&first, None, None, &[finished()]).is_err());
        db.checkpoint(&second, None, None, &[finished()])?;
        let third = db.active_turn(&id)?.unwrap();
        assert_eq!(third.request_id, "third");
        assert_eq!(third.cursor, 6);
        db.checkpoint(&third, None, None, &[finished()])?;
        assert!(db.open_work(&id)?.get("chat_followups").is_none());
        assert_eq!(db.events_after(&id, 0)?.len(), 7);
        assert_eq!(db.active_turns()?.len(), 1);
        assert_eq!(db.active_turns()?[0].thread_id, other);
        // A racing completion that committed first takes the normal admission path.
        assert_eq!(post(&db, "fourth", "After")?, Admission::New(8));
        Ok(())
    }

    #[test]
    fn chat_followup_retry_racing_completion_creates_one_turn() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let db = Store::open(&temp.path().join("chat.sqlite3"))?;
        let id = db.create("Chat")?.id;
        db.admit(&id, "start", "Start")?;
        let first = db.active_turn(&id)?.unwrap();
        let send = || db.admit_message(&id, "next", "Follow up", &[], true);
        let barrier = std::sync::Barrier::new(3);
        std::thread::scope(|scope| -> Result<()> {
            let submit = || {
                barrier.wait();
                send()
            };
            let original = scope.spawn(submit);
            let retry = scope.spawn(submit);
            barrier.wait();
            db.checkpoint(&first, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
            for receipt in [original, retry] {
                assert!(matches!(receipt.join().unwrap()?, Admission::Queued | Admission::New(3) | Admission::Replay(3)));
            }
            Ok(())
        })?;
        assert_eq!(send()?, Admission::Replay(3));
        assert_eq!(db.active_turns()?.len(), 1);
        assert_eq!(db.events_after(&id, 0)?.len(), 3);
        assert!(db.open_work(&id)?.get("chat_followups").is_none());
        Ok(())
    }

    #[test]
    fn chat_followup_checks_attachments_and_waits_for_approval() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let db = Store::open(&temp.path().join("chat.sqlite3"))?;
        let id = db.create("Files")?.id;
        db.admit(&id, "start", "Start")?;
        let file = Attachment {
            id: db.new_attachment_id()?, thread_id: id.clone(), name: "notes.txt".into(),
            media_type: "text/plain".into(), size: 4, uploaded_at: 1,
        };
        let files = std::slice::from_ref(&file.id);
        let post = || db.admit_message(&id, "next", "", files, true);
        assert_eq!(post()?, Admission::AttachmentMissing);
        db.insert_attachment(&file)?;
        assert_eq!(post()?, Admission::Queued);
        assert_eq!(db.admit_message(&id, "next", "", &[], true)?, Admission::Conflict);
        assert!(matches!(db.remove_attachment(&id, &file.id)?, AttachmentRemoval::Queued));
        let turn = db.active_turn(&id)?.unwrap();
        db.checkpoint(&turn, None, Some("approval"), &[EventBody::Approval {
            prompt_id: "approval".into(), text: "Proceed?".into(),
        }])?;
        assert_eq!(post()?, Admission::Queued);
        assert_eq!(db.admit_message(&id, "after-approval", "yes", &[], true)?, Admission::Queued);
        assert_eq!(db.get(&id)?.unwrap().pending.unwrap().id, "approval");
        assert!(matches!(db.approve(&id, "approval", false)?, Action::Accepted(_)));
        db.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "denied".into() }])?;
        let delivered = db.active_turn(&id)?.unwrap();
        assert!(delivered.text.is_empty());
        assert_eq!(delivered.attachments, [file]);
        Ok(())
    }

    #[test]
    fn title_claim_survives_restart_and_manual_rename_wins() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let id = db.create("New chat")?.id;
        let automatic = db.create("新しいチャット")?.id;
        let named = db.create("Named at creation")?.id;
        let completion = [
            EventBody::ReplyDelta { text: "First answer".into(), document_edit: None },
            EventBody::TurnFinished { outcome: "completed".into() },
        ];
        for (thread, expected) in [(&id, true), (&automatic, true), (&named, false)] {
            db.admit(thread, "first", "First question")?;
            let turn = db.active_turns()?.pop().unwrap();
            assert_eq!(db.checkpoint_with_title_claim(&turn, None, None, &completion, true)?, expected);
        }
        assert_eq!(db.get(&id)?.unwrap().title, "New chat");
        assert!(db.rename(&id, "New chat")?);
        assert!(!db.save_generated_title(&id, "Late title")?);
        assert!(db.save_generated_title(&automatic, "Automatic title")?);
        assert!(!db.save_generated_title(&automatic, "Second title")?);

        let failed = db.create("New chat")?.id;
        db.admit(&failed, "first", "First question")?;
        let turn = db.active_turns()?.pop().unwrap();
        assert!(db.checkpoint_with_title_claim(&turn, None, None, &completion, true)?);
        drop(db);
        let db = Store::open(&path)?;
        db.admit(&failed, "second", "Second question")?;
        let turn = db.active_turns()?.pop().unwrap();
        assert!(!db.checkpoint_with_title_claim(&turn, None, None, &completion, true)?);
        assert_eq!(db.get(&failed)?.unwrap().title, "New chat");
        assert_eq!(db.get(&automatic)?.unwrap().title, "Automatic title");
        Ok(())
    }

    #[test]
    fn legacy_placeholder_title_is_preserved() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let id = db.create("New chat")?.id;
        drop(db);
        let conn = Connection::open(&path)?;
        conn.execute_batch(
            "ALTER TABLE threads DROP COLUMN title_attempted;
             ALTER TABLE threads DROP COLUMN title_origin;
             PRAGMA user_version = 18;",
        )?;
        drop(conn);

        let db = Store::open(&path)?;
        db.admit(&id, "first", "First question")?;
        let turn = db.active_turns()?.pop().unwrap();
        assert!(!db.checkpoint_with_title_claim(&turn, None, None, &[
            EventBody::ReplyDelta { text: "First answer".into(), document_edit: None },
            EventBody::TurnFinished { outcome: "completed".into() },
        ], true)?);
        assert_eq!(db.get(&id)?.unwrap().title, "New chat");
        Ok(())
    }

    #[test]
    fn restart_retains_admission_checkpoint_and_replay() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let thread = db.create("Work")?;
        let id = &thread.id;
        assert_eq!(db.admit(id, "client-1", "hello")?, Admission::New(1));
        assert_eq!(db.admit(id, "client-2", "hello")?, Admission::Busy);
        let turn = &db.active_turns()?[0];
        db.checkpoint(
            turn,
            Some(&json!({"job":"agent-1","cursor":3})),
            None,
            &[
                EventBody::JobLinked {
                    toryo_host: "wsl".into(),
                    workspace: None,
                    job_id: "agent-1".into(),
                },
                EventBody::Progress {
                    text: "Working".into(),
                    worker_report: None,
                },
            ],
        )?;
        drop(db);

        let db = Store::open(&path)?;
        assert_eq!(db.admit(id, "client-1", "hello")?, Admission::Replay(1));
        assert_eq!(db.admit(id, "client-1", "changed")?, Admission::Conflict);
        assert_eq!(
            db.active_turns()?[0].work,
            Some(json!({"job":"agent-1","cursor":3}))
        );
        assert_eq!(
            db.events_after(id, 1)?
                .iter()
                .map(|e| e.cursor)
                .collect::<Vec<_>>(),
            [2, 3]
        );
        db.checkpoint(
            &db.active_turns()?[0],
            None,
            None,
            &[
                EventBody::ReplyDelta {
                    text: "Finished".into(),
                    document_edit: None,
                },
                EventBody::ResultLinked {
                    toryo_host: "wsl".into(),
                    job_id: "agent-1".into(),
                    result_id: "agent-1".into(),
                },
                EventBody::TurnFinished {
                    outcome: "completed".into(),
                },
            ],
        )?;
        drop(db);

        let db = Store::open(&path)?;
        let thread = db.get(id)?.unwrap();
        assert!(!thread.active);
        assert_eq!(thread.events.len(), 6);
        assert!(
            matches!(&thread.events[3].body, EventBody::ReplyDelta { text, .. } if text == "Finished")
        );
        assert_eq!(db.admit(id, "client-2", "next")?, Admission::New(7));
        Ok(())
    }

    #[test]
    fn new_threads_default_to_accept_edits_and_saved_modes_survive_reopen() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("permissions.sqlite3");
        let db = Store::open(&path)?;
        let default = db.create("Default")?;
        assert_eq!(default.permission_mode, PermissionMode::AcceptEdits);
        let mut saved = Vec::new();
        for mode in PermissionMode::LEVELS {
            let thread = db.create("Explicit choice")?;
            db.set_permission_mode(&thread.id, mode)?;
            saved.push((thread.id, mode));
        }
        drop(db);

        let db = Store::open(&path)?;
        saved.push((default.id, PermissionMode::AcceptEdits));
        for (id, mode) in saved {
            assert_eq!(db.get(&id)?.unwrap().permission_mode, mode);
            db.admit(&id, "post", "Continue")?;
            assert_eq!(db.active_turn(&id)?.unwrap().permission_mode, mode);
        }
        Ok(())
    }

    #[test]
    fn effort_change_preserves_fast_and_native_context_only_for_the_same_session() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let db = Store::open(&temp.path().join("desk.db"))?;
        let thread = db.create("effort")?.id;
        let mut session = Conversation {
            id: "native".into(), runtime: "codex".into(), model: Some("fixture".into()),
            effort: Some("medium".into()), fast: true, model_provider: None,
        };
        db.set_conversation(&thread, &session)?;
        let snapshot = || db.read(|conn| compaction::snapshot(conn, &thread));
        let original = snapshot()?;
        session.effort = Some("high".into());
        session.model_provider = Some("openai".into());
        db.update_conversation_effort(&thread, &session)?;
        assert_eq!(snapshot()?, original);
        for stale in [
            Conversation { id: "replaced".into(), ..session.clone() },
            Conversation { runtime: "claude".into(), ..session.clone() },
            Conversation { model: Some("other".into()), ..session.clone() },
            Conversation { model_provider: Some("other".into()), ..session.clone() },
            Conversation { fast: false, ..session.clone() },
        ] {
            assert!(db.update_conversation_effort(&thread, &stale).is_err());
        }
        assert_eq!(db.conversation(&thread)?, Some(session));
        Ok(())
    }

    #[test]
    fn desk_conversation_settings_survive_reopen_and_replacement() -> Result<()> {
        fn conversation(id: &str) -> Conversation {
            Conversation {
                fast: false,
                id: id.into(),
                runtime: "codex".into(),
                model_provider: Some("openai".into()),
                model: Some("fixture".into()),
                effort: Some("low".into()),
            }
        }
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let first = db.create("first")?.id;
        let second = db.create("second")?.id;
        assert_eq!(db.conversation(&first)?, None);
        db.set_conversation(&first, &conversation("codex-1"))?;
        db.set_conversation(&second, &conversation("codex-2"))?;
        drop(db);

        let db = Store::open(&path)?;
        assert_eq!(db.conversation(&first)?, Some(conversation("codex-1")));
        assert_eq!(db.conversation(&second)?, Some(conversation("codex-2")));
        db.set_conversation(&first, &conversation("codex-3"))?;
        assert_eq!(db.conversation(&first)?, Some(conversation("codex-3")));
        assert!(db
            .set_conversation("missing", &conversation("codex-4"))
            .is_err());
        Ok(())
    }

    fn remove_worker_schema(conn: &Connection) -> Result<()> {
        tabs::remove_schema(conn)?;
        documents::remove_schema(conn)?;
        conn.execute_batch(
            "DROP TABLE todo_worker_jobs;
             DROP TABLE thread_todos;
             DROP TABLE worker_prompts;
             DROP TABLE worker_messages;
             DROP TABLE worker_jobs;
             ALTER TABLE external_events DROP COLUMN worker;
             ALTER TABLE turns DROP COLUMN permission_mode;
             ALTER TABLE threads DROP COLUMN permission_mode;",
        )?;
        Ok(())
    }

    #[test]
    fn either_version_fourteen_schema_gains_memos_and_renames() -> Result<()> {
        for rename_only in [false, true] {
            let temp = tempfile::tempdir()?;
            let path = temp.path().join("conversations.sqlite3");
            let db = Store::open(&path)?;
            let thread = db.create("Kept")?.id;
            drop(db);
            let old = Connection::open(&path)?;
            old.execute_batch("DROP TABLE editor_tab_protection; DROP TABLE editor_draft_windows;")?;
            tabs::remove_schema(&old)?;
            let tx = old.unchecked_transaction()?;
            tabs::migrate(&tx)?;
            if !rename_only {
                tabs::migrate_memos(&tx)?;
                tx.execute_batch("DROP TABLE document_renames;")?;
            }
            tx.execute(
                "INSERT INTO editor_tabs(position, thread_id, generation) VALUES (1, ?1, 2)",
                [&thread],
            )?;
            tx.execute_batch("PRAGMA user_version = 14;")?;
            tx.commit()?;
            drop(old);

            let db = Store::open(&path)?;
            let kept: (i64, i64, i64) = db.read(|conn| {
                Ok(conn.query_row(
                    "SELECT generation, (SELECT count(*) FROM memos), (SELECT count(*) FROM document_renames)
                     FROM editor_tabs WHERE thread_id = ?1 AND memo_id IS NULL AND pinned = 0",
                    [&thread],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?)
            })?;
            assert_eq!(kept, (2, 0, 0));
        }
        Ok(())
    }

    #[test]
    fn regeneration_reuses_input_and_replaces_reply_in_model_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(&dir.path().join("test.sqlite3"))?;
        let id = store.create("regeneration")?.id;
        store.admit(&id, "original", "same input")?;
        let original = store.active_turn(&id)?.unwrap();
        let complete = |turn: &Turn, text: &str| store.checkpoint(turn, None, None, &[
            EventBody::ReplyDelta { text: text.into(), document_edit: None },
            EventBody::TurnFinished { outcome: "completed".into() },
        ]);
        assert_eq!(store.regenerate_reply(&id, 1)?, Action::Conflict);
        complete(&original, "previous answer")?;
        assert_eq!(store.regenerate_reply(&id, 2)?, Action::Conflict);
        assert_eq!(store.regenerate_reply(&id, 3)?, Action::Accepted(4));
        assert_eq!(store.regenerate_reply(&id, 3)?, Action::Accepted(4));
        let regeneration = store.active_turn(&id)?.unwrap();
        assert_eq!(regeneration.text, "same input");
        assert!(crate::desk::history(&store, &regeneration)?.is_empty());
        complete(&regeneration, "replacement")?;
        store.admit(&id, "next", "another question")?;
        let history = crate::desk::history(&store, &store.active_turn(&id)?.unwrap())?;
        assert_eq!(history.len(), 2);
        assert!(matches!(&history[0].body, EventBody::UserMessage { text, .. } if text == "same input"));
        assert!(matches!(&history[1].body, EventBody::ReplyDelta { text, .. } if text == "replacement"));
        Ok(())
    }

    #[test]
    fn existing_databases_gain_attachments_and_keep_memory() -> Result<()> {
        for had_memory in [false, true] {
            let temp = tempfile::tempdir()?;
            let path = temp.path().join("conversations.sqlite3");
            let db = Store::open(&path)?;
            let old_thread = db.create("Previous conversation")?.id;
            db.admit(&old_thread, "existing", "Retain this turn")?;
            let draft = serde_json::json!({
                "scope":"global", "title":"Heading", "body":"Juniper Ledger",
            });
            if had_memory {
                db.memory_save(serde_json::from_value(draft.clone())?)?;
            }
            drop(db);
            let old = Connection::open(&path)?;
            remove_worker_schema(&old)?;
            old.execute_batch("DROP TABLE attachments; PRAGMA user_version = 6;")?;
            if !had_memory {
                old.execute_batch("DROP TABLE memory_items;")?;
            }
            drop(old);

            let db = Store::open(&path)?;
            let history = db.get(&old_thread)?.unwrap();
            assert!(!history.active);
            assert!(matches!(&history.events[0].body,
                EventBody::UserMessage { client_request_id, attachments, .. }
                    if client_request_id == "existing" && attachments.is_empty()));

            let item = if had_memory {
                db.memory_read(1)?
            } else {
                db.memory_save(serde_json::from_value(draft)?)?
            };
            assert_eq!(serde_json::to_value(item)?["body"], "Juniper Ledger");

            let thread_id = db.create("New conversation")?.id;
            let file = Attachment {
                id: db.new_attachment_id()?,
                thread_id: thread_id.clone(),
                name: "notes.txt".into(),
                media_type: "text/plain".into(),
                size: 4,
                uploaded_at: 1,
            };
            db.insert_attachment(&file)?;
            assert_eq!(db.admit_message(&thread_id, "with-file", "", &[file.id.clone()], false)?,
                Admission::New(1));
            drop(db);

            let db = Store::open(&path)?;
            assert_eq!(db.inbox(&thread_id)?, [file]);
            assert_eq!(serde_json::to_value(db.memory_read(1)?)?["body"], "Juniper Ledger");
        }
        Ok(())
    }

    #[test]
    fn version_one_database_migrates_without_losing_threads() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let id = db.create("existing")?.id;
        drop(db);
        let conn = Connection::open(&path)?;
        remove_worker_schema(&conn)?;
        conn.execute_batch(
            "DROP TABLE external_events;
             DROP TABLE desk_conversations;
             DROP TABLE conversation_models;
             DROP TABLE attachments;
             PRAGMA user_version = 1;",
        )?;
        drop(conn);

        let db = Store::open(&path)?;
        let existing = db.get(&id)?.unwrap();
        assert_eq!(existing.title, "existing");
        assert_eq!(existing.permission_mode, PermissionMode::Confirm);
        assert_eq!(db.conversation(&id)?, None);
        let new = db.create("new after migration")?;
        assert_eq!(new.permission_mode, PermissionMode::AcceptEdits);
        assert_eq!(db.get(&new.id)?.unwrap().permission_mode, PermissionMode::AcceptEdits);
        Ok(())
    }

    #[test]
    fn version_two_database_keeps_existing_codex_id() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let id = db.create("existing")?.id;
        drop(db);
        let conn = Connection::open(&path)?;
        remove_worker_schema(&conn)?;
        conn.execute_batch(
            "DROP TABLE external_events;
             DROP TABLE desk_conversations;
             DROP TABLE conversation_models;
             CREATE TABLE codex_threads (thread_id TEXT PRIMARY KEY, codex_id TEXT NOT NULL);
             DROP TABLE attachments;
             PRAGMA user_version = 2;",
        )?;
        conn.execute("INSERT INTO codex_threads VALUES (?1, 'resumable')", [&id])?;
        drop(conn);
        let db = Store::open(&path)?;
        assert_eq!(
            db.conversation(&id)?,
            Some(Conversation {
                fast: false,
                id: "resumable".into(),
                runtime: "codex".into(),
                model_provider: None,
                model: None,
                effort: None,
            })
        );
        Ok(())
    }

    #[test]
    fn version_three_database_preserves_interrupted_turns() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let id = db.create("existing")?.id;
        assert_eq!(db.admit(&id, "request", "in flight")?, Admission::New(1));
        drop(db);

        let conn = Connection::open(&path)?;
        remove_worker_schema(&conn)?;
        conn.execute_batch(
            "DROP TABLE external_events;
             DROP TABLE attachments;
             PRAGMA user_version = 3;",
        )?;
        drop(conn);

        let db = Store::open(&path)?;
        let history = db.get(&id)?.unwrap();
        assert!(!history.active);
        assert!(matches!(&history.events[0].body, EventBody::UserMessage { text, .. } if text == "in flight"));
        assert!(matches!(history.events.last().map(|event| &event.body),
            Some(EventBody::TurnFinished { outcome }) if outcome == "failed"));
        assert!(!db.admit_external_events()?);
        Ok(())
    }

    #[test]
    fn version_four_database_drops_legacy_watch_tables() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let id = db.create("existing")?.id;
        assert_eq!(db.admit(&id, "request", "in flight")?, Admission::New(1));
        drop(db);
        let conn = Connection::open(&path)?;
        remove_worker_schema(&conn)?;
        conn.execute_batch(
            "DROP TABLE external_events;
             CREATE TABLE git_watches (name TEXT PRIMARY KEY);
             CREATE TABLE git_watch_wakeups (id INTEGER PRIMARY KEY, name TEXT REFERENCES git_watches(name));
             DROP TABLE attachments;
             PRAGMA user_version = 4;",
        )?;
        drop(conn);

        let db = Store::open(&path)?;
        let history = db.get(&id)?.unwrap();
        assert!(!history.active);
        assert!(matches!(&history.events[0].body, EventBody::UserMessage { text, .. } if text == "in flight"));
        assert!(matches!(history.events.last().map(|event| &event.body),
            Some(EventBody::TurnFinished { outcome }) if outcome == "failed"));
        let conn = Connection::open(&path)?;
        let tables: i64 = conn.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('git_watches', 'git_watch_wakeups')",
            [], |row| row.get(0),
        )?;
        assert_eq!(tables, 0);
        Ok(())
    }

    #[test]
    fn dispatch_probe_ignores_completed_and_running_work_but_finds_retries() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let empty = Default::default();
        assert_eq!(db.pending_work(&empty, &empty)?, PendingWork::default());
        let thread = db.create("Idle queue")?.id;
        db.admit(&thread, "start", "work")?;
        let active = std::collections::HashSet::from([thread.clone()]);
        assert!(db.pending_work(&empty, &empty)?.turns);
        db.write(|tx| {
            tx.execute("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x < 3000)
                INSERT INTO worker_jobs(id, thread_id, origin, workspace, spec, remote, outcome)
                SELECT cast(x AS TEXT), ?1, 1, 'fixture', json_object('id', x),
                    json_object('output',printf('%04096d',x)), 'completed' FROM n", [&thread])?;
            Ok(())
        })?;
        let start = std::time::Instant::now();
        let count = db.read(|conn| Ok(conn.query_row(
            "SELECT count(*) FROM worker_jobs NOT INDEXED WHERE outcome IS NULL
             OR json_extract(remote, '$.integration_retry') = 1", [], |row| row.get::<_, i64>(0),
        )?))?;
        let scan = start.elapsed();
        assert_eq!(count, 0);
        let start = std::time::Instant::now();
        for _ in 0..100 {
            assert_eq!(db.pending_work(&active, &empty)?, PendingWork::default());
        }
        eprintln!("dispatch completed=3000 full_scan_ms={:.3} probe_mean_ms={:.3}",
            scan.as_secs_f64() * 1000., start.elapsed().as_secs_f64() * 10.);
        db.write(|tx| {
            tx.execute("UPDATE worker_jobs SET remote = json_object('integration_retry',1) WHERE id='99'", [])?;
            Ok(())
        })?;
        assert_eq!(db.pending_work(&active, &empty)?.worker.as_deref(), Some("99"));
        assert!(db.pending_work(&active, &["99".to_owned()].into())?.worker.is_none());
        Ok(())
    }

    #[test]
    fn external_events_wait_in_order_and_are_idempotent_across_restart() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        let id = db.create("supervision")?.id;
        assert_eq!(db.admit(&id, "original", "busy")?, Admission::New(1));
        assert_eq!(db.enqueue_external_event("missing", "first", "one")?, ExternalEventAdmission::Missing);
        assert_eq!(db.enqueue_external_event(&id, "first", "one")?, ExternalEventAdmission::Accepted);
        assert_eq!(db.enqueue_external_event(&id, "second", "two")?, ExternalEventAdmission::Accepted);
        assert_eq!(db.enqueue_external_event(&id, "first", "changed")?, ExternalEventAdmission::Conflict);
        assert!(!db.pending_work(&Default::default(), &Default::default())?.external);
        assert!(!db.admit_external_events()?);
        drop(db);

        let db = Store::open(&path)?;
        assert_eq!(db.enqueue_external_event(&id, "first", "one")?, ExternalEventAdmission::Accepted);
        for expected in ["busy", "one", "two"] {
            let mut turns = db.active_turns()?;
            assert_eq!(turns.len(), 1);
            let turn = turns.pop().unwrap();
            assert_eq!(turn.text, expected);
            db.checkpoint(&turn, None, None, &[EventBody::TurnFinished { outcome: "completed".into() }])?;
            assert_eq!(db.pending_work(&Default::default(), &Default::default())?.external, expected != "two");
            assert_eq!(db.admit_external_events()?, expected != "two");
        }
        drop(db);
        let db = Store::open(&path)?;
        assert_eq!(db.enqueue_external_event(&id, "second", "two")?, ExternalEventAdmission::Accepted);
        assert!(!db.admit_external_events()?);
        Ok(())
    }

    #[test]
    fn existing_unrecognized_database_is_left_alone() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let old = Connection::open(&path)?;
        old.execute_batch(
            "CREATE TABLE legacy (message TEXT); INSERT INTO legacy VALUES ('original');",
        )?;
        assert!(Store::open(&path).is_err());
        let message: String = old.query_row("SELECT message FROM legacy", [], |row| row.get(0))?;
        assert_eq!(message, "original");
        let version: u32 = old.pragma_query_value(None, "user_version", |row| row.get(0))?;
        assert_eq!(version, 0);
        Ok(())
    }

    #[test]
    fn approval_is_typed_and_survives_progress_checkpoints() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let db = Store::open(&temp.path().join("conversations.sqlite3"))?;
        let id = db.create("Integration")?.id;
        db.admit(&id, "post", "Push this commit")?;
        let turn = &db.active_turns()?[0];
        db.checkpoint(turn, None, Some("push"), &[EventBody::Approval {
            prompt_id: "push".into(),
            text: "Push base..head".into(),
        }])?;
        db.checkpoint(turn, None, None, &[])?;
        assert_eq!(db.get(&id)?.unwrap().pending.unwrap().kind, PromptKind::Approval);
        assert_eq!(db.answer(&id, "push", "yes")?, Action::Conflict);
        assert_eq!(db.approve(&id, "another", true)?, Action::Conflict);
        assert_eq!(db.approve(&id, "push", false)?, Action::Accepted(3));
        assert_eq!(db.approve(&id, "push", true)?, Action::Conflict);
        assert!(matches!(db.prompt_decision(turn, "push")?, Some(EventBody::ApprovalDecided { approved: false, .. })));
        assert!(db.get(&id)?.unwrap().pending.is_none());
        Ok(())
    }

    #[test]
    fn schedule_and_prompt_are_durable_and_single_use() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("conversations.sqlite3");
        let db = Store::open(&path)?;
        db.schedule("Daily", "check", 60, 100)?;
        let turn = &db.active_turns()?[0];
        let id = turn.thread_id.clone();
        db.checkpoint(
            turn,
            None,
            Some("q1"),
            &[EventBody::Question {
                prompt_id: "q1".into(),
                text: "Which one?".into(),
            }],
        )?;
        drop(db);

        let db = Store::open(&path)?;
        db.schedule("Daily", "check", 60, 700)?;
        assert_eq!(db.list()?.len(), 1);
        assert_eq!(db.get(&id)?.unwrap().pending.unwrap().id, "q1");
        assert_eq!(db.answer(&id, "q1", "first")?, Action::Accepted(3));
        assert_eq!(db.answer(&id, "q1", "duplicate")?, Action::Conflict);
        assert_eq!(db.cancel(&id)?, Action::Accepted(4));
        assert_eq!(db.cancel(&id)?, Action::Accepted(4));
        db.checkpoint(
            &db.active_turns()?[0],
            None,
            None,
            &[EventBody::TurnFinished {
                outcome: "cancelled".into(),
            }],
        )?;
        db.schedule("Daily", "check", 60, 700)?;
        db.schedule("Daily", "check", 60, 700)?;
        assert_eq!(db.active_turns()?[0].cursor, 6);
        assert_eq!(db.get(&id)?.unwrap().events.len(), 6);
        Ok(())
    }
}

#[cfg(test)]
mod dogfood_model_tests {
    use super::*;

    #[test]
    fn dogfood_model_change_resets_only_the_selected_runtime_and_persists() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let path = temporary.path().join("conversations.sqlite3");
        let store = Store::open(&path)?;
        let first = store.create("First")?.id;
        let second = store.create("Second")?.id;
        let runtime = Conversation { fast: false, id: "session-a".into(), runtime: "codex".into(),
            model_provider: None, model: Some("default".into()), effort: None };
        store.set_conversation(&first, &runtime)?;
        store.set_conversation(&second, &runtime)?;
        store.set_conversation_model(&first, Some("chosen"))?;
        assert!(store.conversation(&first)?.is_none());
        assert_eq!(store.conversation(&second)?, Some(runtime));
        drop(store);
        let reopened = Store::open(&path)?;
        assert_eq!(reopened.conversation_model(&first)?.as_deref(), Some("chosen"));
        reopened.set_conversation_model(&first, None)?;
        assert_eq!(reopened.conversation_model(&first)?, None);
        Ok(())
    }

    #[test]
    fn dogfood_reference_folder_bookmarks_are_idempotent_and_survive_reopen() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let path = temporary.path().join("conversations.sqlite3");
        let folder = fuzukue_server_protocol::ReferenceFolder {
            toryo_id: "fixture".into(), path: "notes/references".into(),
        };
        let store = Store::open(&path)?;
        store.add_reference_folder(&folder)?;
        store.add_reference_folder(&folder)?;
        drop(store);
        assert_eq!(Store::open(&path)?.reference_folders()?, vec![folder]);
        Ok(())
    }
}

#[cfg(all(target_os = "linux", feature = "dev-history-import"))]
pub(crate) mod history_import;
