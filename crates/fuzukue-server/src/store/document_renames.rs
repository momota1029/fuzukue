use super::{documents::get_document, Store};
use anyhow::{ensure, Result};
use fuzukue_server_protocol::DocumentLocator;
use rusqlite::{params, Connection, OptionalExtension, Transaction};

pub(crate) const RENAMED: &str = "renamed";
pub(crate) const UNCONFIRMED: &str = "DocumentRenameUnconfirmed";

pub(crate) struct DocumentRename {
    pub request_id: String,
    pub source: DocumentLocator,
    pub destination: String,
    pub expected_revision: String,
    pub outcome: Option<String>,
}

impl DocumentRename {
    pub fn destination_locator(&self) -> DocumentLocator {
        DocumentLocator {
            relative_path: self.destination.clone(),
            ..self.source.clone()
        }
    }

    pub fn display_name(&self) -> &str {
        self.destination
            .rsplit('/')
            .next()
            .unwrap_or(&self.destination)
    }
}

pub(crate) enum RenameAdmission {
    Recorded(DocumentRename),
    Missing,
    Conflict,
    Pending,
    DestinationExists,
    SamePath,
    ToryoUnavailable,
}

// Also called on current databases. Store::open sets the final schema
// version after migrations, so this idempotent check must not lower it.
pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS document_renames (
             document_id TEXT NOT NULL REFERENCES documents(id),
             operation_id TEXT NOT NULL,
             request_id TEXT NOT NULL,
             toryo_id TEXT NOT NULL,
             workspace TEXT NOT NULL,
             source TEXT NOT NULL,
             destination TEXT NOT NULL,
             expected_revision TEXT NOT NULL,
             outcome TEXT,
             PRIMARY KEY (document_id, operation_id)
         );
         CREATE UNIQUE INDEX IF NOT EXISTS document_rename_destination ON document_renames (toryo_id, workspace, destination)
         WHERE outcome IS NULL OR outcome = 'DocumentRenameUnconfirmed';",
    )?;
    Ok(())
}

impl Store {
    pub(crate) fn begin_document_rename(
        &self,
        id: &str,
        operation_id: &str,
        destination: &str,
        expected_revision: &str,
        route_available: impl FnOnce(&DocumentLocator) -> bool,
    ) -> Result<RenameAdmission> {
        self.write(|tx| {
            if let Some(rename) = receipt(tx, id, operation_id)? {
                return Ok(if rename.destination == destination && rename.expected_revision == expected_revision {
                    RenameAdmission::Recorded(rename)
                } else {
                    RenameAdmission::Conflict
                });
            }
            let Some(document) = get_document(tx, id)? else {
                return Ok(RenameAdmission::Missing);
            };
            if unresolved(tx, id)?.is_some() {
                return Ok(RenameAdmission::Pending);
            }
            let source = document.locator;
            if source.relative_path == destination {
                return Ok(RenameAdmission::SamePath);
            }
            if !route_available(&source) {
                return Ok(RenameAdmission::ToryoUnavailable);
            }
            let target = DocumentLocator { relative_path: destination.into(), ..source.clone() };
            let occupied: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM documents
                 WHERE toryo_id = ?1 AND root_id = ?2 AND relative_path = ?3)",
                params![target.toryo_id, target.root_id, target.relative_path],
                |row| row.get(0),
            )?;
            if occupied || destination_reserved(tx, &target)? {
                return Ok(RenameAdmission::DestinationExists);
            }
            let request_id: String = tx.query_row(
                "INSERT INTO document_renames
                    (document_id, operation_id, request_id, toryo_id, workspace, source, destination, expected_revision)
                 VALUES (?1, ?2, 'document-rename-' || lower(hex(randomblob(16))), ?3, ?4, ?5, ?6, ?7)
                 RETURNING request_id",
                params![id, operation_id, source.toryo_id, source.root_id, source.relative_path, destination, expected_revision],
                |row| row.get(0),
            )?;
            Ok(RenameAdmission::Recorded(DocumentRename {
                request_id,
                source,
                destination: destination.into(),
                expected_revision: expected_revision.into(),
                outcome: None,
            }))
        })
    }

    pub(crate) fn finish_document_rename(
        &self,
        id: &str,
        operation_id: &str,
        rename: &DocumentRename,
        outcome: &str,
    ) -> Result<String> {
        self.write(|tx| {
            let changed = tx.execute(
                "UPDATE document_renames SET outcome = ?3
                 WHERE document_id = ?1 AND operation_id = ?2
                   AND (outcome IS NULL OR outcome = 'DocumentRenameUnconfirmed')",
                params![id, operation_id, outcome],
            )?;
            if changed == 0 {
                return Ok(tx.query_row(
                    "SELECT outcome FROM document_renames WHERE document_id = ?1 AND operation_id = ?2",
                    params![id, operation_id],
                    |row| row.get(0),
                )?);
            }
            if outcome == RENAMED {
                // Retain the row and every foreign key that refers to its ID.
                let changed = tx.execute(
                    "UPDATE documents SET relative_path = ?5, display_name = ?6
                     WHERE id = ?1 AND toryo_id = ?2 AND root_id = ?3 AND relative_path = ?4",
                    params![id, rename.source.toryo_id, rename.source.root_id, rename.source.relative_path,
                            rename.destination, rename.display_name()],
                )?;
                ensure!(changed == 1, "Document locator changed while rename was pending");
            }
            Ok(outcome.into())
        })
    }

    pub(crate) fn unresolved_document_rename(&self, id: &str) -> Result<Option<String>> {
        self.read(|conn| unresolved(conn, id))
    }
}

pub(super) fn unresolved(conn: &Connection, id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT coalesce(outcome, 'pending') FROM document_renames WHERE document_id = ?1
         AND (outcome IS NULL OR outcome = 'DocumentRenameUnconfirmed')",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub(super) fn destination_reserved(conn: &Connection, locator: &DocumentLocator) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM document_renames
         WHERE toryo_id = ?1 AND workspace = ?2 AND destination = ?3
           AND (outcome IS NULL OR outcome = 'DocumentRenameUnconfirmed'))",
        params![locator.toryo_id, locator.root_id, locator.relative_path],
        |row| row.get(0),
    )?)
}

fn receipt(conn: &Connection, id: &str, operation_id: &str) -> Result<Option<DocumentRename>> {
    Ok(conn.query_row(
        "SELECT request_id, toryo_id, workspace, source, destination, expected_revision, outcome
         FROM document_renames WHERE document_id = ?1 AND operation_id = ?2",
        params![id, operation_id],
        |row| Ok(DocumentRename {
            request_id: row.get(0)?,
            source: DocumentLocator {
                toryo_id: row.get(1)?,
                root_id: row.get(2)?,
                relative_path: row.get(3)?,
            },
            destination: row.get(4)?,
            expected_revision: row.get(5)?,
            outcome: row.get(6)?,
        }),
    ).optional()?)
}
