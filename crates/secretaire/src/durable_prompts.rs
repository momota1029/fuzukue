//! Durable text input and receipts. Older servers ignore this file.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::sync::Mutex;

use anyhow::{ensure, Result};
use fuzukue_proto::{
    durable_prompt_issued_at, durable_prompt_now, DurablePromptAction as Action,
    DurablePromptRecord, DurablePromptState as Receipt, ServerEvent, DURABLE_PROMPT_CLOCK_SKEW_MS,
    DURABLE_PROMPT_LIFETIME_MS, DURABLE_PROMPT_TEXT_LIMIT,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{reply_components, Workspace};

const FILE: &str = "durable-prompts-v1.json";
const LOCK: &str = "durable-prompts.lock";
const MAX_ENTRIES: usize = 4096;
const TERMINAL_COMPACTION_BATCH: usize = 512;
const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;
const MAX_PENDING_ENTRIES: usize = 256;

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    id: String,
    session: String,
    revision: u32,
    digest: String,
    text: String,
    reply_support: reply_components::Support,
    phase: Phase,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Queued,
    Dispatching,
    NeedsReview,
    Delivered,
    Discarded,
}

impl Phase {
    fn terminal(self) -> bool {
        matches!(self, Self::Delivered | Self::Discarded)
    }
}

#[derive(Serialize, Deserialize)]
struct Ledger {
    version: u32,
    epoch: u64,
    #[serde(default)]
    retired_through: u64,
    entries: Vec<Entry>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self { version: 1, epoch: 0, retired_through: 0, entries: Vec::new() }
    }
}

pub(crate) struct Queue(Mutex<Owner>, tokio::sync::watch::Sender<()>);

impl Default for Queue {
    fn default() -> Self {
        Self(Mutex::default(), tokio::sync::watch::channel(()).0)
    }
}

#[cfg(test)]
mod tests;

#[derive(Default)]
struct Owner {
    lease: Option<File>,
    running: HashSet<String>,
    // Keep a confirmed delivery authoritative while its terminal write is retried.
    confirmed: HashSet<String>,
}

impl Drop for Owner {
    fn drop(&mut self) {
        // Release the lock even when a concurrent fork still holds the file description.
        if let Some(file) = &self.lease {
            let _ = file.unlock();
        }
    }
}

impl Owner {
    fn load(&mut self, dir: &Path, recover: bool) -> Result<Ledger> {
        if self.lease.is_none() {
            crate::durable::create_dir_all(dir)?;
            let lock = OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(LOCK))?;
            lock.try_lock()?;
            self.lease = Some(lock);
        }
        let path = dir.join(FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Ledger::default()),
            Err(error) => return Err(error.into()),
        };
        let parsed = serde_json::from_slice::<Ledger>(&bytes).map_err(anyhow::Error::from)
            .and_then(|ledger| {
                ensure!(ledger.version == 1, "Unsupported durable prompt ledger version");
                let mut seen = HashSet::new();
                ensure!(ledger.entries.len() <= MAX_ENTRIES && ledger.entries.iter().all(|entry| {
                    durable_prompt_issued_at(&entry.id).is_some() && seen.insert(&entry.id)
                        && entry.text.len() <= DURABLE_PROMPT_TEXT_LIMIT
                }), "Invalid durable prompt ledger");
                Ok(ledger)
            });
        match parsed {
            Ok(mut ledger) => {
                if !self.confirmed.is_empty() {
                    for entry in ledger.entries.iter_mut().filter(|entry| self.confirmed.contains(&entry.id)) {
                        entry.phase = Phase::Delivered;
                        entry.text.clear();
                    }
                    if crate::durable::json(&path, &ledger).is_ok() {
                        self.confirmed.clear();
                    }
                }
                Ok(ledger)
            }
            Err(error) if recover && self.running.is_empty() && self.confirmed.is_empty() => {
                let epoch = rand::random::<u64>().max(1);
                let backup = dir.join(format!("durable-prompts-corrupt-{epoch}.json"));
                // Leave the original in place until both the backup and replacement
                // are durable. An old client epoch can never submit to the new ledger.
                fs::hard_link(&path, &backup)?;
                crate::durable::sync_dir(dir)?;
                let ledger = Ledger { epoch, ..Ledger::default() };
                crate::durable::json(&path, &ledger)?;
                tracing::warn!(%error, path = %backup.display(), "preserved unreadable durable prompt ledger");
                Ok(ledger)
            }
            Err(error) => Err(error),
        }
    }

    fn receipt(&self, entry: &Entry) -> Receipt {
        match entry.phase {
            Phase::Queued => Receipt::Queued,
            Phase::Dispatching if self.running.contains(&entry.id) => Receipt::Running,
            Phase::Dispatching | Phase::NeedsReview => Receipt::NeedsReview,
            Phase::Delivered => Receipt::Delivered,
            Phase::Discarded => Receipt::Discarded,
        }
    }
}

pub(crate) struct Request<'a> {
    pub id: &'a str,
    pub session: &'a str,
    pub text: &'a str,
    pub epoch: u64,
    pub revision: u32,
    pub action: Action,
}

fn expired(issued: u64, now: u64) -> bool {
    now.saturating_sub(issued) >= DURABLE_PROMPT_LIFETIME_MS
}

impl Queue {
    fn apply(
        &self, dir: &Path, request: Request<'_>, reply_support: reply_components::Support,
        validate: impl FnOnce() -> Result<()>, save: impl FnOnce(&Path, &Ledger) -> Result<()>,
    ) -> Result<(u64, u32, Receipt)> {
        let Request { id, session, text, epoch, revision, action } = request;
        let mut owner = self.0.lock().unwrap();
        let mut ledger = owner.load(dir, true)?;
        let current_epoch = ledger.epoch;
        let Some(issued) = durable_prompt_issued_at(id) else {
            return Ok((current_epoch, revision, Receipt::Rejected));
        };
        if current_epoch != epoch {
            return Ok((current_epoch, revision, Receipt::Missing));
        }
        if let Some(entry) = ledger.entries.iter_mut().find(|entry| entry.id == id) {
            if entry.session != session
                || matches!(action, Action::Live | Action::Submit) && entry.digest != digest(text)
            {
                return Ok((epoch, revision, Receipt::Rejected));
            }
            // A rename may have succeeded before its directory sync failed.
            crate::durable::sync_dir(dir)?;
            let state = owner.receipt(entry);
            if entry.revision == revision {
                match (action, state) {
                    (Action::Retry, Receipt::NeedsReview) if validate().is_ok() => {
                        entry.phase = Phase::Queued;
                    }
                    (Action::Discard, Receipt::Queued | Receipt::NeedsReview) => {
                        entry.phase = Phase::Discarded;
                        entry.text.clear();
                    }
                    _ => return Ok((epoch, entry.revision, state)),
                }
                entry.revision += 1;
                let result = (epoch, entry.revision, owner.receipt(entry));
                save(&dir.join(FILE), &ledger)?;
                self.1.send_replace(());
                return Ok(result);
            }
            return Ok((epoch, entry.revision, state));
        }

        let now = durable_prompt_now();
        if matches!(action, Action::Check | Action::Retry) || issued <= ledger.retired_through || expired(issued, now) {
            return Ok((epoch, revision, Receipt::Missing));
        }
        if issued > now + DURABLE_PROMPT_CLOCK_SKEW_MS || revision != 0 {
            return Ok((epoch, revision, Receipt::Rejected));
        }
        ledger.retired_through = ledger.retired_through.max(now.saturating_sub(DURABLE_PROMPT_LIFETIME_MS));
        if ledger.entries.len() >= MAX_ENTRIES {
            let mut terminal_times: Vec<_> = ledger.entries.iter()
                .filter(|entry| entry.phase.terminal())
                .filter_map(|entry| durable_prompt_issued_at(&entry.id))
                .filter(|terminal| *terminal < issued)
                .collect();
            terminal_times.sort_unstable();
            if let Some(&cutoff) = terminal_times.iter().take(TERMINAL_COMPACTION_BATCH).next_back() {
                ledger.retired_through = ledger.retired_through.max(cutoff);
            }
        }
        ledger.entries.retain(|entry| !entry.phase.terminal()
            || durable_prompt_issued_at(&entry.id).is_some_and(|issued| issued > ledger.retired_through));
        let discard = action == Action::Discard;
        if !discard && validate().is_err() {
            return Ok((epoch, revision, Receipt::Rejected));
        }
        let pending_bytes = ledger.entries.iter().map(|entry| entry.text.len()).sum::<usize>();
        let pending = ledger.entries.iter().filter(|entry| !entry.phase.terminal()).count();
        if ledger.entries.len() >= MAX_ENTRIES || !discard
            && (pending >= MAX_PENDING_ENTRIES || pending_bytes + text.len() > MAX_PENDING_BYTES)
        {
            return Ok((epoch, revision, Receipt::Full));
        }
        // A discard can overtake the first receipt. Keep a tombstone so a
        // delayed submission of the same ID cannot revive that input.
        ledger.entries.push(Entry {
            id: id.into(), session: session.into(), revision: u32::from(discard),
            digest: digest(text), text: if discard { String::new() } else { text.into() },
            reply_support, phase: if discard { Phase::Discarded } else { Phase::Queued },
        });
        save(&dir.join(FILE), &ledger)?;
        self.1.send_replace(());
        Ok((epoch, u32::from(discard), if discard { Receipt::Discarded } else { Receipt::Queued }))
    }

    pub(crate) fn recover_handoffs(&self, dir: &Path, records: &[crate::self_update::drain::Record]) -> Result<()> {
        use crate::self_update::drain::Work;
        let handed_off: HashSet<_> = records.iter().filter_map(|record| {
            let id = record.id.strip_prefix(HANDOFF_ITEM)?;
            matches!(record.work, Work::Claude(_) | Work::Prompt { .. }).then_some((record.session.as_str(), id))
        }).collect();
        if handed_off.is_empty() || !dir.join(FILE).try_exists()? {
            return Ok(());
        }
        let mut owner = self.0.lock().unwrap();
        let ledger = owner.load(dir, false)?;
        let recovered: Vec<_> = ledger.entries.into_iter().filter(|entry| {
            // Only live revision zero can use this handoff ID. A later
            // manual retry must obtain its own delivery confirmation.
            entry.revision == 0 && matches!(entry.phase, Phase::Dispatching | Phase::NeedsReview)
                && !owner.running.contains(&entry.id)
                && handed_off.contains(&(entry.session.as_str(), entry.id.as_str()))
        }).map(|entry| entry.id).collect();
        if !recovered.is_empty() {
            owner.confirmed.extend(recovered);
            owner.load(dir, false)?;
            self.1.send_replace(());
        }
        Ok(())
    }

    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<()> {
        self.1.subscribe()
    }

    pub(crate) fn epoch(&self, dir: &Path) -> Result<u64> {
        if !dir.join(FILE).try_exists()? {
            return Ok(0);
        }
        Ok(self.0.lock().unwrap().load(dir, true)?.epoch)
    }

    pub(crate) fn snapshot(&self, dir: &Path) -> Result<(u64, Vec<DurablePromptRecord>)> {
        if !dir.join(FILE).try_exists()? {
            return Ok((0, Vec::new()));
        }
        let mut owner = self.0.lock().unwrap();
        let ledger = owner.load(dir, true)?;
        let records = ledger.entries.into_iter().filter(|entry| !entry.phase.terminal()).map(|entry| {
            let state = owner.receipt(&entry);
            DurablePromptRecord {
                id: entry.id, session: entry.session, text: entry.text, revision: entry.revision, state,
            }
        }).collect();
        Ok((ledger.epoch, records))
    }

    fn heads(&self, dir: &Path) -> Result<Vec<Entry>> {
        if !dir.join(FILE).try_exists()? {
            return Ok(Vec::new());
        }
        let ledger = self.0.lock().unwrap().load(dir, false)?;
        let mut seen = HashSet::new();
        Ok(ledger.entries.into_iter().filter(|entry| {
            !entry.phase.terminal() && seen.insert(entry.session.clone())
                && matches!(entry.phase, Phase::Queued)
        }).collect())
    }

    pub(crate) fn blocks_legacy(&self, dir: &Path, session: &str) -> bool {
        if !dir.join(FILE).exists() {
            return false;
        }
        let mut owner = self.0.lock().unwrap();
        match owner.load(dir, false) {
            Ok(ledger) => ledger.entries.iter().any(|entry| {
                entry.session == session && !entry.phase.terminal()
                    && !owner.running.contains(&entry.id)
            }),
            Err(error) => {
                // The durable health event surfaces the fault. Ordinary chat
                // can continue independently of a damaged durable ledger.
                tracing::warn!(%error, "could not read durable prompt ledger");
                false
            }
        }
    }

    fn claim(&self, dir: &Path, id: &str) -> Result<()> {
        let mut owner = self.0.lock().unwrap();
        let mut ledger = owner.load(dir, false)?;
        let entry = ledger.entries.iter_mut().find(|entry| entry.id == id)
            .ok_or_else(|| anyhow::anyhow!("Durable prompt disappeared"))?;
        ensure!(matches!(entry.phase, Phase::Queued), "Durable prompt was already claimed");
        entry.phase = Phase::Dispatching;
        crate::durable::json(&dir.join(FILE), &ledger)?;
        owner.running.insert(id.into());
        self.1.send_replace(());
        Ok(())
    }

    fn finish(&self, dir: &Path, id: &str, delivered: bool) {
        self.finish_with(dir, id, delivered, crate::durable::json);
    }

    fn finish_with(&self, dir: &Path, id: &str, delivered: bool, save: impl FnOnce(&Path, &Ledger) -> Result<()>) {
        let mut owner = self.0.lock().unwrap();
        if !owner.running.remove(id) {
            return;
        }
        let result = (|| {
            let mut ledger = owner.load(dir, false)?;
            let entry = ledger.entries.iter_mut().find(|entry| entry.id == id)
                .ok_or_else(|| anyhow::anyhow!("Durable prompt disappeared"))?;
            if delivered {
                entry.phase = Phase::Delivered;
                entry.text.clear();
            } else {
                entry.phase = Phase::NeedsReview;
            }
            save(&dir.join(FILE), &ledger)
        })();
        if let Err(error) = result {
            if delivered {
                owner.confirmed.insert(id.into());
            }
            tracing::error!(%error, %id, "could not save durable prompt outcome");
        }
        self.1.send_replace(());
    }
}

const HANDOFF_ITEM: &str = "user:durable-handoff:";

pub(crate) fn handoff_id(id: &str) -> String {
    format!("{HANDOFF_ITEM}{id}")
}

pub(crate) fn is_handoff(item: &str) -> bool {
    item.starts_with(HANDOFF_ITEM)
}

pub(crate) fn snapshot(app: &Workspace) -> Result<(u64, Vec<DurablePromptRecord>)> {
    // A fault in the older handoff journal must not hide the outbox itself.
    let _ = recover_handoffs(app);
    app.durable_prompts.snapshot(&app.state_dir)
}

fn recover_handoffs(app: &Workspace) -> Result<()> {
    let records = app.drain.records(&app.state_dir)?;
    app.durable_prompts.recover_handoffs(&app.state_dir, &records)
}

fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

pub(crate) fn finish(app: &Workspace, id: &str, delivered: bool) {
    // Delivery follows the backend acknowledgement or durable handoff.
    // A transcript checkpoint may be busy or fail for another thread.
    app.durable_prompts.finish(&app.state_dir, id, delivered);
}

pub(crate) enum ClaudeDelivery {
    Live(String),
    Replay(String),
}

pub(crate) struct LiveClaim<'a> {
    app: &'a Workspace,
    id: &'a str,
    deferred: bool,
    _admission: Option<crate::self_update::Admission>,
}

impl LiveClaim<'_> {
    pub(crate) fn id(&self) -> &str {
        self.id
    }

    pub(crate) fn defer(&mut self) {
        self.deferred = true;
    }

    pub(crate) fn failed(self) -> Receipt {
        let id = self.id;
        let app = self.app;
        drop(self);
        let mut owner = app.durable_prompts.0.lock().unwrap();
        if owner.confirmed.contains(id) {
            return Receipt::Delivered;
        }
        owner.load(&app.state_dir, false).ok()
            .and_then(|ledger| ledger.entries.into_iter().find(|entry| entry.id == id))
            .map_or(Receipt::NeedsReview, |entry| owner.receipt(&entry))
    }

    pub(crate) fn delivered(self) -> Receipt {
        if self.deferred {
            return Receipt::Running;
        }
        finish(self.app, self.id, true);
        Receipt::Delivered
    }
}

impl Drop for LiveClaim<'_> {
    fn drop(&mut self) {
        // A spawned backend turn owns the outcome after the handoff.
        if !self.deferred {
            self.app.durable_prompts.finish(&self.app.state_dir, self.id, false);
        }
    }
}

pub(crate) async fn receive<'a>(
    app: &'a Workspace, request: Request<'a>, reply_support: reply_components::Support,
) -> Result<((u64, u32, Receipt), Option<LiveClaim<'a>>)> {
    let _serial = app.prompt_start.lock().await;
    let Request { id, session, text, action, .. } = request;
    let mut new = false;
    let save = || {
        if matches!(action, Action::Retry | Action::Discard) {
            recover_handoffs(app)?;
        }
        app.durable_prompts.apply(&app.state_dir, request, reply_support, || {
            ensure!(!text.trim().is_empty() && text.len() <= DURABLE_PROMPT_TEXT_LIMIT);
            ensure!(matches!(crate::commands::parse(text), crate::commands::Input::Prompt(_)));
            ensure!(action == Action::Live || !app.issue_threads.intake_turn(session));
            ensure!(app.hub.read_threads(|store| store.is_live(session)));
            Ok(())
        }, |path, ledger| {
            crate::durable::json(path, ledger)?;
            new = true;
            Ok(())
        })
    };
    let result = match app.update() {
        Some(update) => update.hold_durable_prompt(save),
        None => save(),
    }?;
    let claim = if new && action == Action::Live && result.2 == Receipt::Queued
        && app.durable_prompts.heads(&app.state_dir)?.iter().any(|entry| entry.id == id)
    {
        match app.admit_work("Live durable prompt") {
            Ok(admission) => {
                app.durable_prompts.claim(&app.state_dir, id)?;
                Some(LiveClaim { app, id, deferred: false, _admission: admission })
            }
            Err(_) => None,
        }
    } else {
        None
    };
    Ok((result, claim))
}

/// Called while holding prompt_start and normal mutation admission.
pub(crate) async fn replay(app: &std::sync::Arc<Workspace>, legacy: &HashSet<String>) {
    let Ok(heads) = app.durable_prompts.heads(&app.state_dir) else { return };
    for entry in heads {
        let session = &entry.session;
        if legacy.contains(session) || app.hub.thread_active(session)
            || app.hub.partner_handoff_pending(session) || app.issue_threads.intake_turn(session)
        {
            continue;
        }
        let settings = app.prepare_partner_turn_settings(session).await;
        let backend = fuzukue_proto::AgentBackend::for_model(settings.model.as_deref());
        if app.usage.blocked(backend.usage_key()).is_some() {
            continue;
        }
        if let Err(error) = app.durable_prompts.claim(&app.state_dir, &entry.id) {
            tracing::warn!(%error, id = %entry.id, "could not reserve durable prompt");
            continue;
        }
        match dispatch(app, &entry, settings, backend).await {
            Ok(true) => {}
            Ok(false) => finish(app, &entry.id, true),
            Err(error) => {
                tracing::warn!(%error, id = %entry.id, "durable prompt needs review");
                finish(app, &entry.id, false);
            }
        }
    }
}

async fn dispatch(
    app: &std::sync::Arc<Workspace>, entry: &Entry, settings: fuzukue_proto::ChatSettings,
    backend: fuzukue_proto::AgentBackend,
) -> Result<bool> {
    let session = &entry.session;
    ensure!(app.hub.read_threads(|store| store.is_live(session)), "The target thread is closed or missing");
    let crate::commands::Input::Prompt(text) = crate::commands::parse(&entry.text) else {
        anyhow::bail!("Commands require a live prompt");
    };
    if crate::memory::user_confirmation(app, session, text).await? {
        return Ok(false);
    }
    crate::planner::wake_goal(app, session)?;
    let event = Some(ServerEvent::UserPrompt {
        session: session.clone(), item: format!("user:durable:{}:{}", entry.id, entry.revision), text: text.into(),
        paths: Vec::new(), to_worker: false,
    });
    let prompt = reply_components::guide(text.into(),
        entry.reply_support != reply_components::Support::Markdown,
        entry.reply_support == reply_components::Support::Interactions);
    if backend == fuzukue_proto::AgentBackend::Codex {
        crate::run_codex_with_images(app, session.clone(), settings, prompt, event, Vec::new(),
            crate::TurnKind::UserConversation, None, crate::preferences::Inheritance::Desk, Some(entry.id.clone())).await?;
        Ok(true)
    } else {
        crate::prompt_claude_turn(app, session, prompt, event, Vec::new(), crate::TurnKind::UserConversation,
            None, None, false, crate::preferences::Inheritance::Desk, Some(ClaudeDelivery::Replay(entry.id.clone()))).await
    }
}
