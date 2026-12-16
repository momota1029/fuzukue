//! Opt-in maintenance for verified work done outside the Dev server.
//! Only the process entry point is exported. Never expose this through the wire protocol.
use super::{set_state, validate_state};
use crate::store::SCHEMA_VERSION;
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
    process::ExitCode,
    time::Duration,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    thread_id: String,
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: i64,
    text: String,
    spec: String,
    evidence: String,
    // Only when the user has explicitly resolved a previous hold. This
    // expects a held row, it never grants permission to ignore state changes.
    #[serde(default)]
    resolved_waiting: bool,
}

pub fn dev_todo_complete() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    let (Some(mode @ ("--apply" | "--dry-run")), Some(path), None) = (
        mode.as_deref().and_then(|s| s.to_str()),
        args.next(),
        args.next(),
    ) else {
        eprintln!("Usage: dev-todo-complete (--dry-run|--apply) /absolute/path/.fuzukue-dev/server/conversations.sqlite3 < batch.json");
        return ExitCode::from(2);
    };
    match complete(Path::new(&path), std::io::stdin().lock(), mode == "--apply") {
        Ok(count) => {
            println!("mode={} count={count}", &mode[2..]);
            ExitCode::SUCCESS
        }
        Err(error) => {
            // Only the static outer phase is safe. Inner causes may contain user data.
            eprintln!("Completion refused ({error})");
            ExitCode::FAILURE
        }
    }
}

fn regular(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(meta.is_file() && meta.nlink() == 1, "invalid file");
    Ok(())
}

fn offline(path: &Path) -> Result<(File, File)> {
    let home = path.parent().context("missing server home")?;
    let root = home.parent().context("missing Dev profile")?;
    ensure!(
        root.ends_with(".fuzukue-dev")
            && path == root.join("server/conversations.sqlite3")
            && path.is_absolute()
            && path.canonicalize()? == path,
        "invalid Dev path"
    );
    regular(path)?;
    let lock = root.join("lock");
    regular(&lock)?;
    let profile = File::open(lock)?;
    profile.try_lock()?;
    // Fail closed even on a crashed Mac supervisor whose children may still run.
    ensure!(
        root.join("mac-run")
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        "session marker"
    );
    regular(&home.join("server-instance.lock"))?;
    let server = fuzukue_server_protocol::resident::server_lease(home)?;
    Ok((profile, server))
}

fn complete(path: &Path, input: impl Read, apply: bool) -> Result<usize> {
    // Parse before taking either lease so a slow pipe cannot block Dev startup.
    let batch: Batch = serde_json::from_reader(input).context("invalid input")?;
    ensure!(
        !batch.thread_id.trim().is_empty() && !batch.items.is_empty(),
        "empty batch"
    );
    let mut ids = HashSet::new();
    for item in &batch.items {
        ensure!(
            item.id > 0 && ids.insert(item.id),
            "invalid or duplicate ID"
        );
        validate_state("done", Some(&item.evidence)).context("invalid evidence")?;
    }
    let _leases = offline(path).context("expected an existing stopped Dev profile")?;
    // Store::open would create or migrate databases. Maintenance must never do either.
    let (flags, behavior) = if apply {
        (
            OpenFlags::SQLITE_OPEN_READ_WRITE,
            TransactionBehavior::Exclusive,
        )
    } else {
        (
            OpenFlags::SQLITE_OPEN_READ_ONLY,
            TransactionBehavior::Deferred,
        )
    };
    let mut conn = Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW)
        .context("cannot open database")?;
    conn.busy_timeout(Duration::ZERO).context("database busy")?;
    conn.pragma_update(None, "foreign_keys", true)
        .context("database configuration")?;
    let tx = conn
        .transaction_with_behavior(behavior)
        .context("database busy")?;
    let app: u32 = tx
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .context("database identity")?;
    let version: u32 = tx
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .context("database version")?;
    ensure!(
        app == 0x5445_424b && version == SCHEMA_VERSION,
        "expected current conversation schema"
    );
    let busy: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE finished = 0)
          OR EXISTS(SELECT 1 FROM worker_jobs WHERE outcome IS NULL OR json_extract(remote, '$.integration_retry') = 1)
          OR EXISTS(SELECT 1 FROM desk_compactions WHERE state = 'running')",
        [], |r| r.get(0),
    ).context("work status")?;
    ensure!(!busy, "unfinished work");
    {
        let mut matches = tx
            .prepare(
                "SELECT EXISTS(SELECT 1 FROM thread_todos WHERE thread_id = ?1 AND id = ?2
               AND text = ?3 AND spec = ?4 AND state = 'todo' AND waiting = ?5)",
            )
            .context("TODO schema")?;
        for item in &batch.items {
            let ready: bool = matches
                .query_row(
                    params![
                        batch.thread_id,
                        item.id,
                        item.text,
                        item.spec,
                        item.resolved_waiting
                    ],
                    |r| r.get(0),
                )
                .context("TODO lookup")?;
            ensure!(ready, "missing, changed, waiting or closed TODO");
        }
    }
    if apply {
        for item in &batch.items {
            if item.resolved_waiting {
                ensure!(tx.execute(
                    "UPDATE thread_todos SET waiting=0 WHERE thread_id=?1 AND id=?2 AND waiting=1",
                    params![batch.thread_id, item.id],
                ).context("resolve hold")? == 1, "hold changed");
            }
            set_state(&tx, &batch.thread_id, item.id, "done", Some(&item.evidence))
                .context("TODO update")?;
        }
        tx.commit().context("commit")?;
    }
    Ok(batch.items.len())
}

#[cfg(test)]
mod tests;
