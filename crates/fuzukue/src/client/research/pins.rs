//! Local shortcuts only. A stored address never authorizes a read.
use super::*;
use crate::{
    document_browser::document_roots_with_legacy, document_content::DocumentFile, tabs::Tab, wire,
};
use fuzukue_server_protocol::{DocumentLocator, DocumentRoot, EditorTabTarget};
use gpui_kit::component::{notification::Notification, WindowExt as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Resource {
    File { file: DocumentFile },
    Folder { root: DocumentRoot, path: String },
    Memo { id: String },
}

fn same_scope(a: &DocumentLocator, b: &DocumentLocator) -> bool {
    a.toryo_id == b.toryo_id && a.root_id == b.root_id
}

// The host OS can differ from the client. A backslash in a Unix name is literal.
fn windows(path: &str) -> bool {
    path.starts_with("\\\\")
        || path.starts_with("//")
        || matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

fn same_path(a: &str, b: &str) -> bool {
    a == b
        || windows(a)
            && windows(b)
            && a.replace('\\', "/")
                .trim_end_matches('/')
                .eq_ignore_ascii_case(b.replace('\\', "/").trim_end_matches('/'))
}

impl Resource {
    pub(super) fn is_folder_at(&self, file: &DocumentLocator, parent: &str) -> bool {
        matches!(self, Self::Folder { root, path }
            if root.toryo_id == file.toryo_id && root.root_id == file.root_id
                && same_path(path, parent))
    }

    pub(crate) fn from_tab(tab: &Tab) -> Option<Self> {
        match &tab.opening.target {
            EditorTabTarget::Document { document_id } => {
                let document = tab.document.as_ref().filter(|d| d.id == *document_id)?;
                Some(Self::File {
                    file: DocumentFile::from(document),
                })
            }
            EditorTabTarget::Memo { memo_id } => Some(Self::Memo {
                id: memo_id.clone(),
            }),
            EditorTabTarget::Conversation { .. } => None,
        }
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File { file: a }, Self::File { file: b }) => {
                same_scope(&a.locator, &b.locator)
                    && (a.id == b.id
                        || same_path(&a.locator.relative_path, &b.locator.relative_path))
            }
            (
                Self::Folder { root: a, path },
                Self::Folder {
                    root: b,
                    path: other,
                },
            ) => a.toryo_id == b.toryo_id && a.root_id == b.root_id && same_path(path, other),
            (Self::Memo { id: a }, Self::Memo { id: b }) => a == b,
            _ => false,
        }
    }

    fn target(&self) -> Option<EditorTabTarget> {
        match self {
            Self::File { file } => Some(EditorTabTarget::Document {
                document_id: file.id.clone(),
            }),
            Self::Memo { id } => Some(EditorTabTarget::Memo {
                memo_id: id.clone(),
            }),
            Self::Folder { .. } => None,
        }
    }

    // Prefer the stable target. Some hosts have registered multiple spellings
    // of the same path. Never open a second editor on top of such a draft.
    pub(super) fn tab<'a>(&self, client: &'a Client) -> Option<&'a Tab> {
        let target = self.target()?;
        client
            .tabs
            .iter()
            .find(|t| t.opening.target == target)
            .or_else(|| {
                let Self::File { file } = self else {
                    return None;
                };
                client.tabs.iter().find(|t| {
                    t.document.as_ref().is_some_and(|d| {
                        same_scope(&file.locator, &d.locator)
                            && same_path(&file.locator.relative_path, &d.locator.relative_path)
                    })
                })
            })
    }

    // Only a deliberate Open reaches the existing read route. GetDocument alone
    // can still succeed after access is revoked. Keep only the revision.
    async fn check(&self, address: SocketAddr) -> Option<String> {
        match self {
            Self::File { file } => {
                let document_id = file.id.clone();
                let request = Request::GetDocument {
                    document_id: document_id.clone(),
                };
                if !matches!(wire::command(address, &request).await,
                    Ok(Response::Document { document }) if document.id == file.id && document.locator == file.locator)
                {
                    return None;
                }
                // An empty revision can never match a digest. The first event
                // rechecks access without fetching a second copy of the file.
                // command uses a bounded, non-pooled connection for WatchFile.
                let request = Request::WatchFile {
                    document_id,
                    revision: String::new(),
                };
                match wire::command(address, &request).await {
                    Ok(Response::FileChanged {
                        document_id,
                        revision: Some(revision),
                    }) if document_id == file.id && !revision.is_empty() => Some(revision),
                    _ => None,
                }
            }
            Self::Folder { root, .. } => document_roots_with_legacy(address)
                .await
                .is_ok_and(|roots| {
                    roots
                        .iter()
                        .any(|r| r.toryo_id == root.toryo_id && r.root_id == root.root_id)
                })
                .then(String::new),
            Self::Memo { id } => {
                match wire::command(
                    address,
                    &Request::GetMemo {
                        memo_id: id.clone(),
                    },
                )
                .await
                {
                    Ok(Response::Memo { memo }) if memo.id == *id => {
                        Some(memo.revision.to_string())
                    }
                    _ => None,
                }
            }
        }
    }
}

fn path(profile: &Path, address: SocketAddr) -> PathBuf {
    let endpoint = Sha256::digest(address.to_string());
    profile
        .join("research-desk")
        .join(format!("pins-{endpoint:x}.json"))
}

fn read(path: &Path) -> anyhow::Result<Vec<Resource>> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

// Merge against the latest order under the same kind of lock as Resume.
// Malformed data stays untouched and a failed write never changes the UI list.
fn change(path: &Path, resource: Resource, add: bool) -> anyhow::Result<Vec<Resource>> {
    fs::create_dir_all(path.parent().unwrap())?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.try_lock()?;
    let mut items = read(path)?;
    if add {
        let index = items
            .iter()
            .position(|r| r.same(&resource))
            .unwrap_or(items.len());
        items.retain(|r| !r.same(&resource));
        items.insert(index, resource);
    } else {
        items.retain(|r| !r.same(&resource));
    }
    crate::preferences::save(path, &items)?;
    Ok(items)
}

pub(super) struct PinAdded;

#[derive(Default)]
pub(super) struct Pins {
    pub items: Vec<Resource>,
    pub disk_error: bool,
    pub unavailable: Option<Resource>,
    pub opening: Option<Resource>,
}

impl Pins {
    pub fn reload(&mut self, address: SocketAddr) {
        self.opening = None;
        self.unavailable = None;
        let items = read(&path(&client_state_dir(), address));
        self.disk_error = items.is_err();
        self.items = items.unwrap_or_default();
    }
}

impl Client {
    pub(crate) fn set_desk_pin(
        &mut self,
        resource: Resource,
        add: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pins = &mut self.research.pins;
        match change(
            &path(&client_state_dir(), self.address),
            resource.clone(),
            add,
        ) {
            Ok(items) => {
                pins.items = items;
                pins.disk_error = false;
                if pins.opening.as_ref().is_some_and(|r| r.same(&resource)) {
                    pins.opening = None;
                }
                if pins.unavailable.as_ref().is_some_and(|r| r.same(&resource)) {
                    pins.unavailable = None;
                }
                if add && (!self.research.active || self.research.questions) {
                    window.push_notification(
                        Notification::success(self.locale.text("desk-added"))
                            .placement(gpui_kit::Anchor::BottomCenter)
                            .id::<PinAdded>(),
                        cx,
                    );
                }
            }
            Err(_) => {
                pins.disk_error = true;
                window.push_notification(
                    Notification::warning(self.locale.text("desk-disk")).id::<Pins>(),
                    cx,
                );
            }
        }
        cx.notify();
    }

    pub(super) fn open_resource(
        &mut self,
        resource: Resource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs_available() || window.has_marked_text(cx) {
            return;
        }
        self.local_selection_version += 1;
        let selection = self.local_selection_version;
        let address = self.address;
        let editor = resource.tab(self).and_then(Resource::from_tab);
        self.research.pins.opening = Some(resource.clone());
        self.research.pins.unavailable = None;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let revision = resource.check(address).await;
            let allowed = revision.is_some()
                && match &editor {
                    // A second ID for the same path must have its own current grant.
                    Some(other) if other != &resource => {
                        other.same(&resource)
                            && other.target() != resource.target()
                            && other.check(address).await.is_some()
                    }
                    _ => true,
                };
            let resume = if allowed && editor.is_none() {
                revision.as_deref().and_then(|rev| {
                    view.update_in(cx, |this, _, _| {
                        if this.local_selection_version != selection
                            || this.address != address
                            || this.research.pins.opening.as_ref() != Some(&resource)
                        {
                            return None;
                        }
                        this.research.history.reader_position(&resource, rev)
                    })
                    .ok()
                    .flatten()
                })
            } else {
                None
            };
            let study = match (&resource, &resume) {
                (
                    Resource::File { file },
                    Some(recent::Spot::Reader {
                        study: Some(study), ..
                    }),
                ) if crate::files_tab::is_study_sibling(file, study) => {
                    let item = Resource::File {
                        file: study.clone(),
                    };
                    item.check(address).await.map(|_| study.clone())
                }
                _ => None,
            };
            let _ = view.update_in(cx, |this, window, cx| {
                if this.local_selection_version != selection
                    || this.address != address
                    || !this.research.active
                    || this.research.questions
                    || this.research.pins.opening.as_ref() != Some(&resource)
                {
                    return;
                }
                this.research.pins.opening = None;
                cx.notify();
                if !this.tabs_available()
                    || this.sidebar_search.visible
                    || window.has_active_dialog(cx)
                {
                    return;
                }
                if !allowed || resource.tab(this).and_then(Resource::from_tab) != editor {
                    this.research.pins.unavailable = Some(resource);
                    return;
                }
                if let Resource::Folder { root, path } = resource {
                    this.open_folder_overview(root, path, window, cx);
                } else if resume.is_some() {
                    if let Resource::File { file } = resource {
                        this.open_desk_reader(file, study, window, cx);
                    }
                } else if let Some(target) = editor.as_ref().unwrap_or(&resource).target() {
                    // open_tab selects an existing editor, including a dirty one.
                    this.open_tab(target, window, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: &str, host: &str, root: &str, relative: &str) -> Resource {
        Resource::File {
            file: DocumentFile {
                id: id.into(),
                locator: DocumentLocator {
                    toryo_id: host.into(),
                    root_id: root.into(),
                    relative_path: relative.into(),
                },
            },
        }
    }

    #[test]
    fn pins_are_local_ordered_and_idempotent_across_entry_points() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let address = "127.0.0.1:1234".parse()?;
        let storage = path(dir.path(), address);
        let manuscript = file("a", "host", "papers", "report.tex");
        let memo = Resource::Memo { id: "a".into() };
        let folder = Resource::Folder {
            root: DocumentRoot {
                toryo_id: "host".into(),
                root_id: "papers".into(),
                name: "Field work".into(),
            },
            path: "notes".into(),
        };
        let items = [manuscript.clone(), memo.clone(), folder.clone()];
        for resource in items.iter().chain(items.iter().rev()) {
            change(&storage, resource.clone(), true)?;
        }
        assert!(read(&storage)? == items);
        assert!(read(&path(&dir.path().join("other"), address))?.is_empty());
        assert!(read(&path(dir.path(), "127.0.0.1:1235".parse()?))?.is_empty());
        let payload = fs::read_to_string(&storage)?;
        for field in [
            "text",
            "body",
            "thread_id",
            "revision",
            "parent",
            "generation",
        ] {
            assert!(!payload.contains(&format!("\"{field}\"")));
        }
        change(&storage, memo.clone(), false)?;
        assert!(read(&storage)? == [manuscript.clone(), folder.clone()]);
        change(&storage, memo.clone(), true)?;
        assert!(read(&storage)? == [manuscript, folder, memo]);
        Ok(())
    }

    #[test]
    fn scope_and_host_path_rules_distinguish_same_names() {
        let a = file("doc", "one", "papers", "draft/slides.tex");
        assert!(a.same(&file("doc", "one", "papers", "final/slides.tex")));
        assert!(!a.same(&file("doc", "two", "papers", "draft/slides.tex")));
        assert!(!a.same(&file("doc", "one", "other", "draft/slides.tex")));
        assert!(!a.same(&file("second", "one", "papers", "final/slides.tex")));
        assert!(same_path(r"C:\Papers\Main.pdf", "c:/papers/main.pdf"));
        assert!(same_path(r"\\server\Volume\Notes", "//SERVER/volume/notes"));
        assert!(!same_path("/papers/Main.pdf", "/papers/main.pdf"));
        assert!(!same_path(r"/papers/a\b", "/papers/a/b"));
    }

    #[test]
    fn project_labels_respect_host_and_root_boundaries() {
        let folder = Resource::Folder {
            root: DocumentRoot {
                toryo_id: "build".into(),
                root_id: "projects".into(),
                name: "Projects".into(),
            },
            path: r"D:\Lab\Parser".into(),
        };
        let mut loc = DocumentLocator {
            toryo_id: "build".into(),
            root_id: "projects".into(),
            relative_path: "d:/lab/parser/src/main.rs".into(),
        };
        assert!(folder.is_folder_at(&loc, "d:/lab/parser"));
        assert!(!folder.is_folder_at(&loc, "d:/lab/parser2"));
        loc.toryo_id = "other".into();
        assert!(!folder.is_folder_at(&loc, "d:/lab/parser"));
        loc.toryo_id = "build".into();
        loc.root_id = "other".into();
        assert!(!folder.is_folder_at(&loc, "d:/lab/parser"));
    }

    #[test]
    fn a_cached_id_is_not_a_grant_and_changed_bindings_stop_before_watch() {
        use fuzukue_server_protocol::{negotiation::Hello, Document};
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let item = file("doc", "one", "papers", "draft/slides.tex");
        let Resource::File { file } = item.clone() else {
            unreachable!()
        };
        let peer = std::thread::spawn(move || {
            // Only the two matching lookups may ask for the current revision.
            // No file reads, chat requests or directory listings are expected.
            for step in 0..5 {
                let mut socket = BufReader::new(listener.accept().unwrap().0);
                let mut line = String::new();
                socket.read_line(&mut line).unwrap();
                let Request::Hello { offer } = serde_json::from_str(&line).unwrap() else {
                    panic!()
                };
                let ack = Hello::local(&[]).negotiate(&offer).unwrap();
                writeln!(
                    socket.get_mut(),
                    "{}",
                    serde_json::to_string(&Response::HelloAck { ack }).unwrap()
                )
                .unwrap();
                line.clear();
                socket.read_line(&mut line).unwrap();
                let response = match (step, serde_json::from_str::<Request>(&line).unwrap()) {
                    (0 | 2 | 4, Request::GetDocument { document_id }) if document_id == "doc" => {
                        let mut locator = file.locator.clone();
                        if step == 4 {
                            locator.root_id = "other".into();
                        }
                        Response::Document {
                            document: Document {
                                id: document_id,
                                locator,
                                display_name: "slides.tex".into(),
                                parent: None,
                            },
                        }
                    }
                    (
                        1 | 3,
                        Request::WatchFile {
                            document_id,
                            revision,
                        },
                    ) if document_id == "doc" && revision.is_empty() => Response::FileChanged {
                        document_id,
                        revision: (step == 1).then(|| "f".repeat(64)),
                    },
                    _ => panic!("unexpected desk request"),
                };
                writeln!(
                    socket.get_mut(),
                    "{}",
                    serde_json::to_string(&response).unwrap()
                )
                .unwrap();
            }
        });
        assert_eq!(smol::block_on(item.check(address)), Some("f".repeat(64)));
        assert!(smol::block_on(item.check(address)).is_none());
        assert!(smol::block_on(item.check(address)).is_none());
        peer.join().unwrap();
    }

    #[test]
    fn unreadable_data_survives_pin_and_unpin() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let storage = dir.path().join("pins.json");
        fs::write(&storage, "bad json")?;
        for add in [true, false] {
            assert!(change(&storage, Resource::Memo { id: "m".into() }, add).is_err());
            assert_eq!(fs::read_to_string(&storage)?, "bad json");
        }
        Ok(())
    }
}
