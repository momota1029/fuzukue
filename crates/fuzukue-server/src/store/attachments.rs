use super::{params, Connection, OptionalExtension, Result, Store};
use fuzukue_server_protocol::Attachment;

pub(crate) enum AttachmentRemoval {
    Queued,
    Unlinked,
    Delete(Attachment),
}

const FIELDS: &str = "id, thread_id, name, media_type, size, uploaded_at";

fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Attachment> {
    Ok(Attachment {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        name: row.get(2)?,
        media_type: row.get(3)?,
        size: row.get::<_, i64>(4)? as u64,
        uploaded_at: row.get::<_, i64>(5)? as u64,
    })
}

pub(super) fn get(
    conn: &Connection,
    thread: &str,
    id: &str,
    inbox_only: bool,
) -> Result<Option<Attachment>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {FIELDS} FROM attachments
                  WHERE thread_id = ?1 AND id = ?2 AND (in_inbox OR NOT ?3)"
            ),
            params![thread, id, inbox_only],
            row,
        )
        .optional()?)
}

impl Store {
    pub fn new_attachment_id(&self) -> Result<String> {
        self.read(|conn| {
            Ok(conn.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))?)
        })
    }

    pub fn insert_attachment(&self, file: &Attachment) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO attachments (id, thread_id, name, media_type, size, uploaded_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    file.id,
                    file.thread_id,
                    file.name,
                    file.media_type,
                    i64::try_from(file.size)?,
                    i64::try_from(file.uploaded_at)?
                ],
            )?;
            Ok(())
        })
    }

    pub fn inbox(&self, thread: &str) -> Result<Vec<Attachment>> {
        self.read(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {FIELDS} FROM attachments
                          WHERE thread_id = ?1 AND in_inbox ORDER BY rowid DESC"
            ))?;
            let rows = stmt.query_map([thread], row)?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub fn attachment(&self, thread: &str, id: &str) -> Result<Option<Attachment>> {
        self.read(|conn| get(conn, thread, id, false))
    }

    /// A pending message still needs the payload. Keep it in the inbox so
    /// that cancelling the message cannot leave an unreferenced file behind.
    pub(crate) fn remove_attachment(&self, thread: &str, id: &str) -> Result<AttachmentRemoval> {
        self.write(|tx| {
            let Some(file) = get(tx, thread, id, true)? else {
                return Ok(AttachmentRemoval::Unlinked);
            };
            if let Some((turn, _, _)) = super::active(tx, thread)? {
                let queue = super::followups::load(tx, thread, turn)?;
                if queue.items.iter().flat_map(|entry| &entry.attachments).any(|file| file.id == id)
                    || tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM chat_followups q, json_each(q.attachments) file
                         WHERE q.thread_id = ?1 AND json_extract(file.value, '$.id') = ?2)",
                        params![thread, id], |row| row.get::<_, bool>(0),
                    )?
                {
                    return Ok(AttachmentRemoval::Queued);
                }
            }
            if tx.execute("DELETE FROM attachments WHERE id = ?1 AND NOT sent", [id])? > 0 {
                return Ok(AttachmentRemoval::Delete(file));
            }
            tx.execute("UPDATE attachments SET in_inbox = 0 WHERE id = ?1", [id])?;
            Ok(AttachmentRemoval::Unlinked)
        })
    }
}
