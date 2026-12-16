use super::{desk_busy, create, create_turn, document_renames, last_cursor, title, Action, Store, Turn};
use anyhow::{Context, Result};
use fuzukue_server_protocol::{
    Document, DocumentEditContext, DocumentEditProposal, DocumentLocator, DocumentParent,
    DocumentParentExpectation, DocumentRoute, DocumentSummary, FileEntry, PermissionMode,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::json;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DocumentOutcome<T> {
    Accepted(T),
    MissingDocument,
    MissingThread,
    ParentChanged,
    RequestConflict,
    RenamePending,
    Busy,
}

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE documents (
             id TEXT PRIMARY KEY,
             toryo_id TEXT NOT NULL,
             root_id TEXT NOT NULL,
             relative_path TEXT NOT NULL,
             display_name TEXT NOT NULL,
             parent_thread_id TEXT REFERENCES threads(id),
             UNIQUE (toryo_id, root_id, relative_path)
         );
         CREATE TABLE thread_archives (
             thread_id TEXT PRIMARY KEY REFERENCES threads(id)
         );
         CREATE TABLE document_requests (
             document_id TEXT NOT NULL REFERENCES documents(id),
             request_id TEXT NOT NULL,
             operation TEXT NOT NULL,
             thread_id TEXT NOT NULL REFERENCES threads(id),
             cursor INTEGER,
             PRIMARY KEY (document_id, request_id),
             UNIQUE (thread_id, cursor),
             FOREIGN KEY (thread_id, cursor) REFERENCES turns(thread_id, cursor)
         );
         PRAGMA user_version = 12;",
    )?;
    Ok(())
}

#[cfg(test)]
pub(super) fn remove_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DROP TABLE recent_documents;
         DROP TABLE document_renames;
         DROP TABLE document_requests;
         DROP TABLE documents;
         DROP TABLE thread_archives;",
    )?;
    Ok(())
}

fn register(
    tx: &Transaction<'_>,
    locator: &DocumentLocator,
    display_name: &str,
    origin: Option<&str>,
) -> Result<DocumentOutcome<Document>> {
    if document_renames::destination_reserved(tx, locator)? {
        return Ok(DocumentOutcome::RenamePending);
    }
    let locator_params = params![locator.toryo_id, locator.root_id, locator.relative_path];
    let existing = tx
        .query_row(
            "SELECT id FROM documents
             WHERE toryo_id = ?1 AND root_id = ?2 AND relative_path = ?3",
            locator_params,
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let id = match existing {
        Some(id) => id,
        None => {
            if let Some(thread_id) = origin {
                if title(tx, thread_id)?.is_none() {
                    return Ok(DocumentOutcome::MissingThread);
                }
            }
            tx.query_row(
                "INSERT INTO documents
                     (id, toryo_id, root_id, relative_path, display_name, parent_thread_id)
                 VALUES ('document-' || lower(hex(randomblob(16))), ?1, ?2, ?3, ?4, ?5)
                 RETURNING id",
                params![
                    locator.toryo_id,
                    locator.root_id,
                    locator.relative_path,
                    display_name,
                    origin
                ],
                |row| row.get(0),
            )?
        }
    };
    let document = get_document(tx, &id)?.context("Read registered document")?;
    Ok(DocumentOutcome::Accepted(document))
}

pub(super) fn register_generated(
    tx: &Transaction<'_>,
    locator: &DocumentLocator,
    display_name: &str,
    origin: &str,
) -> Result<Document> {
    let mut document = match register(tx, locator, display_name, Some(origin))? {
        DocumentOutcome::Accepted(document) => document,
        // Completion is retried until the pending rename releases the destination.
        DocumentOutcome::RenamePending => anyhow::bail!("A pending rename holds a generated path"),
        _ => anyhow::bail!("Missing document generation conversation"),
    };
    // A file listing can register the locator between publication and completion.
    if document.parent.is_none() {
        tx.execute(
            "UPDATE documents SET parent_thread_id = ?1 WHERE id = ?2",
            params![origin, document.id],
        )?;
        document = get_document(tx, &document.id)?.context("Read generated document")?;
    }
    Ok(document)
}

// History belongs to the same server profile as the tabs. Keep only IDs
// so a rename updates both the name and path. Seed older installations from
// actual open/restore receipts, never from a directory listing.
const RECENT_LIMIT: i64 = 16;

pub(super) fn init_recents(tx: &Transaction<'_>) -> Result<()> {
    if tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'recent_documents')",
        [], |row| row.get::<_, bool>(0))? {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE recent_documents (
             position INTEGER PRIMARY KEY,
             document_id TEXT NOT NULL UNIQUE REFERENCES documents(id) ON DELETE CASCADE
         );",
    )?;
    tx.execute(
        r#"INSERT INTO recent_documents(position, document_id)
         SELECT MAX(r.sequence), d.id FROM editor_tab_requests r
         JOIN documents d ON d.id = CASE WHEN json_valid(r.result)
             THEN json_extract(r.result, '$.target.document_id') END
         WHERE CASE WHEN json_valid(r.action) THEN
             r.action = '"restore"' OR json_type(r.action, '$.open') IS NOT NULL END
         GROUP BY d.id ORDER BY MAX(r.sequence) DESC LIMIT ?1"#,
        [RECENT_LIMIT],
    )?;
    Ok(())
}

pub(super) fn record_recent(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    // SQLite assigns a new rowid even on replacement. This orders opens
    // within the same second and keeps a repeated open in just one row.
    let changed = tx.execute(
        "INSERT OR REPLACE INTO recent_documents(document_id) SELECT id FROM documents WHERE id = ?1",
        [id],
    )?;
    tx.execute(
        "DELETE FROM recent_documents WHERE position <= (
             SELECT position FROM recent_documents ORDER BY position DESC LIMIT 1 OFFSET ?1
         )",
        [RECENT_LIMIT],
    )?;
    Ok(changed != 0)
}

fn document_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<DocumentSummary> {
    Ok(DocumentSummary {
        id: row.get(0)?,
        display_name: row.get(1)?,
        locator: DocumentLocator {
            toryo_id: row.get(2)?,
            root_id: row.get(3)?,
            relative_path: row.get(4)?,
        },
    })
}

impl Store {
    /// A hover can expose a whole directory. Commit all of its stable IDs
    /// together instead of waiting for a separate SQLite commit for each row.
    pub(crate) fn register_listing(&self, host: &str, root: &str, entries: &mut [FileEntry]) -> Result<()> {
        self.write(|tx| {
            for entry in entries.iter_mut().filter(|entry| !entry.is_directory) {
                let locator = DocumentLocator {
                    toryo_id: host.into(), root_id: root.into(), relative_path: entry.relative_path.clone(),
                };
                entry.document_id = match register(tx, &locator, &entry.name, None)? {
                    DocumentOutcome::Accepted(document) => Some(document.id),
                    DocumentOutcome::RenamePending => None,
                    _ => anyhow::bail!("Could not register a document"),
                };
            }
            Ok(())
        })
    }

    pub(crate) fn register_document(
        &self,
        locator: &DocumentLocator,
        display_name: &str,
        origin: Option<&str>,
    ) -> Result<DocumentOutcome<Document>> {
        self.write(|tx| register(tx, locator, display_name, origin))
    }

    pub(crate) fn recent_documents(&self) -> Result<Vec<DocumentSummary>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.id, d.display_name, d.toryo_id, d.root_id, d.relative_path
                 FROM recent_documents r JOIN documents d ON d.id = r.document_id
                 ORDER BY r.position DESC",
            )?;
            let rows = stmt.query_map([], document_summary)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn record_document_preview(&self, id: &str) -> Result<bool> {
        self.write(|tx| record_recent(tx, id))
    }

    pub(crate) fn list_documents(&self) -> Result<Vec<DocumentSummary>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, display_name, toryo_id, root_id, relative_path
                 FROM documents ORDER BY display_name, id",
            )?;
            let rows = stmt.query_map([], document_summary)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub(crate) fn document(&self, id: &str) -> Result<Option<Document>> {
        self.read(|conn| get_document(conn, id))
    }

    pub(crate) fn legacy_tab_documents(&self, toryo_id: &str) -> Result<Vec<Document>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT document.id FROM documents document
                 JOIN editor_tabs tab ON tab.document_id = document.id
                 WHERE document.toryo_id = ?1 ORDER BY tab.position",
            )?;
            let ids = stmt.query_map([toryo_id], |row| row.get::<_, String>(0))?;
            ids.map(|id| get_document(conn, &id?)?.context("Read legacy tab document"))
                .collect()
        })
    }

    pub(crate) fn migrate_document(
        &self,
        id: &str,
        previous: &DocumentLocator,
        locator: &DocumentLocator,
    ) -> Result<DocumentOutcome<Document>> {
        self.write(|tx| {
            let Some(document) = get_document(tx, id)? else {
                return Ok(DocumentOutcome::MissingDocument);
            };
            if document.locator == *locator {
                return Ok(DocumentOutcome::Accepted(document));
            }
            if document.locator != *previous {
                return Ok(DocumentOutcome::RequestConflict);
            }
            if document_renames::destination_reserved(tx, locator)?
                || document_renames::unresolved(tx, id)?.is_some()
            {
                return Ok(DocumentOutcome::RenamePending);
            }
            // Move the locator in place so tab positions, generations, receipts,
            // and document conversations keep their existing foreign keys.
            let changed = tx.execute(
                "UPDATE documents SET toryo_id = ?2, root_id = ?3, relative_path = ?4
                 WHERE id = ?1 AND NOT EXISTS (
                    SELECT 1 FROM documents
                    WHERE toryo_id = ?2 AND root_id = ?3 AND relative_path = ?4
                 )",
                params![id, locator.toryo_id, locator.root_id, locator.relative_path],
            )?;
            if changed == 0 {
                return Ok(DocumentOutcome::RequestConflict);
            }
            let document = get_document(tx, id)?.context("Read migrated document")?;
            Ok(DocumentOutcome::Accepted(document))
        })
    }

    pub(crate) fn turn_document(&self, turn: &Turn) -> Result<Option<Document>> {
        self.read(|conn| {
            let id = conn
                .query_row(
                    "SELECT document_id FROM document_requests WHERE thread_id = ?1 AND cursor = ?2",
                    params![turn.thread_id, turn.cursor],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            match id {
                Some(id) => get_document(conn, &id),
                None => Ok(None),
            }
        })
    }

    pub(crate) fn turn_document_edit(
        &self,
        turn: &Turn,
    ) -> Result<Option<(Document, DocumentEditContext, String)>> {
        self.read(|conn| {
            let request = conn.query_row(
                "SELECT document_id, operation, request_id FROM document_requests WHERE thread_id = ?1 AND cursor = ?2",
                params![turn.thread_id, turn.cursor],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)),
            ).optional()?;
            let Some((id, operation, request_id)) = request else {
                return Ok(None);
            };
            let Some(edit) = decode_edit(&operation)? else {
                return Ok(None);
            };
            let document = get_document(conn, &id)?.context("Read document for edit")?;
            Ok(Some((document, edit, request_id)))
        })
    }

    pub(crate) fn document_edit_proposal(
        &self,
        id: &str,
        request: &str,
    ) -> Result<Option<(DocumentEditContext, DocumentEditProposal)>> {
        self.read(|conn| {
            let result = conn.query_row(
                "SELECT r.operation, t.work FROM document_requests r
                 JOIN turns t USING (thread_id, cursor)
                 WHERE r.document_id = ?1 AND r.request_id = ?2 AND t.finished = 1",
                params![id, request],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            ).optional()?;
            let Some((operation, Some(work))) = result else {
                return Ok(None);
            };
            let Some(edit) = decode_edit(&operation)? else {
                return Ok(None);
            };
            let work: serde_json::Value = serde_json::from_str(&work)?;
            let Some(proposal) = work.get("document_edit_proposal") else {
                return Ok(None);
            };
            Ok(Some((edit, serde_json::from_value(proposal.clone())?)))
        })
    }

    pub(crate) fn post_document_instruction(
        &self,
        id: &str,
        request: &str,
        route: &DocumentRoute,
        text: &str,
        edit: Option<&DocumentEditContext>,
        default_permission: PermissionMode,
    ) -> Result<DocumentOutcome<(String, u64)>> {
        self.write(|tx| {
            let mut operation = json!({ "instruction": route });
            if let Some(edit) = edit {
                operation["edit"] = serde_json::to_value(edit)?;
            }
            let operation = serde_json::to_string(&operation)?;
            // Check the receipt first. A successful request keeps its original destination
            // even if the parent changed while the acknowledgement was in flight.
            if let Some(previous) = receipt(tx, id, request)? {
                return Ok(match previous.cursor {
                    Some(cursor)
                        if previous.operation == operation
                            && previous.text.as_deref() == Some(text) =>
                    {
                        DocumentOutcome::Accepted((previous.thread_id, cursor as u64))
                    }
                    _ => DocumentOutcome::RequestConflict,
                });
            }

            let Some(document) = get_document(tx, id)? else {
                return Ok(DocumentOutcome::MissingDocument);
            };
            let destination = match route {
                DocumentRoute::Thread { thread_id } => Some(thread_id.as_str()),
                DocumentRoute::Parent { expected_parent } => {
                    if !parent_matches(&document, expected_parent) {
                        return Ok(DocumentOutcome::ParentChanged);
                    }
                    document
                        .parent
                        .as_ref()
                        .map(|parent| parent.thread_id.as_str())
                }
            };
            let thread_id = match destination {
                Some(thread_id) => {
                    if title(tx, thread_id)?.is_none() {
                        return Ok(DocumentOutcome::MissingThread);
                    }
                    if desk_busy(tx, thread_id)? {
                        return Ok(DocumentOutcome::Busy);
                    }
                    thread_id.to_owned()
                }
                None => new_parent(tx, id, &document.display_name, default_permission)?,
            };
            // The internal namespace keeps legacy and document turns distinct even
            // when their client-generated request IDs happen to match.
            let turn_key: String = tx.query_row(
                "SELECT 'document:' || lower(hex(randomblob(16)))",
                [],
                |row| row.get(0),
            )?;
            let cursor = create_turn(tx, &thread_id, &turn_key, request, text, Vec::new())?;
            record_receipt(tx, id, request, &operation, &thread_id, Some(cursor))?;
            Ok(DocumentOutcome::Accepted((thread_id, cursor as u64)))
        })
    }

    pub(crate) fn change_document_parent(
        &self,
        id: &str,
        request: &str,
        expected: &DocumentParentExpectation,
        destination: Option<&str>,
        default_permission: PermissionMode,
    ) -> Result<DocumentOutcome<String>> {
        self.write(|tx| {
            let operation = serde_json::to_string(&json!({
                "expected_parent": expected, "destination": destination,
            }))?;
            if let Some(previous) = receipt(tx, id, request)? {
                return Ok(if previous.operation == operation {
                    DocumentOutcome::Accepted(previous.thread_id)
                } else {
                    DocumentOutcome::RequestConflict
                });
            }

            let Some(document) = get_document(tx, id)? else {
                return Ok(DocumentOutcome::MissingDocument);
            };
            if !parent_matches(&document, expected) {
                return Ok(DocumentOutcome::ParentChanged);
            }
            let thread_id = match destination {
                Some(thread_id) => {
                    if title(tx, thread_id)?.is_none() {
                        return Ok(DocumentOutcome::MissingThread);
                    }
                    set_parent(tx, id, thread_id)?;
                    thread_id.to_owned()
                }
                None => new_parent(tx, id, &document.display_name, default_permission)?,
            };
            record_receipt(tx, id, request, &operation, &thread_id, None)?;
            Ok(DocumentOutcome::Accepted(thread_id))
        })
    }

    pub(crate) fn set_thread_archived(&self, id: &str, archived: bool) -> Result<Action> {
        self.write(|tx| {
            if title(tx, id)?.is_none() {
                return Ok(Action::Missing);
            }
            if archived {
                tx.execute(
                    "INSERT OR IGNORE INTO thread_archives(thread_id) VALUES (?1)",
                    [id],
                )?;
            } else {
                tx.execute("DELETE FROM thread_archives WHERE thread_id = ?1", [id])?;
            }
            Ok(Action::Accepted(last_cursor(tx, id)? as u64))
        })
    }
}

pub(super) fn get_document(conn: &Connection, id: &str) -> Result<Option<Document>> {
    Ok(conn
        .query_row(
            "SELECT d.toryo_id, d.root_id, d.relative_path, d.display_name, t.id, t.title,
                    a.thread_id IS NOT NULL
             FROM documents d
             LEFT JOIN threads t ON t.id = d.parent_thread_id
             LEFT JOIN thread_archives a ON a.thread_id = t.id
             WHERE d.id = ?1",
            [id],
            |row| {
                let parent = row
                    .get::<_, Option<String>>(4)?
                    .map(|thread_id| -> rusqlite::Result<_> {
                        Ok(DocumentParent {
                            thread_id,
                            title: row.get(5)?,
                            archived: row.get(6)?,
                        })
                    })
                    .transpose()?;
                Ok(Document {
                    id: id.to_owned(),
                    locator: DocumentLocator {
                        toryo_id: row.get(0)?,
                        root_id: row.get(1)?,
                        relative_path: row.get(2)?,
                    },
                    display_name: row.get(3)?,
                    parent,
                })
            },
        )
        .optional()?)
}

fn parent_matches(document: &Document, expectation: &DocumentParentExpectation) -> bool {
    match expectation {
        DocumentParentExpectation::Unassigned => document.parent.is_none(),
        DocumentParentExpectation::Thread { thread_id } => document
            .parent
            .as_ref()
            .is_some_and(|parent| &parent.thread_id == thread_id),
    }
}

fn set_parent(tx: &Transaction<'_>, document: &str, thread: &str) -> Result<()> {
    let changed = tx.execute(
        "UPDATE documents SET parent_thread_id = ?2 WHERE id = ?1 AND parent_thread_id IS NOT ?2",
        params![document, thread],
    )?;
    if changed != 0 {
        tx.execute(
            "UPDATE editor_tabs SET last_used_at = MAX(last_used_at, unixepoch())
             WHERE document_id = ?1 AND closed_sequence IS NULL",
            [document],
        )?;
    }
    Ok(())
}

fn new_parent(
    tx: &Transaction<'_>,
    document: &str,
    display_name: &str,
    permission_mode: PermissionMode,
) -> Result<String> {
    let thread = create(tx, display_name, "manual", permission_mode)?;
    set_parent(tx, document, &thread.id)?;
    Ok(thread.id)
}

fn decode_edit(operation: &str) -> Result<Option<DocumentEditContext>> {
    #[derive(serde::Deserialize)]
    struct Context {
        edit: Option<DocumentEditContext>,
    }
    Ok(serde_json::from_str::<Context>(operation)?.edit)
}

struct Receipt {
    operation: String,
    thread_id: String,
    cursor: Option<i64>,
    text: Option<String>,
}

fn receipt(tx: &Transaction<'_>, document: &str, request: &str) -> Result<Option<Receipt>> {
    Ok(tx
        .query_row(
            "SELECT r.operation, r.thread_id, r.cursor, t.text
             FROM document_requests r LEFT JOIN turns t USING (thread_id, cursor)
             WHERE r.document_id = ?1 AND r.request_id = ?2",
            params![document, request],
            |row| {
                Ok(Receipt {
                    operation: row.get(0)?,
                    thread_id: row.get(1)?,
                    cursor: row.get(2)?,
                    text: row.get(3)?,
                })
            },
        )
        .optional()?)
}

fn record_receipt(
    tx: &Transaction<'_>,
    document: &str,
    request: &str,
    operation: &str,
    thread: &str,
    cursor: Option<i64>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO document_requests (document_id, request_id, operation, thread_id, cursor)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![document, request, operation, thread, cursor],
    )?;
    Ok(())
}
