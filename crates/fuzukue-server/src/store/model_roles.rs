use anyhow::Result;
use fuzukue_server_protocol::{ConversationModelSelection, FastMode, ModelRole};
use rusqlite::{OptionalExtension, Transaction, params};

use super::{Store, model_backend, valid_model_id};

pub(super) fn fast_name(fast: FastMode) -> &'static str {
    match fast {
        FastMode::Off => "off",
        FastMode::On => "on",
        FastMode::Auto => "auto",
    }
}

fn fast_mode(value: &str) -> FastMode {
    match value {
        "on" => FastMode::On,
        "auto" => FastMode::Auto,
        _ => FastMode::Off,
    }
}

pub(super) fn selection(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConversationModelSelection> {
    Ok(ConversationModelSelection {
        backend: model_backend(row.get::<_, Option<String>>(0)?.as_deref()),
        model: row.get(1)?,
        effort: row.get(2)?,
        automatic: row.get(3)?,
        fast: fast_mode(&row.get::<_, String>(4)?),
    })
}

pub(super) fn init(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS role_models (
            scope TEXT NOT NULL,
            role TEXT NOT NULL,
            backend TEXT NOT NULL,
            model TEXT NOT NULL,
            effort TEXT,
            PRIMARY KEY (scope, role)
        );",
    )?;
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('desk_conversations') WHERE name = 'fast')",
        [], |row| row.get::<_, bool>(0),
    )? {
        tx.execute_batch("ALTER TABLE desk_conversations ADD COLUMN fast INTEGER NOT NULL DEFAULT 0;")?;
    }
    for table in ["role_models", "conversation_models"] {
        for (column, definition) in [
            ("automatic", "INTEGER NOT NULL DEFAULT 0"),
            ("fast", "TEXT NOT NULL DEFAULT 'off'"),
        ] {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
                [table, column],
                |row| row.get::<_, bool>(0),
            )? {
                tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {definition};"))?;
            }
        }
    }
    Ok(())
}

impl Store {
    pub(crate) fn role_model(
        &self,
        thread: Option<&str>,
        role: ModelRole,
    ) -> Result<Option<ConversationModelSelection>> {
        if let Some(thread) = thread.filter(|_| role == ModelRole::Front) {
            return self.conversation_selection(thread);
        }
        self.read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT backend, model, effort, automatic, fast FROM role_models WHERE scope = ?1 AND role = ?2",
                    params![thread.unwrap_or_default(), role.as_str()],
                    selection,
                )
                .optional()?)
        })
    }

    pub(crate) fn set_role_model(
        &self,
        thread: Option<&str>,
        role: ModelRole,
        selection: Option<&ConversationModelSelection>,
    ) -> Result<()> {
        if let Some(thread) = thread.filter(|_| role == ModelRole::Front) {
            return self.write_conversation_selection(thread, selection, false);
        }
        self.write(|tx| {
            if let Some(thread) = thread {
                anyhow::ensure!(
                    tx.query_row("SELECT EXISTS(SELECT 1 FROM threads WHERE id = ?1)", [thread], |r| r.get::<_, bool>(0))?,
                    "Unknown conversation",
                );
            }
            let scope = thread.unwrap_or_default();
            if let Some(choice) = selection {
                let backend = choice.backend.ok_or_else(|| anyhow::anyhow!("Choose a backend for the model"))?;
                anyhow::ensure!(valid_model_id(&choice.model)
                    && choice.effort.as_deref().is_none_or(valid_model_id), "Invalid model or effort");
                tx.execute(
                    "INSERT INTO role_models(scope, role, backend, model, effort, automatic, fast) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(scope, role) DO UPDATE SET backend = excluded.backend,
                         model = excluded.model, effort = excluded.effort,
                         automatic = excluded.automatic, fast = excluded.fast",
                    params![scope, role.as_str(), backend.as_str(), choice.model, choice.effort, choice.automatic, fast_name(choice.fast)],
                )?;
            } else {
                tx.execute("DELETE FROM role_models WHERE scope = ?1 AND role = ?2", params![scope, role.as_str()])?;
            }
            Ok(())
        })
    }
}
