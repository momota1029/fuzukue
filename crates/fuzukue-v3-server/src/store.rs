mod drafts;
mod inputs;
mod retention;
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use fuzukue_v3::{
    is_dialogue, stamp,
    yumark_images::{figure_byte_limit, MAX_YUMARK_IMAGE_BYTES as MAX_IMAGE},
    Files, Known, Phase, Reply, Snapshot, Thread, Turn, DIALOGUE,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const MAX_TEXT: usize = 1024 * 1024;
const MAX_THREAD_INDEX: usize = 2 * 1024 * 1024;
const CHAT_PAGE: usize = 4 * 1024 * 1024;

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Default, Serialize, Deserialize, Clone)]
pub struct Document {
    pub apps: HashMap<String, Vec<String>>,
    // Keep earlier transcripts at their original JSON paths. An empty
    // app id addresses this archive, or a stand-alone dialogue thread.
    #[serde(flatten)]
    previous: Conversation,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    rooms: HashMap<String, Conversation>,
}

impl Document {
    pub fn room(&self, file: &str, app: &str) -> Option<&Conversation> {
        if is_dialogue(file) || app.is_empty() {
            Some(&self.previous)
        } else {
            self.rooms.get(app)
        }
    }

    pub fn room_mut(&mut self, app: &str) -> Result<&mut Conversation> {
        if app.is_empty() {
            return Ok(&mut self.previous);
        }
        ensure!(
            app.len() <= 128 && (self.rooms.contains_key(app) || self.rooms.len() < 64),
            "アプリの名前か数が上限を超えています"
        );
        Ok(self.rooms.entry(app.to_owned()).or_default())
    }

    fn rooms(&self) -> impl Iterator<Item = &Conversation> {
        std::iter::once(&self.previous).chain(self.rooms.values())
    }

    fn rooms_mut(&mut self) -> impl Iterator<Item = &mut Conversation> {
        std::iter::once(&mut self.previous).chain(self.rooms.values_mut())
    }

    fn active(&self) -> bool {
        self.rooms().any(Conversation::active)
    }
}

#[derive(Default, Serialize, Deserialize, Clone)]
pub struct Conversation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<fuzukue_v3_chat::FastMode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast_once: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<fuzukue_v3::routing::Routing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai_once: Option<fuzukue_v3::routing::Routing>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub markers: BTreeMap<String, String>,
    #[serde(default)]
    pub feedback_start: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inbox: Vec<fuzukue_v3::InboxItem>,
    #[serde(default)]
    pub inbox_default: fuzukue_v3::Retention,
    pub turns: Vec<Turn>,
    #[serde(skip)]
    index: std::sync::OnceLock<ChatIndex>,
}

// Only the last turn can receive streaming text. Larger histories stay
// intact on disk and clients can reuse the settled prefix across updates.
#[derive(Clone)]
struct ChatIndex {
    stamp: String,
    history: String,
    earlier: usize,
}

impl Conversation {
    pub fn active(&self) -> bool {
        self.turns.last().is_some_and(|t| t.phase.active())
    }
    fn index(&self) -> Result<&ChatIndex> {
        if self.index.get().is_none() {
            let bytes = serde_json::to_vec(&(&self.turns, &self.inbox, self.inbox_default))?;
            let earlier = if bytes.len() > CHAT_PAGE {
                self.turns.len().saturating_sub(1)
            } else {
                0
            };
            let history = if earlier != 0 {
                key(&&self.turns[..earlier])?
            } else {
                String::new()
            };
            let _ = self.index.set(ChatIndex {
                stamp: stamp(bytes),
                history,
                earlier,
            });
        }
        Ok(self.index.get().unwrap())
    }

    fn page(&self, before: usize, revision: &str) -> Result<Vec<Turn>> {
        let index = self.index()?;
        ensure!(
            before != 0 && before <= index.earlier && index.history == revision,
            "対話が更新されました。再読み込みしてください"
        );
        let mut start = before;
        let mut size = 0;
        for turn in self.turns[..before].iter().rev() {
            size += serde_json::to_vec(turn)?.len() + 1;
            if size > CHAT_PAGE && start < before {
                break;
            }
            start -= 1;
        }
        Ok(self.turns[start..before].to_vec())
    }
}
// A map can contain the complete TeX manuscript. Cache only the optional
// revision and measured rows. Never send the map or a stale guide on sync.
struct LayoutGuide {
    modified: std::time::SystemTime,
    bytes: u64,
    entry: Option<(String, String)>,
}

pub struct Store {
    guides: std::sync::Mutex<HashMap<PathBuf, LayoutGuide>>,
    pub folders: crate::folders::Folders,
    root: PathBuf,
    pub(super) home: PathBuf,
    pub(super) summaries: HashMap<String, super::office::Summary>,
    pub(super) command_roots: HashMap<String, super::office::Claim>,
    cache: HashMap<String, Document>,
    inbox_next: HashMap<String, u64>,
    pub drafts: HashMap<(String, String, String), String>,
    threads: Vec<Thread>,
    models: fuzukue_v3::Models,
    pub routing: fuzukue_v3::routing::Routing,
    fast_mode: Option<fuzukue_v3::FastMode>,
    _lock: File,
}
pub(crate) fn legal(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !stem.is_empty()
        && name.len() <= 180
        && name == name.trim()
        && !name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        && !matches!(stem.trim(), "CON" | "PRN" | "AUX" | "NUL")
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.trim()
                .strip_prefix(prefix)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        })
}
fn figure(name: &str) -> bool {
    legal(name) && fuzukue_v3::yumark_images::valid_figure(name)
}
fn picture(name: &str) -> bool {
    legal(name)
        && matches!(
            name.rsplit('.')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "png" | "jpeg" | "jpg"
        )
}
pub(crate) fn manuscript(name: &str) -> Result<()> {
    ensure!(
        legal(name) && name.ends_with(".yu"),
        "原稿名には同じフォルダの .yu を指定してください"
    );
    Ok(())
}
pub(crate) fn regular(path: &Path, limit: usize) -> Result<()> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit as u64,
        "ファイル形式またはサイズを確認してください"
    );
    Ok(())
}
pub(crate) fn stage(path: &Path, bytes: &[u8]) -> Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(path.parent().context("missing parent")?)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    stage(path, bytes)?.persist(path)?;
    Ok(())
}
pub fn key(value: &impl Serialize) -> Result<String> {
    Ok(stamp(serde_json::to_vec(value)?))
}
// Keep models.json readable by preview.1, even when booting the older
// server on this same home. Indexed by the complete ordered list, so an
// old client cannot accidentally route a new model at the previous effort.
fn basic(models: &fuzukue_v3::Models) -> fuzukue_v3::Models {
    let mut basic = models.clone();
    basic.effort.clear();
    basic.fast = false;
    for rule in &mut basic.rules {
        rule.effort.clear();
        rule.fast = false;
    }
    basic
}

// Keep the basic model list and the model objects on the wire compatible.
// The mode participates in the revision and the same atomic tuning write.
#[derive(Serialize, Deserialize)]
struct Tuning {
    #[serde(flatten)]
    models: fuzukue_v3::Models,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fast_mode: Option<fuzukue_v3::FastMode>,
}

fn policy_file(
    home: &Path,
    models: &fuzukue_v3::Models,
    mode: Option<fuzukue_v3::FastMode>,
) -> Result<PathBuf> {
    Ok(home.join(format!("ai-routing-{}.json", key(&(models, mode))?)))
}

fn tuning(home: &Path, basic: &fuzukue_v3::Models) -> Result<PathBuf> {
    Ok(home.join(format!("reasoning-{}.json", key(basic)?)))
}

impl Store {
    pub(super) fn attach_supplement(
        &self,
        room: &mut Conversation,
        uploads: Vec<(fuzukue_v3::InboxItem, Vec<u8>)>,
    ) -> Result<()> {
        if !uploads.is_empty() {
            for (item, _) in &uploads {
                if !room.inbox.contains(item) {
                    ensure!(
                        !room.inbox.iter().any(|old| old.name == item.name),
                        "添付の名前が変わりました"
                    );
                    room.inbox.push(item.clone());
                }
            }
            super::inbox::limits(room)?;
            super::inbox::persist(&self.home, room, uploads)?;
        }
        Ok(())
    }
    pub fn fast_mode(&self) -> fuzukue_v3::FastMode {
        // Preserve existing explicit Fast checkboxes, including servers
        // which opted into automatic switching before the UI was available.
        self.fast_mode.unwrap_or_else(|| {
            if self.home.join("fast-auto").is_file() {
                fuzukue_v3::FastMode::Auto
            } else {
                fuzukue_v3::FastMode::On
            }
        })
    }

    fn model_revision(&self) -> Result<String> {
        key(&(&self.models, self.fast_mode(), &self.routing))
    }

    pub fn models(&self, legacy: bool) -> Result<Reply> {
        let models = if legacy {
            basic(&self.models)
        } else {
            self.models.clone()
        };
        Ok(Reply::Models {
            routing: (!legacy).then(|| self.routing.clone()),
            revision: self.model_revision()?,
            fast_mode: (!legacy).then(|| self.fast_mode()),
            models,
        })
    }
    pub fn set_models(
        &mut self,
        base: &str,
        models: fuzukue_v3::Models,
        legacy: bool,
        fast_mode: Option<fuzukue_v3::FastMode>,
        routing: Option<fuzukue_v3::routing::Routing>,
    ) -> Result<Reply> {
        if self.model_revision()? != base {
            return Ok(Reply::Conflict);
        }
        models.validate_codex()?;
        let previous = basic(&self.models);
        let next = basic(&models);
        if legacy {
            ensure!(
                previous == self.models && next == models,
                "推論の強さと Fast を扱えるクライアントで変更してください"
            );
        }
        // Older clients omit the field. Saving their settings must not
        // silently turn a server-wide speed limit back off.
        let fast_mode = fast_mode.or(self.fast_mode);
        let extra = tuning(&self.home, &next)?;
        // A versioned sidecar keeps the old server and its model IDs usable on rollback.
        let prefs = routing.unwrap_or_else(|| self.routing.clone());
        ensure!(
            prefs.effort.is_empty() || fuzukue_v3::routing::effort(&prefs.effort),
            "推論の強さが不正です"
        );
        let policy_path = policy_file(&self.home, &models, fast_mode)?;
        if prefs != self.routing || models != self.models || fast_mode != self.fast_mode {
            replace(&policy_path, &serde_json::to_vec_pretty(&prefs)?)?;
        }
        // Stage the tuning first. Switching the basic file commits both.
        // A tuning-only edit needs just one atomic replacement or removal.
        if next != models || fast_mode.is_some() {
            let tuned = Tuning {
                models: models.clone(),
                fast_mode,
            };
            replace(&extra, &serde_json::to_vec_pretty(&tuned)?)?;
        } else if extra.try_exists()? {
            fs::remove_file(&extra)?;
        }
        if previous != next {
            replace(
                &self.home.join("models.json"),
                &serde_json::to_vec_pretty(&next)?,
            )?;
            if self.models != previous || self.fast_mode.is_some() {
                let _ = fs::remove_file(tuning(&self.home, &previous)?);
            }
        }
        self.routing = prefs;
        self.models = models;
        self.fast_mode = fast_mode;
        self.models(legacy)
    }
    pub fn configured(
        &self,
        config: fuzukue_v3_chat::Config,
        app: &str,
    ) -> fuzukue_v3_chat::Config {
        let rules = self
            .models
            .rules
            .iter()
            .filter(|r| r.app.is_empty() || r.app == app)
            .map(|r| {
                let label = if r.app.is_empty() {
                    "全体"
                } else {
                    "現在のアプリ"
                };
                (
                    format!("【{label}】{}", r.condition),
                    fuzukue_v3_chat::Model::new(r.model.clone(), r.effort.clone(), r.fast),
                )
            })
            .collect();
        config.with_model_policy(
            fuzukue_v3_chat::Model::new(
                self.models.default.clone(),
                self.models.effort.clone(),
                self.models.fast,
            ),
            rules,
        )
    }

    #[cfg(test)]
    pub fn open(root: &Path, home: &Path) -> Result<Self> {
        let lock = crate::session::lock(home)?;
        lock.try_lock()?;
        Self::open_locked(root, home, lock)
    }

    pub fn open_locked(root: &Path, home: &Path, lock: File) -> Result<Self> {
        let root = root.canonicalize()?;
        let home = home.canonicalize()?;
        ensure!(
            root.is_dir() && root != home,
            "原稿と履歴には別のフォルダを指定してください"
        );
        let binding = home.join("root");
        let id = root.to_string_lossy();
        if binding.try_exists()? {
            ensure!(
                fs::read_to_string(binding)? == id,
                "保存先は別の原稿フォルダで使用中です"
            )
        } else {
            replace(&binding, id.as_bytes())?
        }
        let path = home.join("threads.json");
        let threads: Vec<Thread> = if path.try_exists()? {
            serde_json::from_slice(&fs::read(path)?)?
        } else {
            // The original standalone conversation keeps its history and proposals.
            vec![Thread {
                running: false,
                completed_at: 0,
                key: DIALOGUE.to_owned(),
                archived: false,
                closed_at: 0,
                archive_at: 0,
                research: false,
                development: None,
                notebook: String::new(),
                project: String::new(),
                title: String::new(),
            }]
        };
        ensure!(
            threads.iter().any(|t| t.key == DIALOGUE)
                && threads.iter().all(|t| is_dialogue(&t.key)),
            "対話一覧の形式が不正です"
        );
        let model_path = home.join("models.json");
        let models = if model_path.try_exists()? {
            serde_json::from_slice(&fs::read(model_path)?)?
        } else {
            fuzukue_v3::Models::default()
        };
        models.validate()?;
        let extra = tuning(&home, &models)?;
        let (models, fast_mode) = if extra.try_exists()? {
            let Tuning {
                models: tuned,
                fast_mode,
            } = serde_json::from_slice(&fs::read(extra)?)?;
            tuned.validate()?;
            ensure!(
                basic(&tuned) == models,
                "Reasoning settings do not match model preferences"
            );
            (tuned, fast_mode)
        } else {
            (models, None)
        };
        let policy_path = policy_file(&home, &models, fast_mode)?;
        let routing = if policy_path.try_exists()? {
            serde_json::from_slice(&fs::read(policy_path)?)?
        } else {
            fuzukue_v3::routing::Routing::default()
        };
        Ok(Self {
            routing,
            fast_mode,
            folders: crate::folders::Folders::new(&root, &home),
            models,
            threads,
            root,
            home,
            cache: HashMap::new(),
            inbox_next: HashMap::new(),
            summaries: HashMap::new(),
            command_roots: HashMap::new(),
            guides: Default::default(),
            drafts: HashMap::new(),
            _lock: lock,
        })
    }
    // The runner is removed before the final save or Git merge. Keep the
    // indicator on until the authoritative transcript leaves its active phase.
    pub fn thread_active(&self, file: &str) -> bool {
        self.cache.get(file).is_some_and(Document::active)
    }

    pub fn threads(&self) -> Vec<Thread> {
        self.threads.clone()
    }
    pub fn check_target(&self, file: &str) -> Result<()> {
        if is_dialogue(file) {
            ensure!(
                self.threads.iter().any(|t| t.key == file),
                "対話が見つかりません"
            );
        } else {
            self.source(file)?;
        }
        Ok(())
    }
    pub(super) fn publish_thread(&mut self, thread: Thread) -> Result<Reply> {
        self.publish_threads(std::slice::from_ref(&thread))?;
        Ok(Reply::Thread { thread })
    }
    pub(super) fn publish_threads(&mut self, changes: &[Thread]) -> Result<()> {
        let mut updated = self.threads.clone();
        for thread in changes {
            if let Some(item) = updated.iter_mut().find(|t| t.key == thread.key) {
                *item = thread.clone();
            } else {
                updated.insert(0, thread.clone());
            }
        }
        self.save_threads(updated)
    }
    fn save_threads(&mut self, updated: Vec<Thread>) -> Result<()> {
        let bytes = serde_json::to_vec(&updated)?;
        ensure!(
            bytes.len() <= MAX_THREAD_INDEX,
            "対話一覧が上限に達しました"
        );
        replace(&self.home.join("threads.json"), &bytes)?;
        self.threads = updated;
        Ok(())
    }
    pub fn thread(&self, file: &str) -> Result<&Thread> {
        self.threads
            .iter()
            .find(|t| t.key == file)
            .context("対話が見つかりません")
    }
    pub fn bind_project(&mut self, file: &str, previous: &str, project: String) -> Result<Reply> {
        let mut thread = self.thread(file)?.clone();
        ensure!(
            thread.project == previous,
            "プロジェクトが別の端末で変更されました"
        );
        ensure!(
            !self.doc(file)?.active(),
            "対話が完了してから変更してください"
        );
        if !project.is_empty() {
            self.folders.project(&project)?;
        }
        thread.project = project;
        self.publish_thread(thread)
    }
    fn closing_time(&self) -> u64 {
        // Keep successive closes ordered even within one clock tick.
        let last = self.threads.iter().map(|t| t.closed_at).max().unwrap_or(0);
        now_ms().max(last.saturating_add(1))
    }
    pub fn close_thread(&mut self, file: &str, after_minutes: Option<u16>) -> Result<Reply> {
        ensure!(
            matches!(after_minutes, None | Some(5 | 30)),
            "自動アーカイブは5分後または30分後を選んでください"
        );
        let mut thread = self.thread(file)?.clone();
        if thread.closed() {
            return Ok(Reply::Thread { thread });
        }
        thread.closed_at = self.closing_time();
        if let Some(minutes) = after_minutes {
            thread.archive_at = thread.closed_at.saturating_add(u64::from(minutes) * 60_000);
        }
        self.publish_thread(thread)
    }
    pub fn archive_thread(&mut self, file: &str, archived: bool) -> Result<Reply> {
        let mut thread = self.thread(file)?.clone();
        if !archived {
            thread.closed_at = 0;
        } else if thread.closed_at == 0 {
            thread.closed_at = self.closing_time();
        }
        thread.archive_at = 0;
        thread.archived = archived;
        self.publish_thread(thread)
    }
    pub(super) fn archive_due(&mut self, now: u64, pending: impl Fn(&str) -> bool) -> Result<()> {
        let mut updated = None;
        for (i, thread) in self.threads.iter().enumerate() {
            // Active documents stay cached through cancellation and final writes.
            if thread.archive_at != 0
                && thread.archive_at <= now
                && thread.closed_at != 0
                && !thread.archived
                && !self.cache.get(&thread.key).is_some_and(Document::active)
                && !pending(&thread.key)
            {
                let threads = updated.get_or_insert_with(|| self.threads.clone());
                threads[i].archived = true;
                threads[i].archive_at = 0;
            }
        }
        if let Some(threads) = updated {
            self.save_threads(threads)?;
        }
        Ok(())
    }
    pub fn set_notebook(&mut self, file: &str, previous: &str, notebook: String) -> Result<Reply> {
        let mut thread = self.thread(file)?.clone();
        ensure!(
            thread.research && thread.notebook == previous,
            "研究の記録先が変更されました"
        );
        ensure!(
            !self.doc(file)?.active(),
            "対話が完了してから変更してください"
        );
        if !notebook.is_empty() {
            ensure!(
                !is_dialogue(&notebook) && !fuzukue_v3::is_draft(&notebook),
                "保存済みの原稿を選んでください"
            );
            let source = self.source(&notebook)?;
            ensure!(
                fuzukue_v3_chat::supports_journal(&source),
                "記録先には文書の原稿を選んでください"
            );
        }
        thread.notebook = notebook;
        self.publish_thread(thread)
    }
    pub fn develop(
        &mut self,
        file: &str,
        previous: Option<Vec<String>>,
        workspaces: Vec<String>,
    ) -> Result<Reply> {
        let mut thread = self.thread(file)?.clone();
        ensure!(
            !thread.research && thread.development == previous && !self.doc(file)?.active(),
            "対話の状態を確認してください"
        );
        ensure!(workspaces.len() <= 8, "作業先は8件まで");
        for (i, key) in workspaces.iter().enumerate() {
            ensure!(!workspaces[..i].contains(key), "同じ作業先が選ばれています");
            if !previous.as_ref().is_some_and(|p| p.contains(key)) {
                self.folders.development_path(key)?;
            }
        }
        thread.development = Some(workspaces);
        self.publish_thread(thread)
    }
    pub fn create_thread(&mut self, research: bool, development: bool) -> Result<Reply> {
        let key = format!("{DIALOGUE}:{:032x}", rand::random::<u128>());
        ensure!(
            !self.threads.iter().any(|t| t.key == key),
            "対話の識別子が重複しました"
        );
        self.publish_thread(Thread {
            key,
            running: false,
            completed_at: 0,
            archived: false,
            closed_at: 0,
            archive_at: 0,
            research,
            development: development.then(Vec::new),
            notebook: String::new(),
            project: String::new(),
            title: String::new(),
        })
    }
    pub fn rename_thread(&mut self, file: String, previous: &str, title: &str) -> Result<Reply> {
        let current = self
            .threads
            .iter()
            .find(|t| t.key == file)
            .context("対話が見つかりません")?;
        ensure!(current.title == previous, "別の端末で対話名が変わりました");
        let title = title.trim();
        ensure!(
            !title.is_empty()
                && title.chars().count() <= 80
                && !title.chars().any(char::is_control),
            "対話名は1行、80文字以内で指定してください"
        );
        self.publish_thread(Thread {
            key: file,
            title: title.into(),
            ..current.clone()
        })
    }
    pub fn files(&self) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let e = entry?;
            if e.file_type()?.is_file() {
                if let Some(name) = e.file_name().to_str().filter(|n| manuscript(n).is_ok()) {
                    out.push(name.to_owned());
                }
            }
        }
        out.sort();
        Ok(out)
    }
    pub fn source(&self, file: &str) -> Result<String> {
        let path = self.folders.manuscript(file)?;
        regular(&path, fuzukue_v3::MANUSCRIPT_BYTES)?;
        let text = fs::read_to_string(&path)?;
        // Windows resolves case-insensitively. Require the real leaf name for state keys.
        #[cfg(windows)]
        ensure!(
            path.canonicalize()?.file_name() == path.file_name(),
            "原稿名の大文字と小文字を確認してください"
        );
        Ok(text)
    }
    fn guide(&self, file: &fs::DirEntry, revision: &str) -> Option<String> {
        if !file.file_type().ok()?.is_file() {
            return None;
        }
        let meta = file.metadata().ok()?;
        let bytes = meta.len();
        if bytes > fuzukue_v3::SOURCE_MAP_BYTES as u64 {
            return None;
        }
        let modified = meta.modified().ok()?;
        let path = file.path();
        let mut guides = self.guides.lock().ok()?;
        if !guides
            .get(&path)
            .is_some_and(|g| g.modified == modified && g.bytes == bytes)
        {
            use std::io::Read;
            let mut data = Vec::with_capacity(bytes as usize);
            File::open(&path)
                .ok()?
                .take(bytes + 1)
                .read_to_end(&mut data)
                .ok()?;
            if data.len() as u64 != bytes {
                return None;
            }
            let entry = fuzukue_v3::layout::reference_input(&data);
            if guides.len() >= 8 {
                guides.clear();
            }
            guides.insert(
                path.clone(),
                LayoutGuide {
                    modified,
                    bytes,
                    entry,
                },
            );
        }
        let (original, guide) = guides.get(&path)?.entry.as_ref()?;
        (revision == original).then(|| guide.clone())
    }

    fn inputs(&self, file: &str, source: &str, revision: &str) -> Result<Files> {
        let mut out = Files::new();
        let mut sizes = fuzukue_v3::yumark_images::Dimensions::default();
        let figures: std::collections::HashSet<_> =
            if fuzukue_v3::yumark_images::needs_dimensions(source) {
                source.split('"').filter(|s| figure(s)).take(256).collect()
            } else {
                Default::default()
            };
        let mut inputs = inputs::Candidates::default();
        let path = self.folders.manuscript(file)?;
        let dir = path.parent().context("原稿のフォルダがありません")?;
        let file = fuzukue_v3::leaf(file);
        let map = format!("{file}.map.json");
        for entry in fs::read_dir(dir)? {
            let e = entry?;
            let Some(name) = e.file_name().into_string().ok() else {
                continue;
            };
            if figures.contains(name.as_str()) && figure(&name) {
                if e.file_type().is_ok_and(|kind| kind.is_file())
                    && e.metadata()
                        .is_ok_and(|m| m.len() <= figure_byte_limit(&name) as u64)
                {
                    if fuzukue_v3::yumark_images::pdf_figure(&name) {
                        if let Ok(data) = fs::read(e.path()) {
                            sizes.pdf(&name, fuzukue_v3_chat::pdf_figure_size(&data));
                        }
                    } else if let Ok(image) = File::open(e.path()) {
                        sizes.read(&name, std::io::BufReader::new(image));
                    }
                }
                continue;
            }
            if name == map {
                if let Some(guide) = self.guide(&e, revision) {
                    out.insert(fuzukue_v3::layout::REFERENCE_INPUT.into(), guide);
                }
                continue;
            }
            if file == name
                || !legal(&name)
                || !matches!(
                    name.rsplit('.').next(),
                    Some("yu" | "bib" | "toml" | "txt" | "csv")
                )
                || !e.file_type()?.is_file()
            {
                continue;
            }
            inputs.add(name, e.metadata()?.len());
        }
        inputs.load(dir, source, &mut out)?;
        sizes.apply(&mut out);
        Ok(out)
    }
    pub fn layout(&self, file: &str, base: &str) -> Result<(String, Files)> {
        let source = self.source(file)?;
        ensure!(base == stamp(&source), "原稿が更新されました");
        let files = self.inputs(file, &source, base)?;
        Ok((source, files))
    }
    /// Missing, unreadable and non-regular sidecars are optional. Read the
    /// sibling of the validated entry only, never a path named by the map.
    pub fn tex_map(&self, file: &str) -> Option<Vec<u8>> {
        use fuzukue_v3::SOURCE_MAP_BYTES;
        use std::io::Read;
        let path = self
            .folders
            .manuscript(file)
            .ok()?
            .with_extension("yu.map.json");
        regular(&path, SOURCE_MAP_BYTES).ok()?;
        let mut data = Vec::new();
        File::open(path)
            .ok()?
            .take(SOURCE_MAP_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .ok()?;
        (data.len() <= SOURCE_MAP_BYTES).then_some(data)
    }
    fn path(&self, file: &str) -> PathBuf {
        self.home.join(format!("{}.json", stamp(file)))
    }
    pub fn doc(&mut self, file: &str) -> Result<Document> {
        Ok(self.cached(file)?.clone())
    }
    pub(super) fn cached(&mut self, file: &str) -> Result<&Document> {
        if self.cache.contains_key(file) {
            return Ok(&self.cache[file]);
        }
        // The disk transcript is authoritative. Scanning many manuscripts
        // must not keep every empty (or very large) conversation in memory.
        if self.cache.len() >= 16 {
            self.cache.retain(|_, doc| doc.active());
        }
        let path = self.path(file);
        let mut doc: Document = if path.try_exists()? {
            serde_json::from_slice(&fs::read(path)?)?
        } else {
            Document::default()
        };
        if doc.active() {
            for room in doc.rooms_mut().filter(|room| room.active()) {
                let t = room.turns.last_mut().unwrap();
                t.phase = Phase::Failed;
                t.cancellable = false;
                t.steerable = false;
                t.reply = if is_dialogue(file) {
                    "サーバーの終了で処理が中断されました。再試行する前に作業先の変更を確認してください。"
                } else {
                    "サーバーの終了で処理が中断されました。原稿を確認してください。"
                }.into();
            }
            self.commit(file, doc)?;
        } else {
            self.cache.insert(file.to_owned(), doc);
        }
        Ok(&self.cache[file])
    }
    pub fn active_turn(&mut self, file: &str, app: &str, id: &str) -> Result<()> {
        ensure!(
            self.cached(file)?
                .room(file, app)
                .and_then(|room| room.turns.last())
                .is_some_and(|t| t.id == id && t.phase.active()),
            "inactive turn"
        );
        Ok(())
    }
    pub fn history(
        &mut self,
        file: &str,
        app: &str,
        before: usize,
        revision: &str,
    ) -> Result<Reply> {
        self.check_target(file)?;
        let room = self
            .cached(file)?
            .room(file, app)
            .context("対話が見つかりません")?;
        Ok(Reply::ChatHistory {
            turns: room.page(before, revision)?,
        })
    }
    pub fn commit(&mut self, file: &str, mut doc: Document) -> Result<()> {
        for room in doc.rooms_mut() {
            room.index.take();
        }
        self.watch_inbox(file, &doc)?;
        replace(&self.path(file), &serde_json::to_vec(&doc)?)?;
        self.summaries.remove(file);
        // The transcript is authoritative. Retry a failed title update on the
        // next commit without failing a message that was already persisted.
        if is_dialogue(file)
            && self
                .threads
                .iter()
                .any(|t| t.key == file && t.title.is_empty())
        {
            if let Some(first) = doc.previous.turns.first() {
                let title: String = first
                    .message
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or_default()
                    .trim_start_matches('#')
                    .chars()
                    .filter(|c| !c.is_control() && !matches!(c, '*' | '`' | '$'))
                    .take(36)
                    .collect();
                if let Err(error) = self.rename_thread(file.into(), "", &title) {
                    eprintln!("thread title: {error}");
                }
            }
        }
        // A rename, proposal decision or attachment update is not a new
        // completion. Local commands may append an already settled turn.
        if is_dialogue(file)
            && !doc.active()
            && self.cache.get(file).is_some_and(|old| {
                old.active() || doc.previous.turns.len() > old.previous.turns.len()
            })
        {
            if let Ok(thread) = self.thread(file) {
                let mut thread = thread.clone();
                let last = self
                    .threads
                    .iter()
                    .map(|t| t.completed_at)
                    .max()
                    .unwrap_or(0);
                thread.completed_at = now_ms().max(last.saturating_add(1));
                if let Err(error) = self.publish_thread(thread) {
                    // Never report a failed message after it was already saved.
                    eprintln!("thread completion time: {error}");
                }
            }
        }
        self.cache.insert(file.to_owned(), doc);
        Ok(())
    }
    pub fn sync(&mut self, file: &str, k: Known, app_id: &str) -> Result<Reply> {
        let (text, inputs, revision) = if is_dialogue(file) {
            self.check_target(file)?;
            (String::new(), Files::new(), stamp(""))
        } else {
            let source = self.source(file)?;
            let revision = stamp(&source);
            let inputs = self.inputs(file, &source, &revision)?;
            (source, inputs, revision)
        };
        let now = now_ms();
        self.age_inbox(file, now)?;
        let document = &self.cache[file];
        let empty = Vec::new();
        let app = document.apps.get(app_id).unwrap_or(&empty);
        let previous = !is_dialogue(file)
            && (!document.previous.turns.is_empty() || !document.previous.inbox.is_empty());
        let empty = Conversation::default();
        let doc = document.room(file, app_id).unwrap_or(&empty);
        let index = doc.index()?;
        let draft = doc
            .turns
            .last()
            .filter(|t| t.phase.active())
            .and_then(|turn| {
                let room = if is_dialogue(file) { "" } else { app_id };
                self.drafts
                    .get(&(file.into(), room.into(), turn.id.clone()))
            });
        let known = Known {
            source: revision,
            app: key(app)?,
            history: index.history.clone(),
            chat: match draft {
                Some(text) => key(&(&index.stamp, text))?,
                None => index.stamp.clone(),
            },
            inputs: key(&inputs)?,
        };
        let changed = known.chat != k.chat;
        let chat = changed.then(|| {
            // Stream only a preview. Never persist an incomplete answer.
            let mut turns = doc.turns[index.earlier..].to_vec();
            if let (Some(turn), Some(reply)) = (turns.last_mut(), draft) {
                turn.reply.clone_from(reply);
            }
            turns
        });
        Ok(Reply::Snapshot(Box::new(Snapshot {
            tex: !is_dialogue(file)
                && !fuzukue_v3::is_draft(file)
                && self.folders.manuscript(file).is_ok_and(|p| {
                    p.with_extension("yu.map.json")
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file())
                }),
            previous: Some(previous),
            earlier: if changed { index.earlier } else { 0 },
            source: (known.source != k.source).then_some(text),
            inputs: (known.inputs != k.inputs).then_some(inputs),
            inbox: changed.then(|| {
                doc.inbox
                    .iter()
                    .filter(|i| i.visible_at(now))
                    .cloned()
                    .collect()
            }),
            inbox_settings: changed.then(|| fuzukue_v3::InboxSettings {
                default: doc.inbox_default,
                trash: doc
                    .inbox
                    .iter()
                    .filter(|i| i.trashed_ms.is_some())
                    .cloned()
                    .collect(),
            }),
            chat,
            app: (known.app != k.app).then(|| app.clone()),
            known,
        })))
    }
    pub fn state(
        &mut self,
        file: &str,
        base: &str,
        state: Vec<String>,
        app_id: String,
    ) -> Result<Reply> {
        ensure!(
            state.len() <= 256 && state.iter().map(String::len).sum::<usize>() <= MAX_TEXT,
            "ノートの容量を超えました"
        );
        if is_dialogue(file) {
            ensure!(
                self.thread(file)?.development.is_some() && app_id == "development",
                "開発の対話を選んでください"
            );
        } else {
            self.source(file)?;
        }
        let mut doc = self.doc(file)?;
        ensure!(
            app_id.len() <= 128 && (doc.apps.contains_key(&app_id) || doc.apps.len() < 64),
            "アプリが多すぎます"
        );
        if key(doc.apps.entry(app_id.clone()).or_default())? != base {
            return Ok(Reply::Conflict);
        }
        let revision = key(&state)?;
        doc.apps.insert(app_id, state);
        self.commit(file, doc)?;
        Ok(Reply::Saved { revision })
    }
    pub fn save(&self, file: &str, base: Option<&str>, source: &str) -> Result<Reply> {
        if base.is_none() {
            manuscript(file)?;
        }
        ensure!(
            source.len() <= fuzukue_v3::MANUSCRIPT_BYTES,
            "原稿は 4 MiB までです"
        );
        let path = self.folders.manuscript(file)?;
        let staged = stage(&path, source.as_bytes())?;
        if let Some(base) = base {
            if stamp(self.source(file)?) != base {
                return Ok(Reply::Conflict);
            }
            staged
                .as_file()
                .set_permissions(fs::metadata(&path)?.permissions())?;
            staged.persist(path)?;
        } else {
            staged.persist_noclobber(path)?;
        }
        Ok(Reply::Saved {
            revision: stamp(source),
        })
    }
    pub fn proposal(&self, file: &str, app: &str, id: &str) -> PathBuf {
        let room = if app.is_empty() || is_dialogue(file) {
            String::new()
        } else {
            format!("-{}", stamp(app))
        };
        self.home
            .join(format!("{}{room}-{}.proposal", stamp(file), stamp(id)))
    }
    pub fn keep(&self, file: &str, app: &str, id: &str, edit: &str) -> Result<()> {
        replace(&self.proposal(file, app, id), edit.as_bytes())
    }
    pub fn import(&self, file: &str, name: &str, data: &str) -> Result<Reply> {
        self.source(file)?;
        ensure!(
            picture(name) && data.len() <= MAX_IMAGE * 2,
            "PNG または JPEG を選択してください"
        );
        let bytes = STANDARD.decode(data)?;
        ensure!(bytes.len() <= MAX_IMAGE, "画像は 4 MiB までです");
        let (stem, ext) = name.rsplit_once('.').unwrap();
        ensure!(
            if ext.eq_ignore_ascii_case("png") {
                bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            } else {
                bytes.starts_with(&[0xff, 0xd8, 0xff])
            },
            "画像の形式と拡張子が異なります"
        );
        let path = self.folders.manuscript(file)?;
        let parent = path.parent().context("原稿のフォルダがありません")?;
        let mut temp = stage(&parent.join(name), &bytes)?;
        for n in 1..=999 {
            let name = if n == 1 {
                name.to_owned()
            } else {
                format!("{stem}-{n}.{ext}")
            };
            ensure!(picture(&name), "画像名が長すぎます");
            match temp.persist_noclobber(parent.join(&name)) {
                Ok(_) => return Ok(Reply::Imported { name }),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => temp = e.file,
                Err(e) => return Err(e.into()),
            }
        }
        bail!("同名画像が多すぎます")
    }
    pub fn image(&self, file: &str, name: &str) -> Result<Reply> {
        self.source(file)?;
        ensure!(figure(name), "不正な画像名");
        let path = self.folders.manuscript(file)?.with_file_name(name);
        regular(&path, figure_byte_limit(name))?;
        let data = fs::read(path)?;
        let preview = if fuzukue_v3::yumark_images::pdf_figure(name) {
            fuzukue_v3_chat::pdf_preview(&data)?
        } else {
            data
        };
        Ok(Reply::Image {
            bytes: STANDARD.encode(preview),
        })
    }
    pub fn export_images(&self, file: &str, names: &[String]) -> Result<Files> {
        Ok(self
            .figure_buffers(file, names)?
            .into_iter()
            .map(|(name, data)| (name, STANDARD.encode(data)))
            .collect())
    }
    pub fn figure_buffers(
        &self,
        file: &str,
        names: &[String],
    ) -> Result<BTreeMap<String, Vec<u8>>> {
        use fuzukue_v3::yumark_images::matches_figure;
        use std::io::Read;
        let manuscript = self.folders.manuscript(file)?;
        let mut images = BTreeMap::new();
        ensure!(
            names.len() <= crate::tex_package::MAX_IMAGES,
            "図の数が上限を超えています"
        );
        let mut remaining = 32 * 1024 * 1024;
        for name in names {
            ensure!(
                figure(name) && !images.contains_key(name),
                "書き出しに使う画像名が不正です"
            );
            let path = manuscript.with_file_name(name);
            let limit = figure_byte_limit(name).min(remaining);
            regular(&path, limit)
                .with_context(|| format!("書き出しに使う画像を読み込めません: {name}"))?;
            let mut data = Vec::new();
            File::open(path)?
                .take(limit as u64 + 1)
                .read_to_end(&mut data)?;
            ensure!(
                data.len() <= limit && matches_figure(name, &data),
                "画像の形式またはサイズを確認してください: {name}"
            );
            remaining -= data.len();
            images.insert(name.clone(), data);
        }
        Ok(images)
    }
}

#[test]
fn completion_order_survives_retries_and_unrelated_updates() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path().join("history");
    let mut store = Store::open(root.path(), &home)?;
    let Reply::Thread { thread } = store.create_thread(false, false)? else {
        unreachable!()
    };
    let mut last = 0;
    for (i, key) in [DIALOGUE, thread.key.as_str(), DIALOGUE]
        .into_iter()
        .enumerate()
    {
        let mut doc = store.doc(key)?;
        doc.previous.turns.push(Turn {
            id: i.to_string(),
            message: "test".into(),
            phase: Phase::Planning,
            ..Default::default()
        });
        store.commit(key, doc.clone())?;
        assert!(store.thread_active(key));
        doc.previous.turns.last_mut().unwrap().phase =
            if i == 1 { Phase::Failed } else { Phase::Done };
        store.commit(key, doc.clone())?;
        assert!(!store.thread_active(key));
        let completed = store.thread(key)?.completed_at;
        assert!(completed > last);
        last = completed;
        store.commit(key, doc)?;
        assert_eq!(store.thread(key)?.completed_at, completed);
    }
    store.rename_thread(DIALOGUE.into(), "test", "renamed")?;
    drop(store);
    let store = Store::open(root.path(), &home)?;
    assert_eq!(store.thread(DIALOGUE)?.completed_at, last);
    assert!(!store.thread_active(DIALOGUE));
    Ok(())
}

#[test]
fn closing_survives_restart_and_reopening_cancels_the_deadline() -> Result<()> {
    let root = tempfile::tempdir()?;
    let home = root.path().join("history");
    let mut store = Store::open(root.path(), &home)?;
    assert!(store.close_thread(DIALOGUE, Some(1)).is_err());
    store.close_thread(DIALOGUE, Some(5))?;
    let closed = store.thread(DIALOGUE)?.clone();
    assert!(closed.closed() && !closed.archived);
    assert_eq!(closed.archive_at, closed.closed_at + 300_000);
    drop(store);

    let mut store = Store::open(root.path(), &home)?;
    store.archive_due(closed.archive_at - 1, |_| false)?;
    assert_eq!(store.thread(DIALOGUE)?, &closed);
    let mut active = Document::default();
    active.previous.turns.push(Turn::default());
    store.cache.insert(DIALOGUE.into(), active);
    store.archive_due(closed.archive_at, |_| false)?;
    assert_eq!(store.thread(DIALOGUE)?, &closed);
    store.cache.remove(DIALOGUE);
    store.archive_due(closed.archive_at, |_| false)?;
    let archived = store.thread(DIALOGUE)?;
    assert!(archived.archived);
    assert_eq!(archived.closed_at, closed.closed_at);
    assert_eq!(archived.archive_at, 0);

    store.archive_thread(DIALOGUE, false)?;
    store.close_thread(DIALOGUE, Some(30))?;
    let deadline = store.thread(DIALOGUE)?.archive_at;
    store.archive_thread(DIALOGUE, false)?;
    store.archive_due(deadline, |_| false)?;
    let reopened = store.thread(DIALOGUE)?;
    assert!(!reopened.closed());
    assert_eq!(reopened.archive_at, 0);
    Ok(())
}
