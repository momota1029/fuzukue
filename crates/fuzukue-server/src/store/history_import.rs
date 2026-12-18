//! Offline projection for a stopped Windows dogfood instance. No service configuration.
use super::{attachments, PendingWork, Store, SCHEMA_VERSION};
use anyhow::{ensure, Context, Result};
use fuzukue_server_protocol::{Attachment, EventBody as E, MAX_ATTACHMENT_SIZE};
use rusqlite::{params, params_from_iter, types::Value, Connection, OpenFlags};
use serde_json::{Map, Value as JsonValue};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::Path;

const DATABASE: &str = "conversations.sqlite3";
const WAL: &str = "conversations.sqlite3-wal";
const FONTS: &str = "fonts.json";

fn regular(path: &Path) -> Result<u64> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && meta.nlink() == 1);
    Ok(meta.len())
}

fn directory(path: &Path) -> Result<()> {
    ensure!(path.is_absolute() && path.canonicalize()? == path && path.is_dir());
    Ok(())
}

fn digest(path: &Path) -> Result<[u8; 32]> {
    regular(path)?;
    let mut hash = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hash)?;
    Ok(hash.finalize().into())
}

fn copy_checked(from: &Path, to: &Path, size: u64) -> Result<()> {
    ensure!(regular(from)? == size);
    let mut output = File::create_new(to)?;
    ensure!(io::copy(&mut File::open(from)?, &mut output)? == size);
    output.sync_all()?;
    ensure!(digest(from)? == digest(to)?);
    Ok(())
}

// Compare ordinary tables against the fresh destination, independent of column
// order and index layout. Never run Store::open or migrations on the source.
fn columns(db: &Connection) -> Result<Vec<(String, String)>> {
    let mut query = db.prepare(
        r#"SELECT t.name, json_array(c.name,c.type,c."notnull",c.pk,c.hidden,t.type,t.wr)
           FROM pragma_table_list AS t
           CROSS JOIN pragma_table_xinfo(t.name,'main') AS c
           WHERE t.schema='main' AND t.name NOT GLOB 'sqlite_*'
           ORDER BY t.name,c.name"#,
    )?;
    let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn source_schema(
    src: &Connection,
    mut expected: Vec<(String, String)>,
    source_v23: bool,
) -> Result<(u32, u32)> {
    let marker: u32 = src
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .context("source schema")?;
    // Both versions can reopen with marker 14. Never infer v23 just because
    // github_intake is missing from what could be a damaged v24 database.
    ensure!(SCHEMA_VERSION == 24, "source schema");
    let schema = match (marker, source_v23) {
        (23, _) | (14, true) => 23,
        (24 | 14, false) => 24,
        _ => anyhow::bail!("source schema"),
    };
    if schema == 23 {
        // v23 already had issue links, inbox and posted comments.
        expected.retain(|(name, _)| name != "github_intake");
    }
    let actual = columns(src).context("source schema")?;
    // The additive per-desk state is absent from older snapshots and is
    // never imported. Still validate its columns when present.
    if !actual.iter().any(|(table, _)| table == "desk_compactions") {
        expected.retain(|(table, _)| table != "desk_compactions");
    }
    // A transcript import excludes live turns, private questions and their
    // links. Accept the complete additive schema or a pre-desk snapshot.
    let research = ["research_questions", "research_handoffs", "research_events"];
    if !actual.iter().any(|(table, _)| research.contains(&table.as_str())) {
        expected.retain(|(table, _)| !research.contains(&table.as_str()));
    }
    let overview = ["research_overview", "research_generation"];
    if !actual.iter().any(|(table, _)| overview.contains(&table.as_str())) {
        expected.retain(|(table, _)| !overview.contains(&table.as_str()));
    }
    if actual != expected {
        fn tables(rows: &[(String, String)]) -> HashSet<&str> {
            rows.iter().map(|(name, _)| name.as_str()).collect()
        }
        ensure!(tables(&actual) == tables(&expected), "source tables");
        anyhow::bail!("source columns");
    }
    Ok((schema, marker))
}

fn check(db: &Connection) -> Result<()> {
    ensure!(db.query_row("PRAGMA application_id", [], |r| r.get::<_, u32>(0))? == 0x5445424b);
    ensure!(db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? == "ok");
    ensure!(db
        .prepare("PRAGMA foreign_key_check")?
        .query([])?
        .next()?
        .is_none());
    Ok(())
}

// Do not open even a read-only SQLite handle on DrvFS. SQLite can create or
// update -shm there. Rebuild it beside private copies of the frozen pair.
fn snapshot(home: &Path, scratch: &Path) -> Result<(Connection, bool)> {
    directory(home)?;
    ensure!(!home.join("conversations.sqlite3-journal").try_exists()?);
    ensure!(!home.join(WAL).is_symlink());
    let wal = home.join(WAL).try_exists()?;
    for name in [DATABASE, WAL] {
        if name == WAL && !wal {
            continue;
        }
        let from = home.join(name);
        copy_checked(&from, &scratch.join(name), regular(&from)?)?;
    }
    // SQLite may silently ignore an incomplete WAL. Require whole frames
    // before letting SQLite validate salts and checksums and select commits.
    if wal && regular(&scratch.join(WAL))? != 0 {
        let mut header = [0; 12];
        File::open(scratch.join(WAL))?.read_exact(&mut header)?;
        let word = |i| u32::from_be_bytes(header[i..i + 4].try_into().unwrap());
        ensure!(matches!(word(0), 0x377f0682 | 0x377f0683) && word(4) == 3007000);
        let page = u64::from(word(8));
        ensure!(page.is_power_of_two() && (512..=65536).contains(&page));
        let size = regular(&scratch.join(WAL))?;
        ensure!(size >= 32 && (size - 32) % (24 + page) == 0);
    }
    ensure!(wal == home.join(WAL).try_exists()?);
    ensure!(digest(&home.join(DATABASE))? == digest(&scratch.join(DATABASE))?);
    let db = Connection::open_with_flags(scratch.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN")?;
    Ok((db, wal))
}

fn unchanged(home: &Path, scratch: &Path, wal: bool) -> Result<()> {
    ensure!(!home.join("conversations.sqlite3-journal").try_exists()?);
    for name in [DATABASE, WAL] {
        let old = scratch.join(name);
        let source = home.join(name);
        // SQLite may have created an empty WAL in scratch even for a
        // checkpointed source. Compare against the original file set.
        if name == WAL && !wal {
            ensure!(!source.try_exists()?);
        } else {
            ensure!(digest(&old)? == digest(&source)?);
        }
    }
    Ok(())
}

fn read_preference(path: &Path, limit: u64) -> Result<Option<JsonValue>> {
    ensure!(!path.is_symlink());
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(regular(path)? <= limit);
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit);
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn write_preference(profile: &Path, name: &str, value: Option<JsonValue>) -> Result<()> {
    if let Some(value) = &value {
        serde_json::to_writer(File::create_new(profile.join(name))?, value)?;
    }
    println!("{name}={}", value.is_some());
    Ok(())
}

fn safe_font_family(name: &str) -> bool {
    name.len() <= 256
        && !matches!(name.trim(), "" | "." | "..")
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
}

fn select_fonts(value: JsonValue) -> Result<Option<JsonValue>> {
    // Fixed allowlist for the client's FontChoice and Preferences in font_preferences.rs.
    const SIZES: [u8; 7] = [12, 14, 16, 18, 20, 22, 24];
    let fonts = value.as_object().context("font preferences object")?;
    let mut selected = Map::new();
    for target in ["ui", "editing"] {
        let Some(choice) = fonts.get(target) else {
            continue;
        };
        let choice = choice.as_object().context("font choice object")?;
        let mut fields = Map::new();
        if let Some(family) = choice.get("family") {
            if family.is_null() || safe_font_family(family.as_str().context("font family")?) {
                fields.insert("family".into(), family.clone());
            }
        }
        if let Some(size) = choice.get("size") {
            let pixels: Option<u8> = serde_json::from_value(size.clone()).context("font size")?;
            if pixels.is_none_or(|n| SIZES.contains(&n)) {
                fields.insert("size".into(), size.clone());
            }
        }
        if !fields.is_empty() {
            selected.insert(target.into(), JsonValue::Object(fields));
        }
    }
    Ok((!selected.is_empty()).then_some(JsonValue::Object(selected)))
}

fn preferences(client: &Path, profile: &Path) -> Result<()> {
    fs::create_dir(profile)?;
    ensure!(!client.is_symlink());
    if client.try_exists()? {
        directory(client)?;
    }
    for name in ["appearance.json", "right-pane-width.json"] {
        let value = read_preference(&client.join(name), 1024)?;
        if let Some(value) = &value {
            match name {
                "appearance.json" => ensure!(matches!(value.as_str(), Some("light" | "dark"))),
                _ => ensure!(value.as_f64().is_some_and(|n| (220.0..=620.0).contains(&n))),
            }
        }
        write_preference(profile, name, value)?;
    }
    let fonts = match read_preference(&client.join(FONTS), 4096)? {
        Some(value) => select_fonts(value)?,
        None => None,
    };
    write_preference(profile, FONTS, fonts)?;
    Ok(())
}

fn transfer(src: &Connection, dst: &Connection, select: &str, insert: &str) -> Result<usize> {
    let mut query = src.prepare(select)?;
    let mut writer = dst.prepare(insert)?;
    let mut count = 0;
    let width = query.column_count();
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let values = (0..width)
            .map(|i| row.get::<_, Value>(i))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        count += writer.execute(params_from_iter(values))?;
    }
    Ok(count)
}

fn records(src: &Connection, dst: &Connection, workspace: Option<&str>) -> Result<()> {
    dst.execute_batch("PRAGMA defer_foreign_keys=ON")?;
    transfer(
        src,
        dst,
        "SELECT rowid,id,title FROM threads ORDER BY rowid",
        "INSERT INTO threads(rowid,id,title,title_attempted) VALUES(?,?,?,1)",
    )?;
    transfer(
        src,
        dst,
        "SELECT thread_id FROM thread_archives",
        "INSERT INTO thread_archives(thread_id) VALUES(?)",
    )?;
    // Match todo_list's derived doing state, even when a job reopened a done item.
    transfer(src, dst, "SELECT id,thread_id,text,
        CASE WHEN state='done' AND NOT EXISTS (
            SELECT 1 FROM todo_worker_jobs link JOIN worker_jobs job ON job.id=link.job_id
            WHERE link.todo_id=t.id AND job.outcome IS NULL AND NOT job.cancelled)
        THEN 'done' ELSE 'todo' END,evidence,spec FROM thread_todos t",
        "INSERT INTO thread_todos(id,thread_id,text,state,evidence,spec,waiting) VALUES(?,?,?,?,?,?,0)")?;
    transfer(src, dst, "SELECT id,scope,parent_id,title,body,worker_shared,created_at,updated_at,archived_at,replaced_by
        FROM memory_items", "INSERT INTO memory_items(id,scope,parent_id,title,body,worker_shared,created_at,updated_at,archived_at,replaced_by)
        VALUES(?,?,?,?,?,?,?,?,?,?)")?;
    ensure!(
        count(
            dst,
            "memory_items WHERE (scope!='global' AND scope NOT GLOB 'workspace:?*')
                        OR worker_shared NOT IN (0,1)"
        )? == 0
    );
    ensure!(
        count(
            dst,
            "memory_items child JOIN memory_items parent
                        ON parent.id IN (child.parent_id,child.replaced_by)
                        WHERE child.scope!=parent.scope"
        )? == 0
    );
    if let Some(name) = workspace {
        ensure!(!name.is_empty());
        let old = format!("workspace:{name}");
        if name != "developer" {
            ensure!(count(dst, "memory_items WHERE scope='workspace:developer'")? == 0);
        }
        ensure!(
            dst.execute(
                "UPDATE memory_items SET scope='workspace:developer' WHERE scope=?",
                [old]
            )? > 0
        );
    }
    Ok(())
}

struct History<'a> {
    src: &'a Connection,
    dst: &'a Connection,
    from: &'a Path,
    to: &'a Path,
    files: HashSet<String>,
}

impl History<'_> {
    fn attachment(&mut self, thread: &str, file: &Attachment) -> Result<()> {
        ensure!(
            file.thread_id == thread
                && file.id.len() == 32
                && file
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        ensure!(
            file.size <= MAX_ATTACHMENT_SIZE
                && (1..=1024).contains(&file.name.len())
                && (1..=127).contains(&file.media_type.len())
                && file.media_type.bytes().all(|c| c.is_ascii_graphic())
                && !file.name.contains(['/', '\\', '\0', ':'])
                && !matches!(file.name.as_str(), "." | "..")
        );
        ensure!(attachments::get(self.src, thread, &file.id, false)?.as_ref() == Some(file));
        if !self.files.insert(file.id.clone()) {
            return Ok(());
        }
        directory(&self.from.join("attachments"))?;
        copy_checked(
            &crate::attachments::path(self.from, file),
            &crate::attachments::path(self.to, file),
            file.size,
        )?;
        self.dst.execute(
            "INSERT INTO attachments(id,thread_id,name,media_type,size,uploaded_at,in_inbox,sent)
            VALUES(?,?,?,?,?,?,0,1)",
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
    }

    fn events(&mut self) -> Result<()> {
        fs::create_dir(self.to.join("attachments"))?;
        let mut query = self
            .src
            .prepare("SELECT thread_id,cursor,body FROM events ORDER BY thread_id,cursor")?;
        let mut rows = query.query([])?;
        let mut insert = self
            .dst
            .prepare("INSERT INTO events(thread_id,cursor,body) VALUES(?,?,?)")?;
        let mut skipped = 0;
        while let Some(row) = rows.next()? {
            let thread: String = row.get(0)?;
            let cursor: i64 = row.get(1)?;
            ensure!(cursor > 0);
            let body: E = serde_json::from_str(&row.get::<_, String>(2)?)?;
            let safe = match body {
                E::UserMessage {
                    ref attachments, ..
                } => {
                    for file in attachments {
                        self.attachment(&thread, file)?;
                    }
                    body
                }
                E::ReplyDelta { text, .. } => E::ReplyDelta {
                    text,
                    document_edit: None,
                },
                E::Question { text, .. } => note("質問", text),
                E::Answered { text, .. } => note("回答", text),
                E::TurnFinished { ref outcome }
                    if matches!(outcome.as_str(), "completed" | "cancelled" | "failed") =>
                {
                    body
                }
                _ => {
                    // Match service::compatible_event. Subscribers expect contiguous cursors.
                    skipped += 1;
                    E::Progress {
                        text: String::new(),
                        worker_report: None,
                    }
                }
            };
            insert.execute(params![thread, cursor, serde_json::to_string(&safe)?])?;
        }
        // Transcript::apply sets active on UserMessage even without a turns row.
        // Reserve the original high-water mark and close any interrupted transcript.
        let closed = self.dst.execute(
            "INSERT INTO events(thread_id,cursor,body)
             SELECT thread_id,max(cursor)+1,'{\"type\":\"turn_finished\",\"outcome\":\"cancelled\"}'
             FROM events GROUP BY thread_id
             HAVING max(cursor) FILTER (WHERE json_extract(body,'$.type')='user_message')
                > coalesce(max(cursor) FILTER (WHERE json_extract(body,'$.type')='turn_finished'),0)", [])?;
        println!("excluded_events={skipped} interrupted_closed={closed}");
        Ok(())
    }
}

fn note(label: &str, text: String) -> E {
    E::ReplyDelta {
        text: format!("\n【{label}】{text}\n"),
        document_edit: None,
    }
}

fn count(db: &Connection, table: &str) -> Result<i64> {
    Ok(db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?)
}

fn inventory(src: &Connection, schema: u32) -> Result<()> {
    let subscriptions = if schema == 23 {
        0
    } else {
        count(src, "github_intake")?
    };
    println!("source_subscriptions={subscriptions}");
    for (label, table) in [
        ("threads", "threads"),
        ("archived", "thread_archives"),
        ("events", "events"),
        ("attachments", "attachments"),
        ("memory", "memory_items"),
        ("shared", "memory_items WHERE worker_shared"),
        ("global", "memory_items WHERE scope='global'"),
        (
            "archived_memory",
            "memory_items WHERE archived_at IS NOT NULL",
        ),
        ("drafts", "worker_job_drafts"),
        ("unfinished_jobs", "worker_jobs WHERE outcome IS NULL"),
        ("pending_turn_prompts", "turns WHERE pending IS NOT NULL"),
        ("todos", "thread_todos"),
        ("unfinished", "turns WHERE finished=0"),
        ("jobs", "worker_jobs"),
        (
            "retries",
            "worker_jobs WHERE json_extract(remote,'$.integration_retry')=1",
        ),
        ("prompts", "worker_prompts WHERE NOT closed"),
        ("external_pending", "external_events WHERE delivered=0"),
        ("schedules", "schedules"),
        ("sessions", "desk_conversations"),
    ] {
        println!("source_{label}={}", count(src, table)?);
    }
    Ok(())
}

fn verify(store: &Store) -> Result<()> {
    let empty = HashSet::new();
    ensure!(store.pending_work(&empty, &empty)? == PendingWork::default());
    ensure!(store.active_workers()?.is_empty() && store.active_turns()?.is_empty());
    store.read(|db| {
        check(db)?;
        ensure!(db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))? == 24);
        ensure!(!db.query_row(
            "SELECT EXISTS(SELECT 1 FROM events GROUP BY thread_id
            HAVING min(cursor)!=1 OR max(cursor)!=count(*))",
            [],
            |r| r.get::<_, bool>(0)
        )?);
        for table in [
            "turns",
            "research_questions",
            "research_overview",
            "research_handoffs",
            "research_events",
            "worker_jobs",
            "worker_prompts",
            "worker_messages",
            "worker_job_drafts",
            "todo_worker_jobs",
            "schedules",
            "external_events",
            "github_intake",
            "github_inbox",
            "github_posted_comments",
            "desk_conversations",
            "unopened_chat_documents",
            "github_issue_links",
            "document_renames",
            "documents",
            "editor_tabs",
            "running_work_cursors",
            "reference_folders",
            "thread_todos WHERE waiting OR state='doing'",
        ] {
            ensure!(count(db, table)? == 0);
        }
        for (label, table) in [
            ("threads", "threads"),
            ("events", "events"),
            ("attachments", "attachments"),
            ("memory", "memory_items"),
            (
                "unmapped",
                "memory_items WHERE scope NOT IN ('global','workspace:developer')",
            ),
            ("open", "thread_todos WHERE state='todo'"),
            ("done", "thread_todos WHERE state='done'"),
        ] {
            println!("selected_{label}={}", count(db, table)?);
        }
        let bytes: i64 =
            db.query_row("SELECT coalesce(sum(size),0) FROM attachments", [], |r| {
                r.get(0)
            })?;
        println!("verified_attachment_bytes={bytes} pending_work=0");
        Ok(())
    })
}

pub fn import_history(
    root: &Path,
    stage: &Path,
    publish: bool,
    workspace: Option<&str>,
    source_v23: bool,
) -> Result<()> {
    let parent = stage.parent().context("stage parent")?;
    directory(root).context("source directory")?;
    directory(parent).context("stage parent")?;
    ensure!(
        !parent.starts_with(root) && !stage.try_exists().context("stage")?,
        "unsafe or existing stage"
    );
    let scratch = tempfile::Builder::new()
        .prefix(".history-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
        .context("scratch")?;
    let from = root.join("server");
    let raw = tempfile::tempdir_in(scratch.path()).context("snapshot directory")?;
    let (src, wal) = snapshot(&from, raw.path()).context("offline snapshot")?;
    check(&src).context("source identity or integrity")?;
    let data = scratch.path().join("data");
    let to = data.join("server");
    fs::create_dir_all(&to).context("server stage")?;
    let path = to.join(DATABASE);
    let store = Store::open(&path).context("fresh schema")?;
    let expected = store.read(columns).context("fresh schema")?;
    let (schema, marker) = source_schema(&src, expected, source_v23)?;
    let database_bytes = regular(&from.join(DATABASE)).context("offline snapshot")?;
    let wal_bytes = if wal {
        regular(&from.join(WAL)).context("offline snapshot")?
    } else {
        0
    };
    println!("schema={schema} marker={marker} wal={wal} database_bytes={database_bytes} wal_bytes={wal_bytes}");
    inventory(&src, schema).context("inventory")?;
    preferences(&root.join("client-state"), &data.join("profile"))
        .context("display preferences")?;
    let mut phase = "records or workspace mapping";
    let copied = store.write(|tx| {
        records(&src, tx, workspace)?;
        phase = "events or referenced attachment";
        History {
            src: &src,
            dst: tx,
            from: &from,
            to: &to,
            files: HashSet::new(),
        }
        .events()
    });
    copied.context(phase)?;
    verify(&store).context("destination validation")?;
    drop(store);
    drop(src);
    // Check the frozen input again before making the selection visible.
    unchanged(&from, raw.path(), wal).context("source changed")?;
    raw.close().context("snapshot cleanup")?;
    if publish {
        fs::DirBuilder::new()
            .mode(0o700)
            .create(stage)
            .context("reserve new stage")?;
        if fs::rename(data, stage.join("data")).is_err() {
            let _ = fs::remove_dir(stage);
            anyhow::bail!("publish stage");
        }
    }
    scratch.close().context("scratch cleanup")?;
    println!("staged={publish}");
    Ok(())
}

#[cfg(test)]
#[path = "history_import_tests.rs"]
mod tests;
