//! The diary is an ordinary workspace with a reserved ID and a private root.
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
#[cfg(not(test))]
use std::{sync::Arc, time::Duration};

use anyhow::{ensure, Result};
use fuzukue_proto::{LocalizedMessage, ServerEvent, DIARY_WORKSPACE};
use serde_json::{json, Value};

use crate::Workspace;

#[cfg(test)]
mod tests;

const INACTIVE_MS: i64 = 30 * 24 * 60 * 60 * 1000;
pub(crate) const PRIVACY_TOOL: &str = "diary_make_private";
pub(crate) const GUIDANCE: &str = "\nThis is a personal diary conversation. Keep its content here. When the user discusses sensitive personal matters such as health, family, finances, or judgments about other people, call diary_make_private immediately, before saving any memories. The app tells the user when privacy changes. Save memories only at the user's request. In a private diary thread, memories stay exclusively in that thread. Otherwise a requested memory goes to global memory.";

impl Workspace {
    pub(crate) fn is_diary(&self) -> bool {
        self.id == DIARY_WORKSPACE
    }
}

pub(crate) fn path(home: &Path) -> PathBuf {
    home.join(".fuzukue/diary")
}

pub(crate) fn check_workspace_path(home: &Path, path: &Path) -> Result<()> {
    let root = self::path(home);
    ensure!(!path.starts_with(&root) && !root.starts_with(path), "The diary has a dedicated workspace");
    Ok(())
}

pub(crate) fn private_directory(path: &Path) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => crate::durable::sync_dir(path.parent().expect("private directory parent"))?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    use rustix::fs::{fchmod, fstat, Mode, OFlags};
    let dir = rustix::fs::open(path, OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY, Mode::empty())?;
    if fstat(&dir)?.st_mode & 0o777 != 0o700 {
        fchmod(&dir, Mode::from_raw_mode(0o700))?;
    }
    Ok(())
}

pub(crate) fn prepare(home: &Path) -> Result<PathBuf> {
    private_directory(&home.join(".fuzukue"))?;
    let root = path(home);
    private_directory(&root)?;
    Ok(root)
}

pub(crate) fn privacy_tool() -> Value {
    json!({
        "name": PRIVACY_TOOL,
        "description": "Mark the current diary thread private when the user discusses sensitive personal matters. The app shows a notice in the conversation.",
        "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
    })
}

pub(crate) fn set_private(app: &Workspace, id: &str, private: bool) -> Result<()> {
    ensure!(app.is_diary(), "Privacy applies to diary threads");
    let _privacy = app.diary_privacy.lock().unwrap();
    let changed = app.hub.edit_threads(|store| store.set_private(id, private))?;
    if changed {
        app.memory_confirmations.clear(id);
        let key = if private { "diary-private-enabled" } else { "diary-private-disabled" };
        app.hub.publish(ServerEvent::LocalNotice {
            session: id.into(), item: crate::user_item(),
            text: crate::l10n::cli_text(key).into(),
            localized: Some(LocalizedMessage { key: key.into(), args: Default::default() }),
        });
    }
    Ok(())
}

pub(crate) fn archive_old(app: &Workspace, now: i64) -> Result<()> {
    let cutoff = now.saturating_sub(INACTIVE_MS);
    let candidates = app.hub.read_threads(|store| store.inactive_diary_threads(cutoff));
    let waiting = app.hub.live_approval_threads();
    for id in candidates {
        if !waiting.contains(&id) && !app.hub.thread_running(&id)
            && !app.delegates.has_active_worker_in(&id)
        {
            app.hub.archive_inactive_diary_thread(&id, cutoff)?;
        }
    }
    Ok(())
}

#[cfg(not(test))]
pub(crate) fn start_archive_task(app: &Arc<Workspace>) {
    let weak = Arc::downgrade(app);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3600));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let Some(app) = weak.upgrade() else { break };
            let result = tokio::task::spawn_blocking(move || archive_old(&app, chrono::Utc::now().timestamp_millis())).await;
            if let Err(error) = result.map_err(anyhow::Error::from).and_then(|result| result) {
                tracing::warn!(%error, "could not archive old diary threads");
            }
        }
    });
}
