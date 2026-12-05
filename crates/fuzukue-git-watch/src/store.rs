use crate::watch::{Config, State};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::path::Path;

pub(crate) struct Store(Connection);

pub(crate) struct Poll {
    pub config: Config,
    pub state: State,
    revision: String,
    due: i64,
}

pub(crate) struct Delivery {
    pub id: i64,
    pub watch: String,
    pub thread: String,
    pub key: String,
    pub text: String,
}

impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        std::fs::create_dir_all(root)?;
        let conn = Connection::open(root.join("watch.sqlite3"))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS watches (
                name TEXT PRIMARY KEY,
                identity TEXT NOT NULL,
                revision TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
                config TEXT NOT NULL,
                state TEXT NOT NULL,
                next_at INTEGER NOT NULL DEFAULT 0,
                last_checked INTEGER,
                last_error TEXT
             );
             CREATE TABLE IF NOT EXISTS outbox (
                id INTEGER PRIMARY KEY,
                watch TEXT NOT NULL REFERENCES watches(name) ON DELETE CASCADE,
                event_key TEXT NOT NULL UNIQUE DEFAULT (lower(hex(randomblob(16)))),
                text TEXT NOT NULL
             );",
        )?;
        Ok(Self(conn))
    }

    pub fn configure(&self, config: &Config) -> Result<()> {
        config.validate()?;
        let changed = self.0.execute(
            "INSERT INTO watches (name, identity, config, state) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(name) DO UPDATE SET config = excluded.config, revision = excluded.revision, next_at = 0
             WHERE watches.identity = excluded.identity",
            params![
                config.name,
                config.identity()?,
                serde_json::to_string(config)?,
                serde_json::to_string(&config.initial_state())?
            ],
        )?;
        ensure!(
            changed == 1,
            "Use a new name to change the watch's source or thread"
        );
        Ok(())
    }

    pub fn pause(&self, name: &str, paused: bool) -> Result<()> {
        let changed = self.0.execute(
            "UPDATE watches SET config = json_set(config, '$.paused', json(?2)),
              revision = lower(hex(randomblob(16))), next_at = 0
             WHERE name = ?1",
            params![name, if paused { "true" } else { "false" }],
        )?;
        ensure!(changed == 1, "Unknown watch");
        Ok(())
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        let changed = self
            .0
            .execute("DELETE FROM watches WHERE name = ?1", [name])?;
        ensure!(changed == 1, "Unknown watch");
        Ok(())
    }

    pub fn status(&self) -> Result<Vec<Value>> {
        let mut stmt = self.0.prepare(
            "SELECT config, state, last_checked, last_error,
                    (SELECT count(*) FROM outbox WHERE watch = watches.name)
             FROM watches ORDER BY name",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (config, state, checked, error, queued) = row?;
            Ok(json!({
                "config": serde_json::from_str::<Value>(&config)?,
                "checkpoint": serde_json::from_str::<Value>(&state)?,
                "last_checked_unix": checked,
                "last_error": error,
                "queued_events": queued
            }))
        })
        .collect()
    }

    pub fn due(&self, now: i64) -> Result<Vec<Poll>> {
        let mut stmt = self.0.prepare(
            "SELECT config, state, next_at, revision FROM watches
             WHERE NOT json_extract(config, '$.paused') AND next_at <= ?1 ORDER BY next_at, name",
        )?;
        let rows = stmt.query_map([now], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (config, state, due, revision) = row?;
            Ok(Poll {
                config: serde_json::from_str(&config)?,
                state: serde_json::from_str(&state)?,
                revision,
                due,
            })
        })
        .collect()
    }

    pub fn save_poll(
        &mut self,
        poll: Poll,
        now: i64,
        result: Result<(State, Vec<String>)>,
    ) -> Result<()> {
        let (state, events, error) = match result {
            Ok((state, events)) => (Some(serde_json::to_string(&state)?), events, None),
            Err(error) => (None, Vec::new(), Some(format!("{error:#}"))),
        };
        // A reconfiguration during a fetch invalidates that fetch. The cursor
        // advances in the same transaction as the durable delivery record.
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE watches SET state = coalesce(?4, state), next_at = ?5, last_checked = ?6, last_error = ?7
             WHERE name = ?1 AND revision = ?2 AND next_at = ?3",
            params![
                poll.config.name, poll.revision, poll.due, state,
                now + i64::from(poll.config.interval_seconds), now, error
            ],
        )?;
        if changed == 1 {
            for event in events {
                tx.execute(
                    "INSERT INTO outbox (watch, text) VALUES (?1, ?2)",
                    params![poll.config.name, event],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn pending(&self) -> Result<Vec<Delivery>> {
        let mut stmt = self.0.prepare(
            "SELECT id, watch, json_extract(config, '$.thread'), event_key, text
             FROM outbox JOIN watches ON watch = name
             WHERE NOT json_extract(config, '$.paused') ORDER BY id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Delivery {
                id: row.get(0)?,
                watch: row.get(1)?,
                thread: row.get(2)?,
                key: row.get(3)?,
                text: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn sendable(&self, delivery: &Delivery) -> Result<bool> {
        Ok(self
            .0
            .query_row(
                "SELECT NOT json_extract(config, '$.paused')
             FROM outbox JOIN watches ON watch = name WHERE id = ?1 AND event_key = ?2",
                params![delivery.id, delivery.key],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn delivered(&self, delivery: &Delivery) -> Result<()> {
        self.0
            .execute(
                "DELETE FROM outbox WHERE id = ?1 AND event_key = ?2",
                params![delivery.id, delivery.key],
            )
            .context("Could not retire the accepted delivery")?;
        Ok(())
    }
}
