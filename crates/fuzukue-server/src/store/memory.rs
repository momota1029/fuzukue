//! Shared desk memory. Tree changes and preservation of condensed items are atomic.

use super::Store;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_TITLE: usize = 160;
const MAX_BODY: usize = 2048;
const INDEX_BYTES: usize = 3072;
const INDEX_ROOTS: u32 = 20;
const TIDY_ITEMS: i64 = 80;
const WORKER_BYTES: usize = 4096;

pub(super) fn init(tx: &Transaction<'_>) -> Result<()> {
    // This additive table can also be opened by servers with another feature migration.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS memory_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            scope TEXT NOT NULL,
            parent_id INTEGER REFERENCES memory_items(id) ON DELETE SET NULL,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            worker_shared INTEGER NOT NULL,
            created_at INTEGER NOT NULL DEFAULT (unixepoch()),
            updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
            archived_at INTEGER,
            replaced_by INTEGER REFERENCES memory_items(id) ON DELETE SET NULL
        );
        CREATE INDEX IF NOT EXISTS memory_tree ON memory_items(scope, parent_id) WHERE archived_at IS NULL;
        CREATE INDEX IF NOT EXISTS memory_parent ON memory_items(parent_id);
        CREATE INDEX IF NOT EXISTS memory_replacement ON memory_items(replaced_by);",
    )?;
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct Item {
    id: i64,
    scope: String,
    parent_id: Option<i64>,
    title: String,
    body: String,
    worker_shared: bool,
    created_at: i64,
    updated_at: i64,
    archived_at: Option<i64>,
    replaced_by: Option<i64>,
}

#[derive(Serialize)]
struct Summary {
    id: i64,
    scope: String,
    parent_id: Option<i64>,
    title: String,
    worker_shared: bool,
    has_children: bool,
    archived: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Draft {
    pub scope: String,
    parent_id: Option<i64>,
    title: String,
    body: String,
    #[serde(default)]
    worker_shared: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edit {
    pub id: i64,
    parent_id: Option<i64>,
    title: Option<String>,
    body: Option<String>,
    worker_shared: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct List {
    pub scope: Option<String>,
    pub parent_id: Option<i64>,
    pub query: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub after_id: i64,
}

#[derive(Serialize)]
pub(crate) struct Page {
    items: Vec<Summary>,
    next_after_id: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct Index {
    items: Vec<Summary>,
    more_roots: bool,
    tidy_suggested: bool,
}

#[derive(Serialize)]
pub(crate) struct WorkerItem {
    title: String,
    body: String,
}

impl Store {
    pub(crate) fn memory_save(&self, draft: Draft) -> Result<Item> {
        self.write(|tx| insert(tx, draft))
    }

    pub(crate) fn memory_read(&self, id: i64) -> Result<Item> {
        self.read(|conn| item(conn, id))
    }

    pub(crate) fn memory_list(&self, filter: List) -> Result<Page> {
        ensure!(
            filter.query.as_ref().is_none_or(|q| q.len() <= 256),
            "Search is limited to 256 bytes"
        );
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT m.id, m.scope, m.parent_id, m.title, m.worker_shared,
                        EXISTS(SELECT 1 FROM memory_items WHERE parent_id = m.id AND archived_at IS NULL),
                        m.archived_at IS NOT NULL
                 FROM memory_items m
                 WHERE (?1 IS NULL OR m.scope = ?1)
                   AND (?2 IS NULL OR coalesce(m.parent_id, 0) = ?2)
                   AND (?3 IS NULL OR instr(lower(m.title || ' ' || m.body), lower(?3)) > 0)
                   AND (m.archived_at IS NOT NULL) = ?4 AND m.id > ?5
                 ORDER BY m.id LIMIT 31",
            )?;
            let mut items = stmt
                .query_map(
                    params![filter.scope, filter.parent_id, filter.query, filter.archived, filter.after_id],
                    summary,
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let next_after_id = if items.len() > 30 {
                items.pop();
                items.last().map(|item| item.id)
            } else {
                None
            };
            Ok(Page { items, next_after_id })
        })
    }

    pub(crate) fn memory_update(&self, edit: Edit) -> Result<Item> {
        self.write(|tx| {
            let current = active_item(tx, edit.id)?;
            let title = edit.title.as_deref().unwrap_or(&current.title).trim();
            let body = edit.body.as_deref().unwrap_or(&current.body).trim();
            validate_text(title, body)?;
            let parent = edit.parent_id.map_or(current.parent_id, parent_id);
            validate_parent(tx, &current.scope, parent, &[edit.id])?;
            tx.execute(
                "UPDATE memory_items SET parent_id = ?2, title = ?3, body = ?4,
                       worker_shared = ?5, updated_at = unixepoch() WHERE id = ?1",
                params![
                    edit.id,
                    parent,
                    title,
                    body,
                    edit.worker_shared.unwrap_or(current.worker_shared)
                ],
            )?;
            item(tx, edit.id)
        })
    }

    pub(crate) fn memory_condense(&self, ids: Vec<i64>, draft: Draft) -> Result<Item> {
        ensure!(
            (1..=30).contains(&ids.len()),
            "Condense 1 to 30 items at a time"
        );
        ensure!(
            ids.iter().copied().collect::<HashSet<_>>().len() == ids.len(),
            "Source IDs must be distinct"
        );
        self.write(|tx| {
            for id in &ids {
                let source = active_item(tx, *id)?;
                ensure!(source.scope == draft.scope, "Condense items within the same scope");
                ensure!(
                    !draft.worker_shared || source.worker_shared,
                    "A condensed item can be worker-shared only if every source is worker-shared"
                );
            }
            validate_parent(tx, &draft.scope, draft.parent_id.and_then(parent_id), &ids)?;
            let replacement = insert(tx, draft)?;
            for id in &ids {
                tx.execute(
                    "UPDATE memory_items SET archived_at = unixepoch(), replaced_by = ?2 WHERE id = ?1",
                    params![id, replacement.id],
                )?;
            }
            for id in ids {
                tx.execute(
                    "UPDATE memory_items SET parent_id = ?2, updated_at = unixepoch()
                     WHERE parent_id = ?1 AND archived_at IS NULL",
                    params![id, replacement.id],
                )?;
            }
            Ok(replacement)
        })
    }

    pub(crate) fn memory_restore(&self, id: i64, parent: Option<i64>) -> Result<Item> {
        self.write(|tx| {
            let original = item(tx, id)?;
            ensure!(
                original.archived_at.is_some(),
                "Memory item {id} is already active"
            );
            let parent = parent.map_or(original.parent_id, parent_id);
            validate_parent(tx, &original.scope, parent, &[id])?;
            tx.execute(
                "UPDATE memory_items SET parent_id = ?2, archived_at = NULL, replaced_by = NULL,
                       updated_at = unixepoch() WHERE id = ?1",
                params![id, parent],
            )?;
            item(tx, id)
        })
    }

    pub(crate) fn memory_delete(&self, id: i64) -> Result<()> {
        self.write(|tx| {
            ensure!(
                tx.execute("DELETE FROM memory_items WHERE id = ?1", [id])? == 1,
                "Unknown memory item {id}"
            );
            Ok(())
        })
    }

    pub(crate) fn memory_index(&self, scopes: &[String], query: &str) -> Result<Index> {
        let scopes = serde_json::to_string(scopes)?;
        let terms = search_terms(query)?;
        self.read(|conn| {
            let (total, roots): (i64, i64) = conn.query_row(
                "SELECT count(*), count(*) FILTER (WHERE parent_id IS NULL)
                 FROM memory_items WHERE archived_at IS NULL AND scope IN (SELECT value FROM json_each(?1))",
                [&scopes], |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let mut stmt = conn.prepare(
                "SELECT m.id, m.scope, m.parent_id, m.title, m.worker_shared,
                        EXISTS(SELECT 1 FROM memory_items WHERE parent_id = m.id AND archived_at IS NULL),
                        0
                 FROM memory_items m
                 WHERE m.archived_at IS NULL AND m.parent_id IS NULL
                   AND m.scope IN (SELECT value FROM json_each(?1))
                 ORDER BY (SELECT count(*) FROM json_each(?2)
                           WHERE instr(lower(m.title || ' ' || m.body), value) > 0) DESC,
                          updated_at DESC, id DESC LIMIT ?3",
            )?;
            // Leave room for the JSON wrapper and its two flags.
            let mut remaining = INDEX_BYTES - 64;
            let mut items = Vec::new();
            for row in stmt.query_map(params![scopes, terms, INDEX_ROOTS], summary)? {
                let row = row?;
                let cost = serde_json::to_vec(&row)?.len() + 1;
                if cost > remaining {
                    break;
                }
                remaining -= cost;
                items.push(row);
            }
            let more_roots = roots > items.len() as i64;
            Ok(Index { items, more_roots, tidy_suggested: more_roots || total >= TIDY_ITEMS })
        })
    }

    pub(crate) fn memory_for_worker(&self, scope: &str, query: &str) -> Result<Vec<WorkerItem>> {
        let terms = search_terms(query)?;
        self.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT title, body, (SELECT count(*) FROM json_each(?2)
                                     WHERE instr(lower(m.title || ' ' || m.body), value) > 0) AS score
                 FROM memory_items m
                 WHERE m.archived_at IS NULL AND m.worker_shared AND (m.scope = 'global' OR m.scope = ?1)
                 ORDER BY score DESC, m.updated_at DESC, m.id DESC LIMIT 8",
            )?;
            let mut remaining = WORKER_BYTES;
            let mut items = Vec::new();
            for row in stmt.query_map(params![scope, terms], |row| {
                Ok((WorkerItem { title: row.get(0)?, body: row.get(1)? }, row.get::<_, i64>(2)?))
            })? {
                let (row, score) = row?;
                if score == 0 {
                    break;
                }
                let cost = serde_json::to_vec(&row)?.len() + 1;
                if cost <= remaining {
                    remaining -= cost;
                    items.push(row);
                }
            }
            Ok(items)
        })
    }
}

fn search_terms(text: &str) -> Result<String> {
    let mut seen = HashSet::new();
    let words: Vec<_> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| (3..=128).contains(&word.len()))
        .map(str::to_lowercase)
        .filter(|word| {
            !matches!(
                word.as_str(),
                "the" | "and" | "for" | "with" | "this" | "that" | "what" | "you" | "our" | "are"
            )
        })
        .filter(|word| seen.insert(word.clone()))
        .take(24)
        .collect();
    Ok(serde_json::to_string(&words)?)
}

fn validate_text(title: &str, body: &str) -> Result<()> {
    ensure!(
        !title.is_empty() && title.len() <= MAX_TITLE && !title.contains(['\r', '\n']),
        "Supply a one-line title of 1 to {MAX_TITLE} bytes"
    );
    ensure!(
        !body.is_empty() && body.len() <= MAX_BODY,
        "Supply a body of 1 to {MAX_BODY} bytes"
    );
    Ok(())
}

fn parent_id(id: i64) -> Option<i64> {
    (id != 0).then_some(id)
}

fn validate_parent(
    conn: &Connection,
    scope: &str,
    parent: Option<i64>,
    excluded: &[i64],
) -> Result<()> {
    let mut next = parent;
    while let Some(id) = next {
        ensure!(
            !excluded.contains(&id),
            "This parent would create a cycle or be archived"
        );
        let parent = active_item(conn, id)?;
        ensure!(
            parent.scope == scope,
            "Parent must be in the same memory scope"
        );
        next = parent.parent_id;
    }
    Ok(())
}

fn insert(conn: &Connection, draft: Draft) -> Result<Item> {
    let title = draft.title.trim();
    let body = draft.body.trim();
    let parent = draft.parent_id.and_then(parent_id);
    validate_text(title, body)?;
    validate_parent(conn, &draft.scope, parent, &[])?;
    conn.execute(
        "INSERT INTO memory_items(scope, parent_id, title, body, worker_shared) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![draft.scope, parent, title, body, draft.worker_shared],
    )?;
    item(conn, conn.last_insert_rowid())
}

fn item(conn: &Connection, id: i64) -> Result<Item> {
    conn.query_row(
        "SELECT id, scope, parent_id, title, body, worker_shared, created_at, updated_at, archived_at, replaced_by
         FROM memory_items WHERE id = ?1",
        [id],
        |row| Ok(Item {
            id: row.get(0)?, scope: row.get(1)?, parent_id: row.get(2)?, title: row.get(3)?,
            body: row.get(4)?, worker_shared: row.get(5)?, created_at: row.get(6)?, updated_at: row.get(7)?,
            archived_at: row.get(8)?, replaced_by: row.get(9)?,
        }),
    ).optional()?.with_context(|| format!("Unknown memory item {id}"))
}

fn active_item(conn: &Connection, id: i64) -> Result<Item> {
    let item = item(conn, id)?;
    ensure!(item.archived_at.is_none(), "Memory item {id} is archived");
    Ok(item)
}

fn summary(row: &Row<'_>) -> rusqlite::Result<Summary> {
    Ok(Summary {
        id: row.get(0)?,
        scope: row.get(1)?,
        parent_id: row.get(2)?,
        title: row.get(3)?,
        worker_shared: row.get(4)?,
        has_children: row.get(5)?,
        archived: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn draft(
        scope: &str,
        title: &str,
        body: &str,
        parent_id: Option<i64>,
        worker_shared: bool,
    ) -> Draft {
        Draft {
            scope: scope.into(),
            title: title.into(),
            body: body.into(),
            parent_id,
            worker_shared,
        }
    }

    #[test]
    fn index_is_bounded_and_condensation_preserves_originals() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("conversations.sqlite3");
        let scopes = ["global".to_owned(), "workspace:alpha".to_owned()];
        let db = Store::open(&path)?;
        let a = db.memory_save(draft("global", "Printing notes", "Original A", None, false))?;
        let b = db.memory_save(draft(
            "global",
            "Printing options",
            "Original B",
            None,
            false,
        ))?;
        let detail = db.memory_save(draft(
            "global",
            "Margins",
            "Twenty millimetres",
            Some(a.id),
            false,
        ))?;

        assert!(
            db.memory_update(Edit {
                id: a.id,
                parent_id: Some(detail.id),
                title: None,
                body: None,
                worker_shared: None,
            })
            .is_err()
        );
        assert!(
            db.memory_condense(
                vec![a.id, b.id],
                draft(
                    "global",
                    "Printing",
                    "Invalid parent",
                    Some(detail.id),
                    false,
                )
            )
            .is_err()
        );
        assert!(db.memory_read(a.id)?.archived_at.is_none());

        for n in 0..85 {
            let title = format!("{n} {}", "界".repeat(48));
            db.memory_save(draft(
                "workspace:alpha",
                &title,
                "Synthetic item",
                None,
                false,
            ))?;
        }
        let index = db.memory_index(&scopes, "Printing")?;
        assert!(index.more_roots && index.tidy_suggested);
        assert!(index.items.iter().all(|entry| entry.parent_id.is_none()));
        assert!(
            index
                .items
                .iter()
                .any(|entry| entry.id == a.id && entry.has_children)
        );
        assert!(serde_json::to_vec(&index)?.len() <= INDEX_BYTES);
        assert!(
            !db.memory_index(&["workspace:beta".into()], "Printing")?
                .tidy_suggested
        );

        let merged = db.memory_condense(
            vec![a.id, b.id],
            draft("global", "Printing", "Combined summary", None, false),
        )?;
        assert_eq!(db.memory_read(detail.id)?.parent_id, Some(merged.id));
        assert_eq!(db.memory_read(a.id)?.body, "Original A");
        assert_eq!(db.memory_read(b.id)?.replaced_by, Some(merged.id));
        assert!(
            !db.memory_index(&scopes, "Printing")?
                .items
                .iter()
                .any(|entry| entry.id == a.id || entry.id == b.id)
        );
        let archived = db.memory_list(List {
            archived: true,
            ..Default::default()
        })?;
        assert_eq!(
            archived.items.iter().map(|row| row.id).collect::<Vec<_>>(),
            [a.id, b.id]
        );

        drop(db);
        let db = Store::open(&path)?;
        assert_eq!(db.memory_restore(a.id, None)?.body, "Original A");
        assert!(db.memory_read(a.id)?.archived_at.is_none());
        let branch = db.memory_list(List {
            parent_id: Some(merged.id),
            ..Default::default()
        })?;
        assert_eq!(branch.items[0].id, detail.id);
        db.memory_delete(merged.id)?;
        assert!(db.memory_read(merged.id).is_err());
        assert_eq!(db.memory_read(detail.id)?.parent_id, None);
        assert_eq!(db.memory_read(b.id)?.body, "Original B");
        Ok(())
    }

    #[test]
    fn worker_recall_is_relevant_shared_active_and_in_scope() -> Result<()> {
        let db = Store::open(Path::new(":memory:"))?;
        let archived =
            db.memory_save(draft("global", "printing archived", "Retained", None, true))?;
        db.memory_condense(
            vec![archived.id],
            draft("global", "Paper stock", "Newest", None, true),
        )?;
        db.memory_save(draft("global", "printing global", "Shared", None, true))?;
        db.memory_save(draft(
            "workspace:alpha",
            "printing project",
            "Shared",
            None,
            true,
        ))?;
        db.memory_save(draft(
            "workspace:alpha",
            "printing private",
            "Private",
            None,
            false,
        ))?;
        db.memory_save(draft(
            "workspace:beta",
            "printing elsewhere",
            "Shared elsewhere",
            None,
            true,
        ))?;
        let references = db.memory_for_worker("workspace:alpha", "Check printing")?;
        let titles: HashSet<_> = references
            .iter()
            .map(|entry| entry.title.as_str())
            .collect();
        assert_eq!(
            titles,
            HashSet::from(["printing global", "printing project"])
        );
        Ok(())
    }
}
