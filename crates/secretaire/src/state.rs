//! サーバーを再起動しても続けられるように、プロジェクトごとの状態をディスクに置く。
//! 置き場所: `$XDG_STATE_HOME/fuzukue/<プロジェクトのパスを平らにした名前>/`
//! （既定は `~/.local/state/fuzukue/...`）。プロジェクトのリポジトリは汚さない。
//!
//! - `thread-timeline.jsonl`: タイムラインのイベント（Envelope）を 1 行ずつ
//! - `thread-sessions.json`: 会話 → { Claude のセッション ID, 作業ディレクトリ, チャット設定 }

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(test)]
use std::io::BufRead;
use std::path::{Path, PathBuf};

use fuzukue_proto::Envelope;
use crate::threads::payloads::Refs;
use serde::{Deserialize, Serialize};

#[path = "timeline_index.rs"]
mod timeline;
pub(crate) use timeline::{BACKLOG, BACKLOG_BYTES, Timeline};

const LEGACY_TIMELINE: &str = "timeline.jsonl";
const TIMELINE: &str = "thread-timeline.jsonl";
const SESSIONS: &str = "thread-sessions.json";

#[derive(PartialEq, Eq)]
pub(crate) struct TimelineStamp([Option<JournalStamp>; 2]);

#[derive(PartialEq, Eq)]
struct JournalStamp {
    device: u64,
    inode: u64,
    bytes: u64,
    modified: std::time::SystemTime,
    changed: (i64, i64),
}

impl TimelineStamp {
    pub(crate) fn read(dir: &Path) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;

        fn journal(path: &Path) -> Option<Option<JournalStamp>> {
            let info = match std::fs::symlink_metadata(path) {
                Ok(info) if info.is_file() => info,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(None),
                _ => return None,
            };
            Some(Some(JournalStamp {
                device: info.dev(),
                inode: info.ino(),
                bytes: info.len(),
                modified: info.modified().ok()?,
                changed: (info.ctime(), info.ctime_nsec()),
            }))
        }

        let files = [journal(&dir.join(LEGACY_TIMELINE))?, journal(&dir.join(TIMELINE))?];
        let bytes = files.iter().flatten().fold(0_u64, |total, file| total.saturating_add(file.bytes));
        (bytes <= 128 * 1024 * 1024).then_some(Self(files))
    }
}

pub fn root() -> PathBuf {
    let base = fuzukue_proto::compat::state_home();
    #[cfg(test)]
    fuzukue_proto::compat::assert_test_user_dir(&base);
    let legacy = base.join(fuzukue_proto::compat::LEGACY_APP_DIR);
    if crate::self_update::legacy_handoff() && legacy.is_dir() {
        // The old supervisor still owns its lock, health marker, and version pointers here.
        return legacy;
    }
    let current = fuzukue_proto::compat::user_dir(&base);
    if current != legacy {
        if let Err(error) = crate::self_update::relocate_build_links(&legacy, &current) {
            eprintln!("Could not relocate server build pointers: {error:#}");
        }
    }
    current
}

pub fn config_dir() -> Option<PathBuf> {
    let base = fuzukue_proto::compat::config_home()?;
    #[cfg(test)]
    fuzukue_proto::compat::assert_test_user_dir(&base);
    let legacy = base.join(fuzukue_proto::compat::LEGACY_APP_DIR);
    if crate::self_update::legacy_handoff() && legacy.is_dir() {
        Some(legacy)
    } else {
        Some(fuzukue_proto::compat::user_dir(&base))
    }
}

pub fn config_file(path: PathBuf) -> PathBuf {
    let Some(base) = fuzukue_proto::compat::config_home() else { return path };
    #[cfg(test)]
    fuzukue_proto::compat::assert_test_user_dir(&base);
    let old = base.join(fuzukue_proto::compat::LEGACY_APP_DIR);
    match path.strip_prefix(old) {
        Ok(relative) => config_dir().map(|dir| dir.join(relative)).unwrap_or(path),
        Err(_) => path,
    }
}

pub fn dir_for(project: &Path) -> PathBuf {
    let flat: String = project.to_string_lossy().trim_start_matches('/').replace('/', "%");
    root().join(flat)
}

/// タイムラインの記録を読み戻す（最後の `keep` 件）。
#[cfg(test)]
pub fn load_timeline(dir: &Path, keep: usize) -> Vec<Envelope> {
    let mut out = std::collections::VecDeque::new();
    read_timeline(dir, |env| {
        out.push_back(env);
        if out.len() > keep {
            out.pop_front();
        }
    });
    out.into()
}

/// 旧タイムラインも読み込み、新しいイベントは別ファイルへ追記する。
#[cfg(test)]
pub fn read_timeline(dir: &Path, mut visit: impl FnMut(Envelope)) {
    for name in [LEGACY_TIMELINE, TIMELINE] {
        read_events(&dir.join(name), &mut visit);
    }
}

#[cfg(test)]
fn read_events(path: &Path, mut visit: impl FnMut(Envelope)) {
    let Ok(file) = std::fs::File::open(path) else { return };
    for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
        if let Ok(env) = serde_json::from_str::<Envelope>(&line) {
            visit(env);
        }
    }
}

/// Optional local metadata is ignored by servers that read an ordinary Envelope.
#[derive(Deserialize)]
pub(crate) struct JournalLine {
    #[serde(flatten)]
    pub(crate) envelope: Envelope,
    #[serde(default)]
    pub(crate) tool_payloads: Refs,
}

pub struct TimelineWriter {
    file: std::fs::File,
    timeline: Timeline,
    repair_tail: bool,
    append_failed: bool,
}

impl TimelineWriter {
    #[cfg(test)]
    pub fn open(dir: &Path) -> std::io::Result<Self> {
        Self::open_with(dir, || Timeline::open(dir))
    }

    pub(crate) fn open_with(dir: &Path, timeline: impl FnOnce() -> Timeline) -> std::io::Result<Self> {
        crate::durable::create_dir_all(dir)?;
        let mut file = std::fs::OpenOptions::new().create(true).read(true).append(true).open(dir.join(TIMELINE))?;
        Self::seal_line(&mut file)?;
        file.sync_all()?;
        crate::durable::sync_dir(dir)?;
        Ok(Self { file, timeline: timeline(), repair_tail: false, append_failed: false })
    }

    fn seal_line(file: &mut std::fs::File) -> std::io::Result<u64> {
        let len = file.seek(SeekFrom::End(0))?;
        if len > 0 {
            let mut last = [0];
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
            if last[0] != b'\n' {
                // Preserve an interrupted record verbatim and keep later records readable.
                file.write_all(b"\n")?;
                return Ok(len + 1);
            }
        }
        Ok(len)
    }

    pub(crate) fn timeline(&self) -> Timeline {
        self.timeline.clone()
    }

    pub(crate) fn appends_synced(&self) -> bool {
        !self.append_failed
    }

    pub(crate) fn last_record(&mut self, len: u64) -> Option<crate::threads::payloads::Record> {
        if self.repair_tail { return None; }
        Some(crate::threads::payloads::Record {
            offset: self.file.stream_position().ok()?.checked_sub(len)?,
            len: usize::try_from(len).ok()?,
            file: std::sync::Arc::new(self.file.try_clone().ok()?),
        })
    }

    #[cfg(test)]
    pub(crate) fn disable_writes(&mut self, dir: &Path) -> std::io::Result<()> {
        self.file = std::fs::File::open(dir.join(TIMELINE))?;
        Ok(())
    }

    #[cfg(test)]
    pub fn append(&mut self, env: &Envelope) -> u64 {
        self.append_with_payloads(env, &Refs::default())
    }

    pub(crate) fn append_with_payloads(&mut self, env: &Envelope, refs: &Refs) -> u64 {
        #[derive(Serialize)]
        struct Line<'a> {
            #[serde(flatten)]
            envelope: &'a Envelope,
            #[serde(skip_serializing_if = "Refs::is_empty")]
            tool_payloads: &'a Refs,
        }
        let mut line = serde_json::to_vec(&Line { envelope: env, tool_payloads: refs })
            .expect("serializable timeline envelope");
        line.push(b'\n');
        let len = line.len() as u64;
        use crate::threads::timing::{WriteKind, WriteVolume};
        let volume = WriteVolume::new(WriteKind::Journal);
        let result = (|| -> std::io::Result<()> {
            if self.repair_tail {
                Self::seal_line(&mut self.file)?;
            }
            self.file.write_all(&line)?;
            volume.bytes(len);
            volume.sync(|| self.file.sync_data())?;
            let end = self.file.stream_position()?;
            self.timeline.record_append(end - len, end, env);
            Ok(())
        })();
        volume.finish(result.is_ok());
        self.repair_tail = result.is_err();
        if let Err(error) = result {
            self.append_failed = true;
            tracing::error!(%error, seq=env.seq, "could not append timeline event");
        }
        len
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionRecord {
    #[serde(default)]
    pub chat_settings: fuzukue_proto::ChatSettings,
    /// Claude Code のセッション ID（`--resume` に渡す）
    pub claude_session_id: Option<String>,
    pub codex_thread_id: Option<String>,
    #[serde(default)]
    pub last_partner_codex: bool,
    /// Paper keys and inheritance markers for queued and resumed front-desk turns.
    #[serde(default, skip_serializing_if = "crate::preferences::DeskSelection::is_empty")]
    pub(crate) desk_preferences: crate::preferences::DeskSelection,
    /// A command reset the backend. Start from the seed, if any, on the first turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh_context: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_seed: Option<String>,
    /// Backend sessions replaced by a local command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_sessions: Vec<PreviousSession>,
    /// 作業ディレクトリ（Issue の worktree など）。なければプロジェクト
    pub dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviousSession {
    pub backend: fuzukue_proto::AgentBackend,
    pub id: String,
}

pub fn load_sessions(dir: &Path) -> BTreeMap<String, SessionRecord> {
    fn read(dir: &Path, name: &str) -> BTreeMap<String, SessionRecord> {
        std::fs::read_to_string(dir.join(name)).ok()
            .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    let mut records = read(dir, "sessions.json");
    records.extend(read(dir, SESSIONS));
    records
}

pub fn legacy_timeline_timestamp(dir: &Path) -> Option<i64> {
    let modified = std::fs::metadata(dir.join(LEGACY_TIMELINE)).ok()?.modified().ok()?;
    Some(chrono::DateTime::<chrono::Utc>::from(modified).timestamp_millis())
}

pub fn save_sessions(dir: &Path, sessions: &BTreeMap<String, SessionRecord>) {
    let _ = save_sessions_checked(dir, sessions);
}

pub fn save_sessions_checked(dir: &Path, sessions: &BTreeMap<String, SessionRecord>) -> anyhow::Result<()> {
    crate::durable::json(&dir.join(SESSIONS), sessions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_proto::ServerEvent;

    #[test]
    fn timeline_roundtrip_keeps_tail() {
        let dir = std::env::temp_dir().join(format!("fuzukue-state-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut w = TimelineWriter::open(&dir).unwrap();
        for seq in 1..=5 {
            w.append(&Envelope { workspace: None, seq, event: ServerEvent::FileChanged { path: seq.to_string() } });
        }
        let back = load_timeline(&dir, 3);
        assert_eq!(back.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![3, 4, 5]);
    }
}

#[derive(Default, Deserialize)]
struct ModelConfig {
    #[serde(default)]
    models: ModelDefaults,
}

#[derive(Default, Deserialize)]
struct ModelDefaults {
    front_desk: Option<fuzukue_proto::ChatSettings>,
    worker: Option<fuzukue_proto::DelegateSettings>,
}

pub(crate) fn model_defaults(dir: &Path) -> anyhow::Result<(fuzukue_proto::ChatSettings, bool, fuzukue_proto::DelegateSettings, bool)> {
    use anyhow::Context;

    fn optional(path: &Path) -> anyhow::Result<Option<String>> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
        }
    }

    fn config(path: &Path) -> anyhow::Result<ModelDefaults> {
        optional(path)?.map(|text| {
            toml::from_str::<ModelConfig>(&text).map(|file| file.models)
                .with_context(|| format!("read model defaults in {}", path.display()))
        }).transpose().map(Option::unwrap_or_default)
    }

    let global = {
        #[cfg(not(test))]
        { config_dir().map(|path| config(&path.join("fuzukue.toml"))).transpose()?.unwrap_or_default() }
        #[cfg(test)]
        { ModelDefaults::default() }
    };
    let workspace = config(&dir.join("fuzukue.toml"))?;
    let partner = optional(&dir.join("partner-default.json"))?
        .map(|text| serde_json::from_str(&text)).transpose().context("read partner-default.json")?;
    let worker = optional(&dir.join("delegate-settings.json"))?
        .map(|text| serde_json::from_str(&text)).transpose().context("read delegate-settings.json")?;
    let partner = partner.or(workspace.front_desk).or(global.front_desk);
    let partner_configured = partner.is_some();
    let mut partner = partner.unwrap_or_default();
    partner.permission_mode = Default::default();
    let worker = worker.or(workspace.worker).or(global.worker);
    let worker_configured = worker.is_some();
    Ok((partner, partner_configured, worker.unwrap_or_default(), worker_configured))
}

pub fn load_delegate_settings(dir: &Path) -> fuzukue_proto::DelegateSettings {
    std::fs::read(dir.join("delegate-settings.json")).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn save_delegate_settings(dir: &Path, settings: &fuzukue_proto::DelegateSettings) -> anyhow::Result<()> {
    crate::durable::json(&dir.join("delegate-settings.json"), settings)
}

pub(crate) fn load_worker_approval_policy(dir: &Path) -> fuzukue_proto::WorkerApprovalPolicy {
    use fuzukue_proto::WorkerApprovalPolicy;

    #[derive(Deserialize)]
    struct Config {
        #[serde(default)]
        delegate: Delegate,
    }

    #[derive(Default, Deserialize)]
    struct Delegate {
        #[serde(default)]
        worker_approvals: WorkerApprovalPolicy,
    }

    fn read(path: &Path) -> std::io::Result<Vec<u8>> {
        let metadata = std::fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Expected a regular file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Expected a private file"));
            }
        }
        std::fs::read(path)
    }

    match read(&dir.join("worker-approval-policy.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            read(&dir.join("fuzukue.toml")).ok()
                .and_then(|bytes| toml::from_str::<Config>(std::str::from_utf8(&bytes).ok()?).ok())
                .map(|config| config.delegate.worker_approvals)
                .unwrap_or_default()
        }
        Err(_) => WorkerApprovalPolicy::Ask,
    }
}

pub(crate) fn load_permission_default(dir: &Path) -> fuzukue_proto::PermissionMode {
    use fuzukue_proto::PermissionMode;
    match std::fs::read(dir.join("permission-mode.json")) {
        Ok(bytes) => serde_json::from_slice::<PermissionMode>(&bytes).map(PermissionMode::from_legacy_client)
            .unwrap_or(PermissionMode::Plan),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            crate::worker_execution::legacy_permission_default(dir)
        }
        Err(_) => PermissionMode::Plan,
    }
}

pub(crate) fn save_permission_default(dir: &Path, mode: fuzukue_proto::PermissionMode) -> anyhow::Result<()> {
    crate::durable::json(&dir.join("permission-mode.json"), &mode)
}

pub fn load_partner_default(dir: &Path) -> fuzukue_proto::ChatSettings {
    std::fs::read(dir.join("partner-default.json")).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub(crate) fn has_role_settings(dir: &Path) -> bool {
    ["partner-default.json", "delegate-settings.json", "review-settings.json", "agent-settings.json"]
        .into_iter().any(|name| !matches!(dir.join(name).symlink_metadata(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound))
}

pub fn save_partner_default(dir: &Path, settings: &fuzukue_proto::ChatSettings) -> anyhow::Result<()> {
    crate::durable::json(&dir.join("partner-default.json"), settings)
}

pub fn load_review_settings(dir: &Path) -> fuzukue_proto::ReviewSettings {
    std::fs::read(dir.join("review-settings.json")).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

pub fn save_review_settings(dir: &Path, settings: &fuzukue_proto::ReviewSettings) -> anyhow::Result<()> {
    crate::durable::json(&dir.join("review-settings.json"), settings)
}


pub fn load_agent_settings(dir: &Path) -> fuzukue_proto::AgentSettings {
    let path = dir.join("agent-settings.json");
    match std::fs::read(&path).map_err(anyhow::Error::from).and_then(|bytes| {
        serde_json::from_slice(&bytes).map_err(anyhow::Error::from)
    }) {
        Ok(settings) => settings,
        Err(error) => {
            if !error.downcast_ref::<std::io::Error>().is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) {
                tracing::warn!("Failed to load {}: {error:#}", path.display());
            }
            Default::default()
        }
    }
}

pub fn save_agent_settings(dir: &Path, settings: &fuzukue_proto::AgentSettings) -> anyhow::Result<()> {
    crate::durable::json(&dir.join("agent-settings.json"), settings)
}
