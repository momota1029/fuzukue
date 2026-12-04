//! The workspace approval queue and its durable decision history.

use std::{
    collections::{HashSet, VecDeque},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Instant,
};

#[cfg(test)]
use std::io::Write;

use anyhow::{Context, Result, ensure};
use fuzukue_proto::{
    ApprovalDecision, ApprovalDisplayAction, ApprovalGrantScope, ApprovalOwner, ApprovalRisk,
    ApprovalState, ApprovalSummary, ApprovalUnattended, FolderGrant, FullApprovalAudit, FullApprovalChange,
    FullApprovalDuration, FullApprovalMode, FullApprovalSettings,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, watch};

#[path = "approval_store_disk.rs"]
mod disk;
use disk::{Changes, Records, key};

const FILE: &str = "async-approvals.json";
const FULL_MODE_FILE: &str = "full-approval-mode.json";
const FULL_MODE_PRINCIPAL: &str = "full_mode";
const THREAD_MODE_PRINCIPAL: &str = "thread_mode";
const HOUR_MS: i64 = 60 * 60 * 1000;
const AUDIT_PAGE: usize = 50;

#[derive(Clone, Serialize, Deserialize)]
struct ActiveMode {
    id: String,
    settings: FullApprovalMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FullAuthorization {
    Human,
    Granted,
    AlreadyConsumed,
}

#[derive(Debug)]
pub(crate) struct ApprovalRecovering;

impl std::fmt::Display for ApprovalRecovering {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Approval history is still recovering")
    }
}

impl std::error::Error for ApprovalRecovering {}

#[derive(Clone)]
enum Observation {
    Binding(ToolBinding),
    Native { request: Box<Registration>, full: bool, thread: bool, at: i64 },
}

#[derive(Clone)]
pub(super) struct ToolBinding {
    pub thread: String,
    pub job: String,
    pub name: String,
    pub fingerprint: String,
    pub item: String,
    pub previous: String,
}

struct RegistrationMode<'a> {
    live: bool,
    full: bool,
    thread: bool,
    legacy_id: Option<&'a str>,
}

/// The producer resolves tool defaults and normalizes the execution scope before registration.
/// JSON object member order and whitespace are immaterial. String contents remain exact.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Action {
    pub tool: String,
    pub args: Value,
    pub scope: Value,
}

#[derive(Clone)]
pub(crate) struct Registration {
    pub owner: ApprovalOwner,
    pub thread_auto: bool,
    pub tool_item: Option<String>,
    pub anchor_item: Option<String>,
    pub risk: ApprovalRisk,
    pub unattended: ApprovalUnattended,
    /// Safe to display to clients.
    pub reason: String,
    pub expires_at: i64,
    pub action: Action,
    /// Supply display values separately so raw execution data stays in the server store.
    pub display_args: Value,
    pub display_scope: Value,
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    summary: ApprovalSummary,
    action: Action,
    history: Vec<AuditEntry>,
    /// Digest of the server-side snapshot a deferred request is bound to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
struct AuditEntry {
    at: i64,
    principal: String,
    reason: Option<String>,
    #[serde(flatten)]
    event: AuditEvent,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum AuditEvent {
    Registered,
    Deduplicated,
    Granted {
        scope: ApprovalGrantScope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        full_mode_id: Option<String>,
    },
    Denied,
    Withdrawn,
    Expired,
    Consumed,
}

impl Record {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn heap_bytes(&self) -> usize {
        use crate::threads::json_heap_bytes;

        let s = &self.summary;
        s.approval_id.capacity() + s.workspace.capacity() + s.owner.thread.capacity()
            + s.owner.job.capacity() + s.owner.requester.capacity() + s.reason.capacity()
            + s.tool_item.as_ref().map_or(0, String::capacity)
            + s.anchor_item.as_ref().map_or(0, String::capacity)
            + s.action.tool.capacity() + json_heap_bytes(&s.action.args) + json_heap_bytes(&s.action.scope)
            + self.action.tool.capacity() + json_heap_bytes(&self.action.args) + json_heap_bytes(&self.action.scope)
            + self.binding.as_ref().map_or(0, String::capacity)
            + self.history.capacity() * size_of::<AuditEntry>()
            + self.history.iter().map(|entry| {
                entry.principal.capacity() + entry.reason.as_ref().map_or(0, String::capacity)
                    + match &entry.event {
                        AuditEvent::Granted { full_mode_id: Some(id), .. } => id.capacity(),
                        _ => 0,
                    }
            }).sum::<usize>()
    }

    fn audit(&mut self, at: i64, principal: &str, reason: Option<String>, event: AuditEvent) {
        self.history.push(AuditEntry {
            at,
            principal: principal.into(),
            reason,
            event,
        });
    }

    fn was_granted(&self) -> bool {
        self.history.iter().any(|entry| matches!(entry.event, AuditEvent::Granted { .. }))
    }

    fn was_granted_by_full_mode(&self) -> bool {
        self.history.iter().any(|entry| matches!(entry.event, AuditEvent::Granted { full_mode_id: Some(_), .. }))
    }

    fn same_operation(&self, owner: &ApprovalOwner, action: &Action) -> bool {
        self.summary.owner == *owner && self.action == *action
    }

    fn grant_full(&mut self, now: i64, mode: &ActiveMode) {
        self.grant_automatic(now, FULL_MODE_PRINCIPAL, &mode.id);
    }

    fn grant_automatic(&mut self, now: i64, principal: &str, mode_id: &str) {
        self.summary.state = ApprovalState::Granted;
        self.summary.automatic = true;
        self.summary.grant_scope = Some(ApprovalGrantScope::Once);
        self.summary.updated_at = now;
        self.audit(now, principal, None, AuditEvent::Granted {
            scope: ApprovalGrantScope::Once,
            full_mode_id: Some(mode_id.into()),
        });
    }

    fn consume(&mut self, now: i64) {
        self.summary.consumed_at = Some(now);
        self.summary.updated_at = now;
        let requester = self.summary.owner.requester.clone();
        self.audit(now, &requester, None, AuditEvent::Consumed);
    }

    fn unstarted(&self) -> bool {
        matches!(
            self.summary.state,
            ApprovalState::Pending | ApprovalState::Granted
        ) && self.summary.consumed_at.is_none()
    }

    fn deadline(&self) -> i64 {
        match self.summary.grant_scope {
            Some(
                ApprovalGrantScope::Scoped { expires_at }
                | ApprovalGrantScope::TimeLimited { expires_at },
            ) => expires_at,
            _ => self.summary.expires_at,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct ModeState {
    active: Option<ActiveMode>,
}

#[derive(Default)]
struct Store {
    records: Records,
    full_mode: Option<ModeState>,
    folder_sweep: Vec<FolderGrant>,
    // An error from syncing the directory can follow a successful rename.
    // Reload before consulting any offsets or decisions from the old file.
    reload: bool,
}

impl Store {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    fn heap_bytes(&self) -> usize {
        self.records.heap_bytes()
            + self.folder_sweep.capacity() * size_of::<FolderGrant>()
            + self.folder_sweep.iter().map(|grant| {
                grant.id.capacity() + grant.session.capacity() + grant.path.capacity() + grant.granted_by.capacity()
            }).sum::<usize>()
            + self.full_mode.as_ref().and_then(|mode| mode.active.as_ref())
                .map_or(0, |mode| mode.id.capacity() + mode.settings.enabled_by.capacity())
    }

    fn active_mode(&self, now: i64) -> Option<&ActiveMode> {
        self.full_mode.as_ref()?.active.as_ref()
            .filter(|mode| mode.settings.expires_at.is_none_or(|deadline| now < deadline))
    }

    fn was_operation_granted(
        &self, changes: &Changes, owner: &ApprovalOwner, action: &Action,
    ) -> Result<bool> {
        if changes.records.values().chain(&changes.added).any(|record| {
            record.was_granted() && record.same_operation(owner, action)
        }) {
            return Ok(true);
        }
        Ok(self.records.find_operation(owner, action, Record::was_granted)?.is_some())
    }

    fn grant_pending(
        &self, changes: &mut Changes, now: i64, mode: &ActiveMode,
        eligible: impl Fn(&ApprovalOwner) -> bool,
    ) -> Result<Vec<ApprovalSummary>> {
        let mut changed = Vec::new();
        for (index, record) in self.records.live() {
            let summary = &record.summary;
            if summary.state != ApprovalState::Pending || summary.expires_at <= now
                || !eligible(&summary.owner)
                || !eligible_for_full(&summary.owner, summary.unattended, &record.action.tool)
            {
                continue;
            }
            let duplicate = self.was_operation_granted(changes, &summary.owner, &record.action)?;
            let record = changes.edit(self, index)?;
            if duplicate {
                record.summary.state = ApprovalState::Withdrawn;
                record.summary.updated_at = now;
                record.audit(now, FULL_MODE_PRINCIPAL, Some("Operation already granted".into()), AuditEvent::Withdrawn);
            } else {
                record.grant_full(now, mode);
            }
            changed.push(record.summary.clone());
        }
        Ok(changed)
    }
}

pub(crate) struct Queue {
    workspace: String,
    dir: PathBuf,
    // The same lock covers deadline checks, durable changes and update publication.
    store: Mutex<Option<Store>>,
    observations: Mutex<VecDeque<Observation>>,
    background_load: bool,
    loading: Mutex<()>,
    ready: watch::Sender<bool>,
    mode_changes: tokio::sync::watch::Sender<()>,
    updates: broadcast::Sender<ApprovalSummary>,
}

impl Queue {
    pub(crate) fn new(workspace: String, dir: &Path) -> Self {
        Self {
            workspace,
            dir: dir.into(),
            store: Mutex::default(),
            observations: Mutex::default(),
            background_load: false,
            loading: Mutex::new(()),
            ready: watch::channel(false).0,
            mode_changes: tokio::sync::watch::channel(()).0,
            updates: broadcast::channel(128).0,
        }
    }

    pub(super) fn new_background(workspace: String, dir: &Path) -> Self {
        let mut queue = Self::new(workspace, dir);
        queue.background_load = true;
        // Fresh workspaces have no history or legacy lease to restore.
        if matches!(dir.join(FILE).try_exists(), Ok(false))
            && matches!(dir.join(FULL_MODE_FILE).try_exists(), Ok(false))
        {
            *queue.store.get_mut().unwrap() = Some(Store::default());
            queue.ready.send_replace(true);
        }
        queue
    }

    pub(super) fn prepare(&self) -> Result<()> {
        if !self.background_load {
            return Ok(());
        }
        let _loading = self.loading.lock().unwrap();
        if *self.ready.borrow() {
            return Ok(());
        }
        // Cold decoding can take a disk-sized read. Keep the queue mutex
        // available so requests made during recovery return promptly.
        let mut loaded = self.load_with_legacy_mode()?;
        loop {
            self.flush_observations(&mut loaded)?;
            let mut store = self.store.lock().unwrap();
            let pending = self.observations.lock().unwrap();
            // An event can arrive between the last flush and publishing readiness.
            if pending.is_empty() {
                *store = Some(loaded);
                self.ready.send_replace(true);
                return Ok(());
            }
        }
    }

    pub(super) fn check_ready(&self) -> Result<()> {
        if self.background_load && !*self.ready.borrow() {
            return Err(ApprovalRecovering.into());
        }
        Ok(())
    }

    pub(super) async fn recovered(&self) {
        let _ = self.ready.subscribe().wait_for(|ready| *ready).await;
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    pub(crate) fn try_cache_size(&self) -> Option<(usize, usize)> {
        let store = self.store.try_lock().ok()?;
        Some(store.as_ref().map_or((0, 0), |store| (store.records.index.len(), store.heap_bytes())))
    }

    pub(crate) fn state_dir(&self) -> &Path {
        &self.dir
    }

    fn load(&self) -> Result<Store> {
        disk::load(&self.dir.join(FILE), &self.workspace)
    }

    fn load_with_legacy_mode(&self) -> Result<Store> {
        let mut loaded = self.load()?;
        if loaded.full_mode.is_none() {
            loaded.full_mode = self.load_full_mode()?.map(|mode| ModeState { active: Some(mode) });
        }
        Ok(loaded)
    }

    #[cfg(test)]
    fn write_json(&self, name: &str, value: &impl Serialize) -> Result<()> {
        fs::create_dir_all(&self.dir)?;
        // Use a private file in the same directory for atomic replacement.
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        let start = Instant::now();
        let bytes = serde_json::to_vec(value)?;
        tracing::debug!(serialized_bytes = bytes.len(), serialize_us = start.elapsed().as_micros() as u64, "approval queue serialization");
        file.write_all(&bytes)?;
        crate::durable::persist(file, self.dir.join(name))?;
        Ok(())
    }

    pub(crate) fn full_mode_lease(&self) -> Result<Option<(FullApprovalMode, tokio::sync::watch::Receiver<()>)>> {
        self.with_store(now, |store, now| {
            Ok(store.active_mode(now).map(|mode| (mode.settings.clone(), self.mode_changes.subscribe())))
        })
    }

    fn load_full_mode(&self) -> Result<Option<ActiveMode>> {
        let bytes = match fs::read(self.dir.join(FULL_MODE_FILE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).context("could not read full approval settings"),
        };
        serde_json::from_slice(&bytes).context("could not decode full approval settings")
    }

    pub(super) fn sweep_restored_mode(&self, eligible: impl Fn(&ApprovalOwner) -> bool) -> Result<()> {
        self.with_store(now, |store, at| {
            let Some(mode) = store.active_mode(at).cloned() else { return Ok(()) };
            let mut next = Changes::default();
            let changed = store.grant_pending(&mut next, at, &mode, eligible)?;
            if !changed.is_empty() {
                self.commit(store, next, changed)?;
            }
            Ok(())
        })
    }

    pub(crate) fn set_full_mode(
        &self,
        change: FullApprovalChange,
        principal: &str,
        legacy: Vec<(String, Registration)>,
        folders: Vec<FolderGrant>,
    ) -> Result<(Option<FullApprovalMode>, HashSet<String>)> {
        self.set_full_mode_at(change, principal, now, legacy, folders, |_| true)
    }

    pub(super) fn set_full_mode_at(
        &self,
        change: FullApprovalChange,
        principal: &str,
        clock: impl FnOnce() -> i64,
        legacy: Vec<(String, Registration)>,
        folders: Vec<FolderGrant>,
        eligible: impl Fn(&ApprovalOwner) -> bool,
    ) -> Result<(Option<FullApprovalMode>, HashSet<String>)> {
        self.with_store(clock, |store, at| {
            let active = match change {
                FullApprovalChange::Off => None,
                FullApprovalChange::Full { duration } => {
                    let hours = match duration {
                        FullApprovalDuration::OneHour => Some(1),
                        FullApprovalDuration::EightHours => Some(8),
                        FullApprovalDuration::TwentyFourHours => Some(24),
                        FullApprovalDuration::UntilDisabled => None,
                    };
                    Some(ActiveMode {
                        id: crate::mail::session_key(),
                        settings: FullApprovalMode {
                            duration,
                            enabled_at: at,
                            expires_at: hours.map(|hours| at + hours * HOUR_MS),
                            enabled_by: principal.into(),
                        },
                    })
                }
            };
            let mut next = Changes::default();
            let mut changed = Vec::new();
            let mut granted = HashSet::new();
            if let Some(mode) = &active {
                changed = store.grant_pending(&mut next, at, mode, eligible)?;
                for (id, mut registration) in legacy {
                    if store.was_operation_granted(&next, &registration.owner, &registration.action)? {
                        continue;
                    }
                    registration.expires_at = at + HOUR_MS;
                    let mut record = self.new_record(id.clone(), registration, at);
                    record.grant_full(at, mode);
                    record.consume(at);
                    next.added.push(record);
                    granted.insert(id);
                }
                let mut sweep = folders.into_iter().filter(|grant| granted.contains(&grant.id)).peekable();
                if sweep.peek().is_some() {
                    next.folder_sweep.get_or_insert_with(|| store.folder_sweep.clone()).extend(sweep);
                }
            }
            next.full_mode = Some(ModeState { active: active.clone() });
            self.commit(store, next, changed)?;
            self.mode_changes.send_replace(());
            Ok((active.map(|mode| mode.settings), granted))
        })
    }

    pub(crate) fn folder_sweep(&self) -> Result<Vec<FolderGrant>> {
        self.with_store(now, |store, _| Ok(store.folder_sweep.clone()))
    }

    pub(crate) fn stage_thread_folders(&self, folders: Vec<FolderGrant>) -> Result<()> {
        self.with_store(now, |store, at| {
            let (principal, mode_id) = store.active_mode(at).map_or(
                (THREAD_MODE_PRINCIPAL, THREAD_MODE_PRINCIPAL),
                |mode| (FULL_MODE_PRINCIPAL, mode.id.as_str()),
            );
            let mut next = Changes::default();
            for mut grant in folders {
                if store.records.by_id(&grant.id).is_some()
                    || next.added.iter().any(|record| record.summary.approval_id == grant.id)
                {
                    continue;
                }
                let registration = super::folder_grants::full_registration(
                    &grant.session, None, &grant.path, &grant.id,
                );
                let mut record = self.new_record(grant.id.clone(), registration, at);
                record.grant_automatic(at, principal, mode_id);
                record.consume(at);
                grant.granted_by = principal.into();
                next.added.push(record);
                next.folder_sweep.get_or_insert_with(|| store.folder_sweep.clone()).push(grant);
            }
            self.commit(store, next, [])
        })
    }

    pub(crate) fn finish_folder_sweep(&self) -> Result<()> {
        self.with_store(now, |store, _| {
            if store.folder_sweep.is_empty() {
                return Ok(());
            }
            self.commit(store, Changes { folder_sweep: Some(Vec::new()), ..Changes::default() }, [])
        })
    }

    pub(crate) fn full_settings(&self, before: Option<usize>) -> Result<FullApprovalSettings> {
        self.with_store(now, |store, now| {
            let active = store.active_mode(now).map(|mode| mode.settings.clone());
            let mut counts = std::collections::BTreeMap::new();
            let mut events = Vec::new();
            for (index, record) in store.records.index.iter().enumerate() {
                let Some(audit) = &record.automatic else { continue };
                for &(at, event) in &audit.events {
                    if at >= now - 24 * HOUR_MS {
                        *counts.entry(&*audit.tool).or_insert(0) += 1;
                    }
                    events.push((at, index, event));
                }
            }
            events.sort_unstable();
            let end = before.unwrap_or(events.len()).min(events.len());
            let start = end.saturating_sub(AUDIT_PAGE);
            let audit = events[start..end].iter().rev().map(|&(at, index, event)| {
                let record = store.records.get(index)?;
                let summary = &record.summary;
                Ok(FullApprovalAudit {
                    approval_id: summary.approval_id.clone(),
                    at,
                    granted_by: record.history[event].principal.clone(),
                    thread: summary.owner.thread.clone(),
                    job: summary.owner.job.clone(),
                    risk: summary.risk,
                    action: ApprovalDisplayAction {
                        // Never expose raw arguments, including display data from legacy producers.
                        args: Value::String("[redacted]".into()),
                        tool: summary.action.tool.clone(),
                        scope: summary.action.scope.clone(),
                    },
                })
            }).collect::<Result<_>>()?;
            Ok(FullApprovalSettings {
                active,
                audit,
                next_before: (start > 0).then_some(start),
                last_24_hours_by_tool: counts.into_iter().map(|(tool, count)| (tool.into(), count)).collect(),
            })
        })
    }

    fn commit(
        &self,
        store: &mut Store,
        next: Changes,
        changed: impl IntoIterator<Item = ApprovalSummary>,
    ) -> Result<()> {
        if let Err(error) = disk::save(&self.dir.join(FILE), store, next) {
            store.reload = true;
            self.ready.send_replace(false);
            return Err(error).context("could not save the approval queue");
        }
        for summary in changed {
            let _ = self.updates.send(summary);
        }
        Ok(())
    }

    fn with_store<T>(
        &self,
        clock: impl FnOnce() -> i64,
        run: impl FnOnce(&mut Store, i64) -> Result<T>,
    ) -> Result<T> {
        self.check_ready()?;
        let mut store = self.store.lock().unwrap();
        let now = clock();
        if store.as_ref().is_none_or(|store| store.reload) {
            self.check_ready()?;
            *store = Some(self.load_with_legacy_mode()?);
            self.flush_observations(store.as_mut().unwrap())?;
        }
        let store = store.as_mut().unwrap();
        if let Err(error) = self.close_matching(store, now, |record| record.deadline() <= now, None) {
            // The caller's operation has not started, so it can wait for the reload.
            self.check_ready()?;
            return Err(error);
        }
        run(store, now)
    }

    fn close_matching(
        &self,
        store: &mut Store,
        now: i64,
        matches: impl Fn(&Record) -> bool,
        withdrawal: Option<(&str, &str)>,
    ) -> Result<()> {
        let mut next = Changes::default();
        let mut changed = Vec::new();
        for (index, _) in store.records.live().filter(|(_, record)| matches(record)) {
            let record = next.edit(store, index)?;
            record.summary.updated_at = now;
            if let Some((principal, reason)) = withdrawal {
                record.summary.state = ApprovalState::Withdrawn;
                record.audit(now, principal, Some(reason.into()), AuditEvent::Withdrawn);
            } else {
                record.summary.state = ApprovalState::Expired;
                record.audit(now, "server", None, AuditEvent::Expired);
            }
            changed.push(record.summary.clone());
        }
        if changed.is_empty() {
            return Ok(());
        }
        self.commit(store, next, changed)
    }

    #[cfg(test)]
    pub(crate) fn register(&self, request: Registration) -> Result<String> {
        Ok(self.register_inner(request, false, true, false, None, None)?.0)
    }

    /// Register a request that runs a saved snapshot after its caller has returned.
    /// Only a person can grant it, whatever mode is active now or enabled later.
    /// The result never names a request that was already decided.
    pub(crate) fn register_deferred(&self, mut request: Registration, binding: String) -> Result<String> {
        request.unattended = ApprovalUnattended::NeverUnattended;
        request.thread_auto = false;
        Ok(self.register_inner(request, false, false, false, None, Some(binding))?.0)
    }

    pub(crate) fn binding(&self, id: &str) -> Result<Option<String>> {
        self.with_store(now, |store, _| {
            let Some(index) = store.records.by_id(id) else { return Ok(None) };
            Ok(store.records.get(index)?.binding.clone())
        })
    }

    /// Withdraw the owner's request only while no decision has been made.
    pub(crate) fn withdraw_pending(&self, id: &str, owner: &ApprovalOwner, reason: &str) -> Result<bool> {
        self.with_store(now, |store, now| {
            let Some((index, _)) = store.records.live().find(|(_, record)| {
                let summary = &record.summary;
                summary.approval_id == id && summary.owner == *owner && summary.state == ApprovalState::Pending
            }) else { return Ok(false) };
            let mut next = Changes::default();
            let record = next.edit(store, index)?;
            record.summary.state = ApprovalState::Withdrawn;
            record.summary.updated_at = now;
            record.audit(now, &owner.requester, Some(reason.into()), AuditEvent::Withdrawn);
            let summary = record.summary.clone();
            self.commit(store, next, [summary])?;
            Ok(true)
        })
    }

    /// Grant and claim the exact operation of a live caller in one durable mutation.
    #[cfg(test)]
    pub(crate) fn authorize_full(&self, request: Registration) -> Result<FullAuthorization> {
        self.authorize_automatic(request, true, false, None)
    }

    pub(crate) fn authorize_automatic(
        &self, request: Registration, full: bool, thread: bool, legacy_id: Option<&str>,
    ) -> Result<FullAuthorization> {
        Ok(self.register_inner(request, true, full, thread, legacy_id, None)?.1)
    }

    fn register_inner(
        &self, request: Registration, live: bool, full: bool, thread: bool, legacy_id: Option<&str>,
        binding: Option<String>,
    ) -> Result<(String, FullAuthorization)> {
        let mode = RegistrationMode { live, full, thread, legacy_id };
        self.with_store(now, |store, at| self.register_in_store(store, at, request, mode, binding))
    }

    fn register_in_store(
        &self, store: &mut Store, now: i64, mut request: Registration, mode: RegistrationMode<'_>,
        binding: Option<String>,
    ) -> Result<(String, FullAuthorization)> {
        let RegistrationMode { live, full, thread, legacy_id } = mode;
        ensure!(
            request.expires_at > now,
            "approval request deadline has passed"
        );
        ensure!(
            !request.owner.thread.is_empty()
                && !request.owner.job.is_empty()
                && !request.owner.requester.is_empty()
                && !request.action.tool.is_empty(),
            "approval request requires a thread, job, requester and tool"
        );
        let eligible = eligible_for_full(&request.owner, request.unattended, &request.action.tool);
        let mode = store.active_mode(now).filter(|_| eligible && full)
            .map(|mode| (FULL_MODE_PRINCIPAL, mode.id.clone()))
            .or_else(|| (eligible && thread).then(|| (THREAD_MODE_PRINCIPAL, THREAD_MODE_PRINCIPAL.into())));

        // A grant's operation identity outlives its lease and process. A
        // finalized grant stops replay even if its original deadline passed.
        // A deferred request needs a new decision once an earlier one is final.
        let replayed = if binding.is_none() {
            store.records.find_operation(&request.owner, &request.action, |record| {
                record.was_granted_by_full_mode() || mode.is_some() && record.was_granted()
            })?
        } else {
            None
        };
        if let Some((index, record)) = replayed {
            let id = record.summary.approval_id.clone();
            if !live {
                return Ok((id, FullAuthorization::Human));
            }
            if !eligible || record.summary.state != ApprovalState::Granted
                || record.summary.grant_scope != Some(ApprovalGrantScope::Once)
                || store.records.find_operation(&request.owner, &request.action, |other| {
                    other.summary.consumed_at.is_some()
                })?.is_some()
            {
                return Ok((id, FullAuthorization::AlreadyConsumed));
            }
            let mut next = Changes::default();
            let record = next.edit(store, index)?;
            record.consume(now);
            let summary = record.summary.clone();
            self.commit(store, next, [summary])?;
            return Ok((id, FullAuthorization::Granted));
        }
        if live && mode.is_none() {
            return Ok((String::new(), FullAuthorization::Human));
        }
        let mut next = Changes::default();
        let pending = store.records.live().rev().find(|(_, record)| {
            let summary = &record.summary;
            summary.state == ApprovalState::Pending
                && record.same_operation(&request.owner, &request.action)
                && summary.risk == request.risk
                && summary.unattended == request.unattended
                && record.binding.is_some() == binding.is_some()
        }).map(|(index, _)| index);
        if let Some(index) = pending {
            let record = next.edit(store, index)?;
            let id = record.summary.approval_id.clone();
            record.audit(now, &request.owner.requester, None, AuditEvent::Deduplicated);
            let mut changed = None;
            let mut authorization = FullAuthorization::Human;
            if let Some((principal, mode_id)) = &mode {
                record.grant_automatic(now, principal, mode_id);
                if live {
                    record.consume(now);
                    authorization = FullAuthorization::Granted;
                }
                changed = Some(record.summary.clone());
            }
            self.commit(store, next, changed)?;
            return Ok((id, authorization));
        }
        if let Some(item) = request.tool_item.as_ref().filter(|_| request.action.tool.starts_with("mcp/")) {
            let item_key = key(item);
            let thread = key(&request.owner.thread);
            for candidate in store.records.matching(|entry| {
                entry.thread == thread && entry.tool_item == Some(item_key)
            }) {
                let (_, record) = candidate?;
                if record.summary.owner == request.owner && record.summary.tool_item.as_ref() == Some(item) {
                    request.tool_item = None;
                    break;
                }
            }
        }
        let approval_id = legacy_id.map(str::to_owned).unwrap_or_else(|| loop {
            let id = format!("apr_{:032x}", rand::random::<u128>());
            if store.records.by_id(&id).is_none() {
                break id;
            }
        });
        let mut record = self.new_record(approval_id.clone(), request, now);
        record.binding = binding;
        let mut authorization = FullAuthorization::Human;
        if let Some((principal, mode_id)) = &mode {
            record.grant_automatic(now, principal, mode_id);
            if live {
                record.consume(now);
                authorization = FullAuthorization::Granted;
            }
        }
        let summary = record.summary.clone();
        next.added.push(record);
        self.commit(store, next, [summary])?;
        Ok((approval_id, authorization))
    }

    fn new_record(&self, approval_id: String, request: Registration, now: i64) -> Record {
        let requester = request.owner.requester.clone();
        let mut record = Record {
            summary: ApprovalSummary {
                approval_id,
                workspace: self.workspace.clone(),
                owner: request.owner,
                risk: request.risk,
                unattended: request.unattended,
                reason: request.reason,
                created_at: now,
                expires_at: request.expires_at,
                updated_at: now,
                state: ApprovalState::Pending,
                grant_scope: None,
                consumed_at: None,
                automatic: false,
                tool_item: request.tool_item,
                anchor_item: request.anchor_item,
                action: ApprovalDisplayAction {
                    tool: request.action.tool.clone(),
                    args: request.display_args,
                    scope: request.display_scope,
                },
            },
            action: request.action,
            history: Vec::new(),
            binding: None,
        };
        record.audit(now, &requester, None, AuditEvent::Registered);
        record
    }

    /// Take the snapshot and subscribe at the same point in the mutation order.
    pub(super) fn transcript_receipts(&self, session: &str) -> Result<Vec<fuzukue_proto::ApprovalReceipt>> {
        self.with_store(now, |store, _| {
            let mut receipts = Vec::new();
            for candidate in store.records.matching(|entry| entry.has_receipt && entry.thread == key(session)) {
                let (_, record) = candidate?;
                if record.summary.owner.thread == session {
                    receipts.extend(record.summary.receipt());
                }
            }
            Ok(receipts)
        })
    }

    pub(super) fn bind_mcp_tool(&self, binding: ToolBinding) -> Result<()> {
        self.observe(Observation::Binding(binding))
    }

    pub(super) fn observe_native(&self, request: Registration, full: bool, thread: bool) -> Result<()> {
        self.observe(Observation::Native { request: Box::new(request), full, thread, at: now() })
    }

    fn observe(&self, observation: Observation) -> Result<()> {
        self.observations.lock().unwrap().push_back(observation);
        if self.check_ready().is_err() {
            return Ok(());
        }
        let mut store = self.store.lock().unwrap();
        if self.check_ready().is_err() {
            return Ok(());
        }
        if store.as_ref().is_none_or(|store| store.reload) {
            *store = Some(self.load_with_legacy_mode()?);
        }
        self.flush_observations(store.as_mut().unwrap())
    }

    fn flush_observations(&self, store: &mut Store) -> Result<()> {
        loop {
            let observation = {
                let mut pending = self.observations.lock().unwrap();
                let Some(observation) = pending.front().cloned() else {
                    if pending.capacity() > 64 {
                        pending.shrink_to_fit();
                    }
                    return Ok(());
                };
                observation
            };
            // Keep the current observation queued until its write succeeds.
            // Replaying after an ambiguous save is idempotent.
            let result = match observation {
                Observation::Binding(binding) => self.bind_in_store(store, &binding),
                Observation::Native { request, full, thread, at } => {
                    let full = full && store.active_mode(at).is_some_and(|mode| mode.settings.enabled_at <= at);
                    let mode = RegistrationMode { live: true, full, thread, legacy_id: None };
                    self.close_matching(store, at, |record| record.deadline() <= at, None)
                        .and_then(|_| self.register_in_store(store, at, *request, mode, None))
                        .map(|_| ())
                }
            };
            if let Err(error) = result {
                store.reload = true;
                self.ready.send_replace(false);
                return Err(error);
            }
            self.observations.lock().unwrap().pop_front();
        }
    }

    fn bind_in_store(&self, store: &mut Store, binding: &ToolBinding) -> Result<()> {
        let ToolBinding { thread, job, name, fingerprint, item, previous } = binding;
        let thread_key = key(thread);
        let item_key = key(item);
        for candidate in store.records.matching(|entry| {
            entry.thread == thread_key && entry.tool_item == Some(item_key)
        }) {
            let (_, record) = candidate?;
            if record.summary.owner.thread == thread.as_str() && record.summary.tool_item.as_deref() == Some(item.as_str()) {
                return Ok(());
            }
        }
        let mut target = None;
        for candidate in store.records.matching(|entry| entry.thread == thread_key && entry.may_bind) {
            let (index, record) = candidate?;
            let summary = &record.summary;
            if summary.owner.thread == thread.as_str() && summary.owner.job == job.as_str()
                && summary.anchor_item.as_deref() == Some(previous.as_str())
                && record.action.args["fingerprint"].as_str() == Some(fingerprint.as_str())
                && fuzukue_view::chat::approval_matches_tool(&record.action.tool, name)
            {
                target = Some(index);
                break;
            }
        }
        let Some(index) = target else { return Ok(()) };
        let mut next = Changes::default();
        let record = next.edit(store, index)?;
        record.summary.tool_item = Some(item.clone());
        let summary = record.summary.clone();
        self.commit(store, next, [summary])
    }

    pub(crate) fn pending(
        &self,
    ) -> Result<(Vec<ApprovalSummary>, broadcast::Receiver<ApprovalSummary>)> {
        self.with_store(now, |store, _| {
            let pending = store
                .records
                .live()
                .filter(|(_, record)| record.summary.state == ApprovalState::Pending)
                .map(|(_, record)| record.summary.clone())
                .collect();
            Ok((pending, self.updates.subscribe()))
        })
    }

    /// The current summary of one request and its exact server-side action.
    pub(crate) fn lookup(&self, id: &str) -> Result<Option<(ApprovalSummary, Action)>> {
        self.with_store(now, |store, _| {
            let Some(index) = store.records.by_id(id) else { return Ok(None) };
            let record = store.records.get(index)?.into_owned();
            Ok(Some((record.summary, record.action)))
        })
    }

    /// Bound requests that still need a saved snapshot before they can run.
    pub(super) fn deferred_recovery_ids(&self, tools: &[&str]) -> Result<Vec<String>> {
        self.with_store(now, |store, _| {
            let ids = store.records.live()
                .filter(|(_, record)| {
                    record.binding.is_some() && tools.contains(&record.action.tool.as_str())
                })
                .map(|(_, record)| record.summary.approval_id.clone())
                .collect();
            Ok(ids)
        })
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<ApprovalSummary> {
        self.updates.subscribe()
    }

    pub(crate) fn decide(
        &self,
        id: &str,
        decision: ApprovalDecision,
        principal: &str,
        reason: Option<String>,
    ) -> Result<ApprovalSummary> {
        self.decide_as(id, decision, principal, None, reason)
    }

    pub(crate) fn withdraw_owned(
        &self,
        id: &str,
        owner: &ApprovalOwner,
        reason: Option<String>,
    ) -> Result<ApprovalSummary> {
        self.decide_as(
            id,
            ApprovalDecision::Withdraw,
            &owner.requester,
            Some(owner),
            reason,
        )
    }

    fn decide_as(
        &self,
        id: &str,
        decision: ApprovalDecision,
        principal: &str,
        owner: Option<&ApprovalOwner>,
        reason: Option<String>,
    ) -> Result<ApprovalSummary> {
        self.with_store(now, |store, now| {
            let index = store
                .records
                .by_id(id)
                .context("approval request does not exist")?;
            let previous = store.records.get(index)?;
            ensure!(
                owner.is_none_or(|owner| previous.summary.owner == *owner),
                "approval request does not exist"
            );
            let (state, scope, event) = match decision {
                ApprovalDecision::Grant { scope }
                    if previous.summary.state == ApprovalState::Pending =>
                {
                    if let ApprovalGrantScope::Scoped { expires_at }
                    | ApprovalGrantScope::TimeLimited { expires_at } = scope
                    {
                        ensure!(expires_at > now, "approval grant deadline has passed");
                    }
                    (
                        ApprovalState::Granted,
                        Some(scope),
                        AuditEvent::Granted { scope, full_mode_id: None },
                    )
                }
                ApprovalDecision::Deny if previous.summary.state == ApprovalState::Pending => {
                    (ApprovalState::Denied, None, AuditEvent::Denied)
                }
                ApprovalDecision::Withdraw if previous.unstarted() && !previous.was_granted_by_full_mode() => (
                    ApprovalState::Withdrawn,
                    previous.summary.grant_scope,
                    AuditEvent::Withdrawn,
                ),
                _ => anyhow::bail!("approval request has already been decided or consumed"),
            };
            let mut next = Changes::default();
            let record = next.edit(store, index)?;
            record.summary.state = state;
            record.summary.grant_scope = scope;
            record.summary.updated_at = now;
            record.audit(now, principal, reason, event);
            let summary = record.summary.clone();
            self.commit(store, next, [summary.clone()])?;
            Ok(summary)
        })
    }

    pub(crate) fn withdraw_for(&self, thread: &str, job: Option<&str>, reason: &str) -> Result<()> {
        self.with_store(now, |store, now| {
            self.close_matching(
                store,
                now,
                |record| {
                    record.summary.owner.thread == thread
                        && job.is_none_or(|job| record.summary.owner.job == job)
                },
                Some(("server", reason)),
            )
        })
    }

    #[cfg(test)]
    fn expire_at(&self, clock: impl FnOnce() -> i64) -> Result<()> {
        self.with_store(clock, |_, _| Ok(()))
    }

    pub(crate) fn consume_once(
        &self,
        id: &str,
        owner: &ApprovalOwner,
        action: &Action,
    ) -> Result<bool> {
        self.consume_once_at(id, owner, action, now)
    }

    fn consume_once_at(
        &self,
        id: &str,
        owner: &ApprovalOwner,
        action: &Action,
        clock: impl FnOnce() -> i64,
    ) -> Result<bool> {
        self.with_store(clock, |store, now| {
            let Some((index, record)) = store.records.live().find(|(_, record)| {
                let summary = &record.summary;
                summary.approval_id == id
                    && summary.owner == *owner
                    && record.action == *action
                    && summary.state == ApprovalState::Granted
                    && summary.grant_scope == Some(ApprovalGrantScope::Once)
            }) else {
                return Ok(false);
            };
            // Old servers could persist multiple full-mode grants across leases.
            // A deferred request is a new human decision and its record is consumed once.
            if record.binding.is_none()
                && store.records.find_operation(owner, action, Record::was_granted_by_full_mode)?.is_some()
                && store.records.find_operation(owner, action, |record| record.summary.consumed_at.is_some())?.is_some()
            {
                return Ok(false);
            }
            let mut next = Changes::default();
            let record = next.edit(store, index)?;
            record.consume(now);
            let summary = record.summary.clone();
            self.commit(store, next, [summary])?;
            Ok(true)
        })
    }
}

// Producers attach the server's own worker or front-desk identity.
pub(super) fn eligible_for_full(owner: &ApprovalOwner, unattended: ApprovalUnattended, tool: &str) -> bool {
    unattended != ApprovalUnattended::NeverUnattended
        && (owner.requester != "front_desk"
            || matches!(tool,
                "exec" | "folder_read" | "git_integrate_patch"
                | "Bash" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit"
                | "item/commandExecution/requestApproval" | "item/fileChange/requestApproval"
                | "item/permissions/requestApproval"
            ) || tool.starts_with("mcp/") || tool.starts_with(crate::full_approval::NATIVE_TOOL))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
#[path = "approval_store_tests.rs"]
mod tests;
