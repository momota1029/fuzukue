use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{ensure, Result};
use fuzukue_proto::{ApprovalState, ServerEvent, SidebarRow, SidebarRowImport, SidebarRows};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::{App, Workspace};

const FILE: &str = "sidebar-rows.json";
type Pending = BTreeMap<String, BTreeMap<String, i64>>;
pub(crate) type Snapshot = (u64, Arc<BTreeMap<String, SidebarRows>>);

#[derive(Clone, Default, PartialEq, Deserialize, Serialize)]
struct Records {
    // A recorded open decision blocks stale marks from legacy clients.
    threads: BTreeMap<String, Option<ThreadClose>>,
    #[serde(skip)]
    thread_revisions: BTreeMap<String, u64>,
    memos: BTreeMap<String, bool>,
    #[serde(default)]
    memos_reopened: bool,
    materials: BTreeMap<String, bool>,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
struct ThreadClose {
    at: i64,
    pending: BTreeMap<String, i64>,
}

impl Records {
    fn read(dir: &Path) -> Result<Self> {
        match fs::read(dir.join(FILE)) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn write(&self, dir: &Path) -> Result<()> {
        crate::durable::create_dir_all(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        {
            let mut output = io::BufWriter::new(temp.as_file_mut());
            serde_json::to_writer(&mut output, self)?;
            output.flush()?;
        }
        temp.as_file().sync_all()?;
        temp.persist(dir.join(FILE))?;
        if let Err(error) = crate::durable::sync_dir(dir) {
            tracing::warn!(%error, "Could not sync sidebar row state directory");
        }
        Ok(())
    }

    fn visible_state(&self) -> SidebarRows {
        SidebarRows {
            threads: self.threads.iter().filter(|(_, value)| value.is_some()).map(|(key, _)| key.clone()).collect(),
            memos: self.memos.iter().filter(|(_, closed)| **closed).map(|(key, _)| key.clone()).collect(),
            materials: self.materials.clone(),
        }
    }

    fn reopen_for_attention(&mut self, pending: &Pending) {
        for (id, actions) in pending {
            if let Some(close) = self.threads.get_mut(id) {
                if close.as_ref().is_some_and(|close| actions.iter().any(|(key, since)| {
                    *since >= close.at && close.pending.get(key) != Some(since)
                })) {
                    *close = None;
                }
            }
        }
    }
}

pub(crate) struct Store {
    records: Mutex<BTreeMap<String, Records>>,
    changed: watch::Sender<Snapshot>,
}

impl Store {
    pub(crate) fn open<'a>(workspaces: impl IntoIterator<Item = (&'a str, std::path::PathBuf)>) -> Self {
        let records: BTreeMap<_, _> = workspaces.into_iter().filter_map(|(id, dir)| match Records::read(&dir) {
            Ok(records) => Some((id.to_owned(), records)),
            Err(error) => {
                tracing::warn!(%error, workspace = id, "Could not read sidebar row state");
                None
            }
        }).collect();
        let initial = records.iter().filter_map(|(id, records)| {
            let rows = records.visible_state();
            (rows != SidebarRows::default()).then(|| (id.clone(), rows))
        }).collect();
        Self { records: Mutex::new(records), changed: watch::channel((1, Arc::new(initial))).0 }
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Snapshot> {
        self.changed.subscribe()
    }

    fn edit(&self, id: &str, dir: &Path, change: impl FnOnce(&mut Records) -> Result<()>) -> Result<u64> {
        let mut records = self.records.lock().unwrap();
        if !records.contains_key(id) {
            records.insert(id.to_owned(), Records::read(dir)?);
        }
        let current = records.get_mut(id).unwrap();
        let mut next = current.clone();
        change(&mut next)?;
        if next != *current {
            next.write(dir)?;
            let rows = next.visible_state();
            self.changed.send_if_modified(|(revision, snapshot)| {
                if snapshot.get(id).cloned().unwrap_or_default() == rows {
                    return false;
                }
                *revision += 1;
                let previous = snapshot.get(id).map(|previous| &previous.threads);
                let empty = BTreeSet::new();
                for thread in previous.unwrap_or(&empty).symmetric_difference(&rows.threads) {
                    next.thread_revisions.insert(thread.clone(), *revision);
                }
                let workspaces = Arc::make_mut(snapshot);
                if rows == SidebarRows::default() {
                    workspaces.remove(id);
                } else {
                    workspaces.insert(id.to_owned(), rows);
                }
                true
            });
            *current = next;
        }
        Ok(self.changed.borrow().0)
    }

    pub(crate) fn set(&self, id: &str, dir: &Path, rows: Vec<SidebarRow>, closed: bool, workspace: Option<&Workspace>) -> Result<()> {
        self.set_rows(id, dir, rows, closed, workspace, None).map(|_| ())
    }

    pub(crate) fn set_thread_row(&self, id: &str, dir: &Path, thread: String, base_revision: u64, expected: bool,
        closed: bool, workspace: Option<&Workspace>,
    ) -> Result<u64> {
        self.set_rows(id, dir, vec![SidebarRow::Thread(thread)], closed, workspace, Some((base_revision, expected)))
    }

    fn set_rows(&self, id: &str, dir: &Path, rows: Vec<SidebarRow>, closed: bool,
        workspace: Option<&Workspace>, expected: Option<(u64, bool)>,
    ) -> Result<u64> {
        for row in &rows {
            validate(row)?;
        }
        self.edit(id, dir, |records| {
            let thread_ids = rows.iter().filter_map(|row| match row {
                SidebarRow::Thread(id) if closed => Some(id.clone()),
                _ => None,
            }).collect();
            let pending = workspace.map(|workspace| pending(workspace, &thread_ids)).unwrap_or_default();
            let at = chrono::Utc::now().timestamp_millis();
            for row in rows {
                match row {
                    SidebarRow::Thread(id) => {
                        if let Some((base_revision, expected)) = expected {
                            ensure!(records.threads.get(&id).is_some_and(Option::is_some) == expected
                                && records.thread_revisions.get(&id).copied().unwrap_or(0) <= base_revision,
                                "The sidebar row changed on the server. Review its current value and try again.");
                            if expected == closed { continue; }
                        }
                        let close = closed.then(|| ThreadClose { at, pending: pending.get(&id).cloned().unwrap_or_default() });
                        records.threads.insert(id, close);
                    }
                    SidebarRow::Memo(key) => { records.memos.insert(key, closed); }
                    SidebarRow::Material(key) => { records.materials.insert(key, closed); }
                }
            }
            Ok(())
        })
    }

    pub(crate) fn reopen_memos(&self, id: &str, dir: &Path) -> Result<()> {
        self.edit(id, dir, |records| {
            records.memos.clear();
            records.memos_reopened = true;
            Ok(())
        }).map(|_| ())
    }

    pub(crate) fn import(&self, id: &str, dir: &Path, rows: Vec<SidebarRowImport>, workspace: Option<&Workspace>) -> Result<()> {
        for entry in &rows {
            validate(&entry.row)?;
        }
        self.edit(id, dir, |records| {
            let thread_ids = rows.iter().filter_map(|entry| match &entry.row {
                SidebarRow::Thread(id) if !records.threads.contains_key(id) => Some(id.clone()),
                _ => None,
            }).collect();
            let current = workspace.map(|workspace| pending(workspace, &thread_ids)).unwrap_or_default();
            let now = chrono::Utc::now().timestamp_millis();
            for entry in rows {
                match entry.row {
                    SidebarRow::Thread(id) => {
                        let (at, pending) = match entry.closed_at {
                            Some(at) => (at.min(now).saturating_add(1), entry.pending),
                            None => (now, current.get(&id).cloned().unwrap_or_default()),
                        };
                        records.threads.entry(id).or_insert(Some(ThreadClose { at, pending }));
                    }
                    SidebarRow::Memo(key) if !records.memos_reopened => { records.memos.entry(key).or_insert(true); }
                    SidebarRow::Memo(_) => {}
                    SidebarRow::Material(key) => { records.materials.entry(key).or_insert(true); }
                }
            }
            records.reopen_for_attention(&current);
            Ok(())
        }).map(|_| ())
    }

    pub(crate) fn refresh_attention(&self, app: &Workspace) -> Result<()> {
        let threads = self.changed.borrow().1.get(&app.id).map(|rows| rows.threads.clone()).unwrap_or_default();
        if !threads.is_empty() {
            let pending = pending(app, &threads);
            if !pending.is_empty() {
                self.edit(&app.id, &app.state_dir, |records| {
                    records.reopen_for_attention(&pending);
                    Ok(())
                })?;
            }
        }
        Ok(())
    }
}

fn validate(row: &SidebarRow) -> Result<()> {
    let key = match row {
        SidebarRow::Thread(key) | SidebarRow::Memo(key) | SidebarRow::Material(key) => key,
    };
    ensure!(key.len() <= 16 * 1024 && (!key.is_empty() || matches!(row, SidebarRow::Memo(_))), "Invalid sidebar row");
    Ok(())
}

fn pending(app: &Workspace, threads: &BTreeSet<String>) -> Pending {
    if threads.is_empty() {
        return BTreeMap::new();
    }
    let mut pending = app.hub.sidebar_pending_input();
    pending.retain(|id, _| threads.contains(id));
    for id in app.hub.plan_sessions().into_iter().filter(|id| threads.contains(id)) {
        let actions = crate::planner::sidebar_attention(app, &id);
        if !actions.is_empty() {
            pending.entry(id).or_default().extend(actions);
        }
    }
    if let Ok((approvals, _)) = app.hub.pending_approvals() {
        for approval in approvals.into_iter().filter(|approval| {
            approval.state == ApprovalState::Pending && threads.contains(&approval.owner.thread)
        }) {
            pending.entry(approval.owner.thread).or_default()
                .insert(format!("queue:{}", approval.approval_id), approval.created_at);
        }
    }
    pending
}

pub(crate) fn watch(registry: &Arc<App>, app: &Arc<Workspace>) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
    let (_, mut live, _) = app.hub.subscribe_sidebar();
    let registry = Arc::downgrade(registry);
    let workspace = Arc::downgrade(app);
    runtime.spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                event = live.recv() => match event {
                    Ok(event) if matches!(event.event, ServerEvent::QuestionAsked { .. }
                        | ServerEvent::ApprovalRequested { .. } | ServerEvent::PlanChanged { .. }) => {}
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                },
            }
            let (Some(registry), Some(app)) = (registry.upgrade(), workspace.upgrade()) else { break };
            if !registry.sidebar_rows.changed.borrow().1.get(&app.id).is_some_and(|rows| !rows.threads.is_empty()) {
                continue;
            }
            let result = tokio::task::spawn_blocking(move || registry.sidebar_rows.refresh_attention(&app)).await;
            if let Ok(Err(error)) = result {
                tracing::warn!(%error, "Could not update sidebar row state");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn old_close(row: SidebarRow) -> SidebarRowImport {
        SidebarRowImport { row, closed_at: None, pending: BTreeMap::new() }
    }

    #[test]
    fn migration_preserves_server_decisions_across_restart() -> Result<()> {
        let dir = crate::test_support::TestDir::new();
        let open = || Store::open([("workspace", dir.path().to_owned())]);
        let id = "workspace";
        let thread = SidebarRow::Thread("thread".into());
        let material = SidebarRow::Material("material".into());
        let open_material = SidebarRow::Material("open material".into());
        let memo = SidebarRow::Memo(String::new());
        let store = open();
        store.import(id, dir.path(), vec![old_close(thread.clone()), old_close(memo.clone())], None)?;
        store.set(id, dir.path(), vec![thread.clone()], false, None)?;
        store.set(id, dir.path(), vec![material.clone()], true, None)?;
        store.set(id, dir.path(), vec![open_material.clone()], false, None)?;
        store.reopen_memos(id, dir.path())?;
        drop(store);

        let store = open();
        let mut updates = store.subscribe();
        assert!(updates.borrow_and_update().1[id].materials["material"]);
        let other = SidebarRow::Thread("other".into());
        let import = vec![
            old_close(thread), old_close(other), old_close(material), old_close(open_material), old_close(memo),
            old_close(SidebarRow::Memo("from a late client".into())),
        ];
        store.import(id, dir.path(), import.clone(), None)?;
        {
            let snapshot = updates.borrow_and_update();
            assert_eq!(snapshot.1[id].threads, BTreeSet::from(["other".into()]));
            assert!(snapshot.1[id].memos.is_empty());
            assert!(snapshot.1[id].materials["material"]);
            assert!(!snapshot.1[id].materials["open material"]);
        }
        store.import(id, dir.path(), import, None)?;
        assert!(!updates.has_changed()?);

        let blocked = dir.path().join("not a directory");
        fs::write(&blocked, b"fixture")?;
        assert!(store.set(id, &blocked, vec![SidebarRow::Memo("memo".into())], true, None).is_err());
        assert!(!updates.has_changed()?);
        Ok(())
    }

    #[test]
    fn attention_reopens_only_after_the_close_baseline() {
        let mut records = Records::default();
        records.threads.insert("thread".into(), Some(ThreadClose {
            at: 100, pending: BTreeMap::from([("existing".into(), 100)]),
        }));
        records.reopen_for_attention(&BTreeMap::from([("thread".into(), BTreeMap::from([
            ("existing".into(), 100), ("past".into(), 99),
        ]))]));
        assert!(records.threads["thread"].is_some());
        records.reopen_for_attention(&BTreeMap::from([("thread".into(), BTreeMap::from([
            ("new".into(), 100),
        ]))]));
        assert!(records.threads["thread"].is_none());
    }
}
