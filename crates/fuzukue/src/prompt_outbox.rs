//! Messages saved locally while ordinary chat input is paused.

use std::collections::{HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use fuzukue_proto::{
    durable_prompt_issued_at, durable_prompt_now, ClientMsg, DurablePromptAction as Action,
    DurablePromptRecord, DurablePromptState as Receipt,
};
use serde::{Deserialize, Serialize};

const CAPACITY: usize = 256;
const TERMINAL_CAPACITY: usize = 2 * CAPACITY;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Entry {
    pub id: String,
    pub server: String,
    pub workspace: String,
    pub session: String,
    pub text: String,
    pub receipt: Option<Receipt>,
    pub resolution: Option<Action>,
    #[serde(default)]
    pub live: bool,
    epoch: Option<u64>,
    revision: u32,
}

impl Entry {
    fn action(&self) -> Option<Action> {
        self.resolution.or(match self.receipt {
            None => Some(Action::Submit),
            Some(Receipt::Queued | Receipt::Running | Receipt::NeedsReview | Receipt::Missing
                | Receipt::Full | Receipt::Rejected) => Some(Action::Check),
            _ => None,
        })
    }

    pub fn can_retry(&self) -> bool {
        self.resolution.is_none() && matches!(self.receipt,
            Some(Receipt::NeedsReview | Receipt::Missing | Receipt::Full | Receipt::Rejected))
    }

    pub fn can_discard(&self) -> bool {
        self.resolution.is_none() && self.receipt != Some(Receipt::Running)
    }

    fn request(&self, action: Action) -> Option<ClientMsg> {
        Some(ClientMsg::InWorkspace {
            id: self.workspace.clone(),
            request: Box::new(ClientMsg::DurablePrompt {
                id: self.id.clone(), session: self.session.clone(),
                text: if action == Action::Check { String::new() } else { self.text.clone() },
                revision: self.revision, epoch: self.epoch?, action,
            }),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Terminal {
    server: String,
    workspace: String,
    id: String,
}

#[derive(Serialize, Deserialize)]
struct Ledger {
    version: u32,
    entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "VecDeque::is_empty")]
    terminals: VecDeque<Terminal>,
}

impl Default for Ledger {
    fn default() -> Self {
        Self { version: 1, entries: Vec::new(), terminals: VecDeque::new() }
    }
}

#[derive(Debug)]
pub(super) struct Full;

impl std::fmt::Display for Full {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "local outbox capacity exceeded")
    }
}

impl std::error::Error for Full {}

#[derive(Clone)]
pub(super) struct Outbox(PathBuf);

#[cfg(test)]
mod tests;

impl Outbox {
    pub fn new(settings_path: &Path) -> Self {
        Self(settings_path.with_file_name("prompt-outbox-v1"))
    }

    fn path(&self) -> PathBuf {
        self.0.join("entries.json")
    }

    fn lock(&self) -> Result<File> {
        create_directory(&self.0)?;
        let file = OpenOptions::new().create(true).truncate(false).write(true)
            .open(self.0.join("outbox.lock"))?;
        file.lock()?;
        Ok(file)
    }

    fn load(&self) -> Result<Ledger> {
        let ledger: Ledger = match fs::read(self.path()) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Ledger::default()),
            Err(error) => return Err(error.into()),
        };
        let mut seen = HashSet::new();
        ensure!(ledger.version == 1 && ledger.entries.len() <= CAPACITY && ledger.terminals.len() <= TERMINAL_CAPACITY
            && ledger.entries.iter().all(|entry| durable_prompt_issued_at(&entry.id).is_some()
                && seen.insert((&entry.server, &entry.workspace, &entry.id))),
            "Invalid local outbox");
        Ok(ledger)
    }

    pub fn entries(&self) -> Result<Vec<Entry>> {
        Ok(self.load()?.entries)
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub fn seed_shot(&self, server: &str, workspace: &str, session: &str) -> Result<()> {
        let _lock = self.lock()?;
        let make = |index: u32, server: &str, text: &str, receipt: Option<Receipt>| Entry {
            id: format!("000000000001700080000000{index:08x}"),
            server: server.into(), workspace: workspace.into(),
            session: session.into(), text: text.into(), receipt,
            epoch: receipt.map(|_| 0), revision: 0, resolution: None, live: false,
        };
        let ledger = Ledger {
            entries: vec![
                make(1, server, "Check the draft assumptions before running the next example.\nKeep the scope to the synthetic fixture.", Some(Receipt::NeedsReview)),
                make(2, server, "Then compare the two examples.", None),
                make(3, "previous-connection", "Saved before changing the connection settings.", None),
            ],
            ..Ledger::default()
        };
        save(&self.path(), &ledger)
    }

    pub fn recover(&self) -> Result<()> {
        let _lock = self.lock()?;
        if self.load().is_ok() {
            return Ok(());
        }
        let path = self.path();
        let backup = self.0.join(format!("corrupt-{}.json", new_id()));
        fs::hard_link(&path, &backup)?;
        sync_parent(&path)?;
        save(&path, &Ledger::default())?;
        eprintln!("Preserved unreadable outbox at {}", backup.display());
        Ok(())
    }

    pub fn save(&self, server: String, workspace: String, session: String, text: String) -> Result<()> {
        self.insert(server, workspace, session, text, None).map(|_| ())
    }

    pub fn insert(&self, server: String, workspace: String, session: String, text: String, epoch: Option<u64>) -> Result<Option<ClientMsg>> {
        let _lock = self.lock()?;
        let mut ledger = self.load()?;
        if ledger.entries.len() >= CAPACITY {
            return Err(Full.into());
        }
        let entry = Entry {
            id: new_id(), server, workspace, session, text, receipt: None, epoch,
            revision: 0, resolution: None, live: epoch.is_some(),
        };
        let live = entry.request(Action::Live);
        ledger.entries.push(entry);
        save(&self.path(), &ledger)?;
        Ok(live)
    }

    pub fn permits_live(&self, server: &str, workspace: &str, id: &str) -> Result<bool> {
        Ok(self.load()?.entries.iter().any(|entry| entry.server == server
            && entry.workspace == workspace && entry.id == id && entry.live
            && entry.action() == Some(Action::Submit)))
    }

    pub fn pending(&self, server: &str, workspace: &str, epoch: u64) -> Result<Vec<ClientMsg>> {
        if !self.path().try_exists()? {
            return Ok(Vec::new());
        }
        let _lock = self.lock()?;
        let mut ledger = self.load()?;
        let mut seen = HashSet::new();
        let mut requests = Vec::new();
        let mut changed = false;
        for entry in &mut ledger.entries {
            if entry.server != server || entry.workspace != workspace {
                continue;
            }
            // Only submissions and retries must wait for the head. A check can
            // clear a delivered entry even while an earlier one needs review.
            let head = seen.insert(entry.session.clone());
            let action = match entry.action() {
                Some(action) if head || matches!(action, Action::Check | Action::Discard) => action,
                Some(Action::Retry) => Action::Check,
                // A live request can already have crossed the wire while an
                // earlier local entry was awaiting its receipt.
                Some(Action::Submit) if entry.live => Action::Check,
                _ => continue,
            };
            if entry.epoch.is_none() {
                entry.epoch = Some(epoch);
                changed = true;
            }
            // Give the connection's ordered live send a chance before
            // recovering a missed send as an ordinary queued input.
            if entry.live && action == Action::Submit
                && durable_prompt_issued_at(&entry.id).is_some_and(|at| durable_prompt_now().saturating_sub(at) < 1_000)
            {
                continue;
            }
            requests.extend(entry.request(action));
        }
        let path = self.path();
        if changed {
            save(&path, &ledger)?;
        } else if !requests.is_empty() {
            sync_parent(&path)?;
        }
        Ok(requests)
    }

    pub fn resolve(&self, selected: &Entry, action: Action, foreign: bool) -> Result<()> {
        let _lock = self.lock()?;
        let mut ledger = self.load()?;
        let Some(index) = ledger.entries.iter().position(|entry| entry.id == selected.id
            && entry.server == selected.server && entry.workspace == selected.workspace
            && entry.epoch == selected.epoch && entry.revision == selected.revision
            && entry.receipt == selected.receipt && entry.resolution == selected.resolution)
        else {
            return Ok(());
        };
        let entry = &mut ledger.entries[index];
        let missing = entry.receipt == Some(Receipt::Missing);
        match action {
            Action::Discard if foreign || entry.can_discard() => {
                if foreign || missing || entry.epoch.is_none() {
                    ledger.entries.remove(index);
                } else {
                    entry.resolution = Some(Action::Discard);
                }
            }
            Action::Retry if !foreign && entry.can_retry() => {
                if missing || entry.receipt == Some(Receipt::NeedsReview) {
                    entry.resolution = Some(Action::Retry);
                } else {
                    // Reuse the ID: another open window may have obtained a
                    // different result after the rejection or capacity error.
                    entry.receipt = None;
                }
            }
            _ => return Ok(()),
        }
        save(&self.path(), &ledger)
    }

    pub fn merge(&self, server: &str, workspace: &str, epoch: u64, records: Vec<DurablePromptRecord>) -> Result<bool> {
        if records.is_empty() {
            return Ok(false);
        }
        let _lock = self.lock()?;
        let mut ledger = self.load()?;
        let mut discovered = Vec::new();
        for DurablePromptRecord { id, session, text, revision, state } in records {
            if matches!(state, Receipt::Delivered | Receipt::Discarded)
                || ledger.terminals.iter().any(|entry| entry.server == server && entry.workspace == workspace && entry.id == id)
                || ledger.entries.iter().any(|entry| entry.server == server && entry.workspace == workspace && entry.id == id)
            {
                continue;
            }
            discovered.push(Entry {
                id, server: server.into(), workspace: workspace.into(), session, text, receipt: Some(state),
                epoch: Some(epoch), revision, resolution: None, live: false,
            });
        }
        let room = CAPACITY.saturating_sub(ledger.entries.len());
        let exceeds_capacity = discovered.len() > room;
        if room == 0 && exceeds_capacity {
            return Err(Full.into());
        }
        discovered.truncate(room);
        if discovered.is_empty() {
            return Ok(false);
        }
        // Accepted server inputs precede local-only input for the same thread.
        discovered.append(&mut ledger.entries);
        ledger.entries = discovered;
        save(&self.path(), &ledger)?;
        if exceeds_capacity {
            return Err(Full.into());
        }
        Ok(true)
    }

    pub fn receipt(
        &self, server: &str, workspace: &str, id: &str, action: Action, requested: u32,
        revision: u32, receipt: Receipt,
    ) -> Result<bool> {
        let _lock = self.lock()?;
        let mut ledger = self.load()?;
        let Some(index) = ledger.entries.iter().position(|entry| {
            entry.id == id && entry.server == server && entry.workspace == workspace
        }) else {
            return Ok(false);
        };
        let entry = &mut ledger.entries[index];
        let expected = if action == Action::Live { Action::Submit } else { action };
        // A terminal receipt identifies the message independently of the
        // request that obtained it. It can arrive after a check or decision.
        let terminal = matches!(receipt, Receipt::Delivered | Receipt::Discarded);
        let current = entry.action();
        let check_found_live = action == Action::Check && current == Some(Action::Submit) && entry.live
            && matches!(receipt, Receipt::Queued | Receipt::Running | Receipt::NeedsReview);
        if revision < entry.revision || revision < requested || (!terminal && (entry.revision != requested
            || (current != Some(expected) && !check_found_live)
            || (revision == requested && entry.receipt == Some(receipt) && entry.resolution.is_none())
            || (action == Action::Check && receipt == Receipt::Missing
                && matches!(entry.receipt, Some(Receipt::Full | Receipt::Rejected)))))
        {
            return Ok(false);
        }
        if terminal {
            // Another window can receive a snapshot taken before this receipt.
            let entry = ledger.entries.remove(index);
            if ledger.terminals.len() == TERMINAL_CAPACITY {
                ledger.terminals.pop_front();
            }
            ledger.terminals.push_back(Terminal { server: entry.server, workspace: entry.workspace, id: entry.id });
        } else if receipt == Receipt::Missing && action == Action::Discard {
            ledger.entries.remove(index);
        } else if receipt == Receipt::Missing && action == Action::Retry && entry.receipt == Some(Receipt::Missing) {
            // Check the old ID on the server before issuing a replacement.
            entry.id = new_id();
            entry.epoch = None;
            entry.revision = 0;
            entry.receipt = None;
            entry.resolution = None;
            entry.live = false;
        } else {
            // A transient lack of room for a discard tombstone does not prove
            // the original submit was rejected. Keep its cancellation intent.
            if receipt == Receipt::Full && action == Action::Discard {
                return Ok(false);
            }
            entry.receipt = Some(receipt);
            entry.revision = revision;
            entry.resolution = None;
        }
        save(&self.path(), &ledger)?;
        Ok(true)
    }
}

fn new_id() -> String {
    let mut bytes = rand::random::<u128>().to_be_bytes();
    bytes[..6].copy_from_slice(&durable_prompt_now().to_be_bytes()[2..]);
    bytes[6] = (bytes[6] & 0x0f) | 0x70;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!("{:032x}", u128::from_be_bytes(bytes))
}

fn create_directory(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    let parent = path.parent().filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    create_directory(parent)?;
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => {}
        Err(error) => return Err(error),
    }
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}

fn save(path: &Path, ledger: &Ledger) -> Result<()> {
    let parent = path.parent().context("Missing outbox directory")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(temp.as_file_mut(), ledger)?;
    temp.as_file().sync_all()?;
    publish(temp, path)?;
    sync_parent(path)
}

fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        let parent = path.parent().context("Missing outbox directory")?;
        File::open(parent)?.sync_all()?;
        let settings = parent.parent().filter(|path| !path.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        File::open(settings)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(not(windows))]
fn publish(temp: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    temp.persist(path).map(|_| ()).map_err(|error| error.error)
}

#[cfg(windows)]
fn publish(temp: tempfile::NamedTempFile, path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }

    let temp = temp.into_temp_path();
    let from: Vec<_> = temp.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    const REPLACE_EXISTING: u32 = 1;
    const WRITE_THROUGH: u32 = 8;
    // Both names are in the same directory and live through the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), REPLACE_EXISTING | WRITE_THROUGH) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
