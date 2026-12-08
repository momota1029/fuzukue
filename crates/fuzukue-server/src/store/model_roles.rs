use anyhow::Result;
use fuzukue_server_protocol::{ConversationModelSelection, ModelRole};
use rusqlite::{OptionalExtension, Transaction, params};

use super::{Store, model_backend, valid_model_id};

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
                    "SELECT backend, model, effort FROM role_models WHERE scope = ?1 AND role = ?2",
                    params![thread.unwrap_or_default(), role.as_str()],
                    |row| {
                        Ok(ConversationModelSelection {
                            backend: model_backend(Some(&row.get::<_, String>(0)?)),
                            model: row.get(1)?,
                            effort: row.get(2)?,
                        })
                    },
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
                    "INSERT INTO role_models(scope, role, backend, model, effort) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(scope, role) DO UPDATE SET backend = excluded.backend,
                         model = excluded.model, effort = excluded.effort",
                    params![scope, role.as_str(), backend.as_str(), choice.model, choice.effort],
                )?;
            } else {
                tx.execute("DELETE FROM role_models WHERE scope = ?1 AND role = ?2", params![scope, role.as_str()])?;
            }
            Ok(())
        })
    }
}
