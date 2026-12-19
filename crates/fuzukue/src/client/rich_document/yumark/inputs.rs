//! The directory and file contents belong to the document service. Only the
//! owning client can overlay drafts, and only within the same document root.
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{DocumentLocator, ENVIRONMENT_DOCUMENT_ROOT};
use gpui_kit::{base::input::Rope, Context, EntityId, EventEmitter, Subscription, Task};
use smol::{channel, Timer};

use super::{Preview, Viewer};
use crate::{
    document_browser::{list_environment_files, list_folder},
    document_content::DocumentFile,
};

const MAX_FILES: usize = 512;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const LIMIT: &str = "Yumark · 512 files / 16 MiB";
pub(super) type Files = HashMap<String, Arc<str>>;
type Directory = HashMap<String, DocumentFile>;
type Listing = Result<Arc<Directory>, String>;

pub(super) fn normalize(text: &str) -> Arc<str> {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .into()
}

pub(super) fn supported(name: &str) -> bool {
    !name.contains(['/', '\\', '\0'])
        && matches!(
            name.rsplit_once('.'),
            Some((_, "yu" | "bib" | "toml" | "txt" | "csv"))
        )
}

fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((drive, _)) if drive.ends_with(':') => &path[..drive.len() + 1],
        Some((dir, _)) => dir,
        None => "",
    }
}

fn sibling<'a>(entry: &DocumentFile, other: &'a DocumentFile) -> Option<&'a str> {
    let root = &entry.locator;
    let file = &other.locator;
    let name = file.relative_path.rsplit('/').next()?;
    (root.toryo_id == file.toryo_id
        && root.root_id == file.root_id
        && entry.id != other.id
        && root.relative_path != file.relative_path
        && supported(name)
        && super::super::sibling_path(&root.relative_path, name).as_ref()
            == Some(&file.relative_path))
    .then_some(name)
}

// One entity per Client, never a process-wide map of paths. A rope snapshot
// shares storage with the editor until the background worker needs its text.
#[derive(Default)]
pub(crate) struct YumarkDrafts(HashMap<EntityId, (DocumentFile, Arc<Draft>)>);

impl EventEmitter<DocumentFile> for YumarkDrafts {}

struct Draft {
    text: Rope,
    // Unchanged sibling drafts are shared across builds and previews.
    normalized: OnceLock<Arc<str>>,
}

impl Draft {
    fn new(text: Rope) -> Arc<Self> {
        Arc::new(Self {
            text,
            normalized: OnceLock::new(),
        })
    }

    fn normalized(&self) -> Arc<str> {
        self.normalized
            .get_or_init(|| normalize(&self.text.to_string()))
            .clone()
    }
}

impl Viewer {
    pub(in crate::rich_document) fn forget_yumark_draft(&self, cx: &mut Context<Self>) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let key = cx.entity_id();
        if !workspace.yumark_drafts.read(cx).0.contains_key(&key) {
            return;
        }
        workspace.yumark_drafts.update(cx, |drafts, cx| {
            if let Some((file, _)) = drafts.0.remove(&key) {
                cx.emit(file);
            }
        });
    }

    pub(in crate::rich_document) fn publish_yumark_draft(&self, cx: &mut Context<Self>) {
        let (Some(workspace), Some(remote)) = (&self.workspace, &self.remote) else {
            return;
        };
        let file = &remote.file;
        let Some(source) = workspace.source_input().filter(|_| {
            supported(
                file.locator
                    .relative_path
                    .rsplit('/')
                    .next()
                    .unwrap_or_default(),
            ) && self.source_is_dirty(cx)
        }) else {
            self.forget_yumark_draft(cx);
            return;
        };
        let key = cx.entity_id();
        let text = Draft::new(source.read(cx).text().clone());
        workspace.yumark_drafts.update(cx, |drafts, cx| {
            if let Some((old, _)) = drafts.0.insert(key, (file.clone(), text)) {
                if old != *file {
                    cx.emit(old);
                }
            }
            cx.emit(file.clone());
        });
    }
}

async fn directory(address: SocketAddr, entry: &DocumentFile) -> Result<Arc<Directory>> {
    let locator = &entry.locator;
    let folder = parent(&locator.relative_path);
    let entries = if locator.root_id == ENVIRONMENT_DOCUMENT_ROOT {
        list_environment_files(address, &locator.toryo_id, folder).await?
    } else {
        list_folder(address, &locator.toryo_id, folder).await?
    };
    let mut files = Directory::new();
    for item in entries {
        let Some(id) = item.document_id else { continue };
        if item.is_directory || !supported(&item.name) {
            continue;
        }
        let file = DocumentFile {
            id,
            locator: DocumentLocator {
                relative_path: item.relative_path,
                ..locator.clone()
            },
        };
        if sibling(entry, &file) == Some(item.name.as_str()) {
            ensure!(files.len() < MAX_FILES, LIMIT);
            files.insert(item.name, file);
        }
    }
    Ok(Arc::new(files))
}

struct Observers {
    _drafts: Subscription,
    _directory: Task<()>,
    _changes: Task<()>,
}

#[derive(Default)]
pub(super) struct Tracking {
    _observers: Option<Observers>,
    directory: Option<Listing>,
    invalidated: HashSet<String>,
    pub retry_read: bool,
}

impl Tracking {
    pub fn start(viewer: &Viewer, cx: &mut Context<Viewer>) -> (Self, Cache) {
        let remote = viewer.remote.as_ref().unwrap();
        let address = remote.address;
        let file = remote.file.clone();
        let drafts = &viewer.workspace.as_ref().unwrap().yumark_drafts;
        let subscription = cx.subscribe(drafts, move |this, _, changed: &DocumentFile, cx| {
            if let Some(name) = sibling(&file, changed) {
                if let Some(preview) = this.yumark_mut() {
                    preview.invalidate(name.to_owned());
                    cx.notify();
                }
            }
        });
        // List membership independently of typing. WatchFile handles changes
        // even when a replacement has the same size and mtime as its predecessor.
        let file = remote.file.clone();
        let poll = cx.spawn(async move |viewer, cx| loop {
            let result = timed(directory(address, &file))
                .await
                .map_err(|err| format!("{err:#}"));
            if viewer
                .update(cx, |this, cx| {
                    let Some(preview) = this.yumark_mut() else {
                        return;
                    };
                    let state = &mut preview.tracking;
                    if state.directory.as_ref() != Some(&result) || state.retry_read {
                        state.directory = Some(result);
                        state.retry_read = false;
                        preview.edited();
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
            Timer::after(Duration::from_secs(2)).await;
        });
        let (changed, events) = channel::unbounded();
        let changes = cx.spawn(async move |viewer, cx| {
            while let Ok(name) = events.recv().await {
                if viewer
                    .update(cx, |this, cx| {
                        if let Some(preview) = this.yumark_mut() {
                            preview.invalidate(name);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        (
            Self {
                _observers: Some(Observers {
                    _drafts: subscription,
                    _directory: poll,
                    _changes: changes,
                }),
                ..Self::default()
            },
            Cache {
                address,
                saved: HashMap::new(),
                changed,
            },
        )
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub fn has_file(&self, name: &str) -> bool {
        self.directory
            .as_ref()
            .is_some_and(|files| files.as_ref().is_ok_and(|files| files.contains_key(name)))
    }

    pub fn snapshot(&mut self, entry: &DocumentFile, drafts: &YumarkDrafts) -> Option<Snapshot> {
        let directory = self.directory.clone()?;
        let drafts = drafts
            .0
            .values()
            .filter_map(|(file, rope)| {
                sibling(entry, file).map(|name| (name.to_owned(), rope.clone()))
            })
            .collect();
        Some(Snapshot {
            directory,
            drafts,
            invalidated: std::mem::take(&mut self.invalidated),
        })
    }
}

impl Preview {
    fn invalidate(&mut self, name: String) {
        self.tracking.invalidated.insert(name);
        self.edited();
    }
}

async fn timed<T>(read: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    smol::future::race(read, async {
        Timer::after(Duration::from_secs(30)).await;
        anyhow::bail!("Yumark · document service timeout")
    })
    .await
}

pub(super) struct Snapshot {
    directory: Listing,
    drafts: HashMap<String, Arc<Draft>>,
    invalidated: HashSet<String>,
}

struct Saved {
    id: String,
    text: Arc<str>,
    bytes: usize,
    _watch: smol::Task<()>,
}

pub(super) struct Cache {
    address: SocketAddr,
    saved: HashMap<String, Saved>,
    changed: channel::Sender<String>,
}

impl Cache {
    pub async fn load(&mut self, snapshot: Snapshot) -> Result<Files> {
        for name in snapshot.invalidated {
            self.saved.remove(&name);
        }
        let directory = snapshot.directory.map_err(anyhow::Error::msg)?;
        self.saved.retain(|name, saved| {
            directory.get(name).is_some_and(|file| file.id == saved.id)
                && !snapshot.drafts.contains_key(name)
        });
        let mut bytes = self.saved.values().map(|s| s.bytes).sum::<usize>();
        let mut files = Files::new();
        for (name, draft) in snapshot.drafts {
            bytes += draft.text.len();
            ensure!(bytes <= MAX_BYTES && files.len() < MAX_FILES, LIMIT);
            files.insert(name, draft.normalized());
        }
        for (name, file) in directory.iter() {
            if files.contains_key(name) {
                continue;
            }
            ensure!(files.len() < MAX_FILES, LIMIT);
            if let Some(saved) = self.saved.get(name) {
                files.insert(name.clone(), saved.text.clone());
                continue;
            }
            let address = self.address;
            let snapshot = timed(file.read_text(address))
                .await
                .with_context(|| name.clone())?;
            bytes += snapshot.text.len();
            ensure!(bytes <= MAX_BYTES, LIMIT);
            let text = normalize(&snapshot.text);
            let changed = self.changed.clone();
            let key = name.clone();
            let file = file.clone();
            let id = file.id.clone();
            let revision = snapshot.revision;
            let watch = smol::spawn(async move {
                if file
                    .wait_for_change(address, revision, |_| {})
                    .await
                    .is_err()
                {
                    Timer::after(Duration::from_secs(2)).await;
                }
                let _ = changed.try_send(key);
            });
            self.saved.insert(
                name.clone(),
                Saved {
                    id,
                    text: text.clone(),
                    bytes: snapshot.text.len(),
                    _watch: watch,
                },
            );
            files.insert(name.clone(), text);
        }
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> DocumentFile {
        DocumentFile {
            id: path.into(),
            locator: DocumentLocator {
                toryo_id: "host-a".into(),
                root_id: "work".into(),
                relative_path: path.into(),
            },
        }
    }

    #[test]
    fn isolates_clients_hosts_roots_and_directories_including_absolute_paths() {
        for folder in ["", "/", "C:/", "//host/share/", "book/", "/work/book/"] {
            let main = file(&format!("{folder}main.yu"));
            let other = file(&format!("{folder}chapter.yu"));
            assert_eq!(
                parent(&main.locator.relative_path),
                match folder {
                    "/" | "C:/" => folder,
                    _ => folder.trim_end_matches('/'),
                }
            );
            assert_eq!(sibling(&main, &other), Some("chapter.yu"));
            assert_eq!(sibling(&main, &main), None);
            for path in ["sub/chapter.yu", "../chapter.yu", "a.rs", "a.yu.bak"] {
                assert_eq!(sibling(&main, &file(&format!("{folder}{path}"))), None);
            }
            let mut foreign = other.clone();
            foreign.locator.toryo_id = "host-b".into();
            assert_eq!(sibling(&main, &foreign), None);
            foreign = other.clone();
            foreign.locator.root_id = "elsewhere".into();
            assert_eq!(sibling(&main, &foreign), None);
            foreign = other.clone();
            foreign.id = main.id.clone();
            assert_eq!(sibling(&main, &foreign), None);

            let mut tracking = Tracking {
                directory: Some(Ok(Default::default())),
                ..Default::default()
            };
            let mut local = YumarkDrafts::default();
            local
                .0
                .insert(1.into(), (other, Draft::new("unsaved".into())));
            assert!(tracking
                .snapshot(&main, &YumarkDrafts::default())
                .unwrap()
                .drafts
                .is_empty());
            assert_eq!(tracking.snapshot(&main, &local).unwrap().drafts.len(), 1);
        }
    }

    fn cache() -> Cache {
        Cache {
            // No listener. A read of a cached or draft-only file must fail this test.
            address: "127.0.0.1:0".parse().unwrap(),
            saved: HashMap::new(),
            changed: channel::unbounded().0,
        }
    }

    #[test]
    fn overlays_existing_and_new_drafts_without_rereading_siblings() {
        smol::block_on(async {
            let main = file("main.yu");
            let mut cache = cache();
            let mut directory = Directory::new();
            let mut drafts = YumarkDrafts::default();
            for (key, name) in [
                "chapter.yu",
                "refs.bib",
                "config.toml",
                "title.txt",
                "data.csv",
                "other.yu",
            ]
            .into_iter()
            .enumerate()
            {
                if name != "title.txt" {
                    directory.insert(name.into(), file(name));
                    cache.saved.insert(
                        name.into(),
                        Saved {
                            id: name.into(),
                            text: "saved".into(),
                            bytes: 5,
                            _watch: smol::spawn(std::future::pending()),
                        },
                    );
                }
                if name != "other.yu" {
                    let value = if name == "config.toml" {
                        ""
                    } else {
                        "\u{feff}draft\r\nline\r"
                    };
                    drafts.0.insert(
                        (key as u64 + 1).into(),
                        (file(name), Draft::new(value.into())),
                    );
                }
            }
            let mut tracking = Tracking {
                directory: Some(Ok(Arc::new(directory))),
                ..Default::default()
            };
            let original = cache.saved["other.yu"].text.clone();
            let mut previous = None;
            for _ in 0..10 {
                let files = cache
                    .load(tracking.snapshot(&main, &drafts).unwrap())
                    .await
                    .unwrap();
                assert_eq!(files.len(), 6);
                for name in ["chapter.yu", "refs.bib", "title.txt", "data.csv"] {
                    assert_eq!(&*files[name], "draft\nline\n");
                }
                assert_eq!(&*files["config.toml"], "");
                assert!(Arc::ptr_eq(&original, &files["other.yu"]));
                if let Some(last) = previous {
                    assert!(Arc::ptr_eq(&last, &files["refs.bib"]));
                }
                previous = Some(files["refs.bib"].clone());
                assert_eq!(cache.saved.len(), 1);
            }
            // After discard, the masked file must be fetched again. The remaining
            // file disappears when the next listing removes it.
            drafts.0.clear();
            let next = tracking.snapshot(&main, &drafts).unwrap();
            assert!(next.drafts.is_empty());
            assert!(!cache.saved.contains_key("refs.bib"));
            tracking.directory = Some(Ok(Default::default()));
            assert!(cache
                .load(tracking.snapshot(&main, &drafts).unwrap())
                .await
                .unwrap()
                .is_empty());
            assert!(cache.saved.is_empty());
        });
    }

    #[test]
    fn invalidations_survive_an_in_flight_snapshot_and_a_failed_listing() {
        let mut tracking = Tracking {
            directory: Some(Ok(Default::default())),
            ..Default::default()
        };
        let drafts = YumarkDrafts::default();
        let main = file("main.yu");
        tracking.invalidated.insert("chapter.yu".into());
        let first = tracking.snapshot(&main, &drafts).unwrap();
        for _ in 0..10 {
            tracking.invalidated.insert("refs.bib".into());
        }
        tracking.directory = Some(Err("offline".into()));
        let next = tracking.snapshot(&main, &drafts).unwrap();
        assert_eq!(first.invalidated, HashSet::from(["chapter.yu".into()]));
        assert_eq!(next.invalidated, HashSet::from(["refs.bib".into()]));
        let mut cache = cache();
        cache.saved.insert(
            "refs.bib".into(),
            Saved {
                id: "refs.bib".into(),
                text: "old".into(),
                bytes: 3,
                _watch: smol::spawn(std::future::pending()),
            },
        );
        assert_eq!(
            smol::block_on(cache.load(next)).unwrap_err().to_string(),
            "offline"
        );
        assert!(cache.saved.is_empty());
    }
}
