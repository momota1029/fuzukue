//! The launcher hands this process a separate key for each server it owns.
//! A TLS server can also allow folder controls, independently of desktop access.
use super::*;
use crate::appearance::rgb;
use file_dialog::Servers;
use fuzukue_v3::{DesktopFolders, FolderAction};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex, WindowExt as _,
    },
    div, App,
};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    OnceLock, RwLock,
};

static VERSION: AtomicUsize = AtomicUsize::new(0);
pub fn version() -> usize {
    VERSION.load(Ordering::Relaxed)
}

static KEYS: OnceLock<RwLock<HashMap<SocketAddr, String>>> = OnceLock::new();

fn keys() -> &'static RwLock<HashMap<SocketAddr, String>> {
    KEYS.get_or_init(Default::default)
}

pub(super) fn attach(addr: SocketAddr, key: String) {
    keys().write().unwrap().insert(addr, key);
}

pub(super) fn detach(addr: SocketAddr) {
    keys().write().unwrap().remove(&addr);
}

pub fn init() {
    // Before GPUI, background threads, or launching any child process.
    if let Ok(value) = std::env::var("FUZUKUE_DESKTOP") {
        std::env::remove_var("FUZUKUE_DESKTOP");
        let keys = value
            .split(';')
            .filter_map(|item| {
                let (addr, key) = item.split_once('=')?;
                let addr = addr.parse::<SocketAddr>().ok()?;
                (addr.ip().is_loopback()
                    && key.len() == 32
                    && key.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| (addr, key.to_owned()))
            })
            .collect();
        let _ = KEYS.set(RwLock::new(keys));
    }
}

pub(super) fn key(server: &Endpoint) -> Option<String> {
    keys().read().unwrap().get(&server.address()).cloned()
}
// Only an explicit busy reply from the launcher-owned server keeps us
// around. On disconnect never reconnect with the old launch secret.
pub(super) fn drain(server: &Endpoint, key: String) {
    let mut connection = server.connection();
    loop {
        match connection.call(Request::DesktopIdle { key: key.clone() }) {
            Err(error) if error.to_string() == "work in progress" => {
                std::thread::sleep(std::time::Duration::from_millis(600));
            }
            _ => break,
        }
    }
}

// Never grant other launcher-only operations to a remote workspace manager.
fn manager_key(server: &Endpoint) -> Option<String> {
    if server.manages_workspaces() {
        Some(String::new())
    } else {
        key(server)
    }
}
pub fn available(servers: &Servers) -> bool {
    servers
        .items
        .iter()
        .any(|(_, server)| manager_key(server).is_some())
}
type Done = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub fn open(mut servers: Servers, done: Option<Done>, w: &mut Window, cx: &mut App) {
    if servers
        .items
        .get(servers.current)
        .is_none_or(|(_, s)| manager_key(s).is_none())
    {
        let Some(i) = servers
            .items
            .iter()
            .position(|(_, s)| manager_key(s).is_some())
        else {
            return;
        };
        servers.current = i;
    }
    let panel = cx.new(|cx: &mut Context<Manager>| {
        let address = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-folder-path")));
        let name = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-root-name")));
        cx.subscribe_in(&address, w, |s, _, e, w, cx| match e {
            InputEvent::PressEnter { .. } if !w.has_marked_text(cx) => s.go(w, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        let mut s = Manager {
            servers,
            address,
            name,
            listing: Default::default(),
            busy: false,
            error: String::new(),
            removing: None,
            done,
        };
        s.browse("", w, cx);
        s
    });
    w.open_dialog(cx, move |d, w, _| {
        let close = panel.clone();
        d.title(tr!("v3-manage-roots"))
            .w((w.viewport_size().width - px(44.)).min(px(740.)))
            .on_ok(|_, _, _| false)
            .on_close(move |_, w, cx| {
                let s = close.read(cx);
                if let Some(done) = s.done.clone() {
                    let id = s.servers.current;
                    done(id, w, cx)
                }
            })
            .child(panel.clone())
    });
}

struct Manager {
    servers: Servers,
    address: Entity<InputState>,
    name: Entity<InputState>,
    listing: DesktopFolders,
    busy: bool,
    error: String,
    removing: Option<String>,
    done: Option<Done>,
}

impl Manager {
    fn go(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let path = self.address.read(cx).value();
        self.browse(&path, w, cx);
    }
    fn browse(&mut self, path: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.send(
            FolderAction::Browse {
                path: path.to_owned(),
            },
            w,
            cx,
        )
    }
    fn send(&mut self, action: FolderAction, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let endpoint = &self.servers.items[self.servers.current].1;
        let Some(key) = manager_key(endpoint) else {
            return;
        };
        let mut remote = endpoint.connection();
        let browsing = matches!(action, FolderAction::Browse { .. });
        self.busy = true;
        self.removing = None;
        self.error.clear();
        cx.notify();
        cx.spawn_in(w, async move |manager, cx| {
            let reply =
                smol::unblock(move || remote.call(Request::DesktopFolders { key, action })).await;
            let _ = manager.update_in(cx, |s, w, cx| {
                s.busy = false;
                match reply {
                    Ok(Reply::DesktopFolders(info)) if browsing => {
                        let label = leaf(&info.folder);
                        s.address
                            .update(cx, |e, cx| e.set_value(info.folder.clone(), w, cx));
                        s.name
                            .update(cx, |e, cx| e.set_value(label.to_owned(), w, cx));
                        s.listing = info;
                    }
                    Ok(Reply::DesktopFolders(info)) => {
                        s.listing.registered = info.registered;
                        VERSION.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(Reply::Error { message }) => s.error = message,
                    Err(e) => s.error = e.to_string(),
                    _ => s.error = tr!("v3-action-failed").into(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
fn leaf(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn copy_path(id: String, path: &str) -> Button {
    let path = path.to_owned();
    Button::new(id)
        .ghost()
        .label(tr!("v3-copy"))
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(path.clone()))
        })
}

impl Render for Manager {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tabs = h_flex().gap_2();
        for (id, (name, endpoint)) in self.servers.items.iter().enumerate() {
            if manager_key(endpoint).is_none() {
                continue;
            }
            tabs = tabs.child(
                Button::new(format!("root-host-{id}"))
                    .label(name.clone())
                    .disabled(self.busy)
                    .when(self.servers.current == id, |b| b.primary())
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.servers.current = id;
                        s.listing = DesktopFolders::default();
                        s.browse("", w, cx);
                    })),
            );
        }
        let mut folders = v_flex()
            .id("folder-children")
            .overflow_y_scroll()
            .flex_1()
            .h_full()
            .min_w_0()
            .gap_1();
        for (i, path) in self.listing.children.iter().enumerate() {
            let path = path.clone();
            folders = folders.child(
                Button::new(format!("folder-child-{i}"))
                    .ghost()
                    .flex_none()
                    .justify_start()
                    .disabled(self.busy)
                    .label(leaf(&path).to_owned())
                    .on_click(cx.listener(move |s, _, w, cx| s.browse(&path, w, cx))),
            );
        }
        let mut roots = v_flex()
            .id("registered-roots")
            .overflow_y_scroll()
            .flex_1()
            .h_full()
            .min_w_0()
            .gap_2()
            .when(
                self.listing.registered.is_empty() && self.listing.fixed.is_empty(),
                |v| v.child(tr!("v3-root-none")),
            );
        for (i, (name, path)) in self.listing.registered.iter().enumerate() {
            let name = name.clone();
            let remove = self.removing.as_ref() == Some(&name);
            roots = roots.child(
                v_flex()
                    .flex_none()
                    .items_start()
                    .gap_1()
                    .rounded_md()
                    .p_2()
                    .bg(rgb(0xf6f8f7))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().font_semibold().child(name.clone()))
                            .child(copy_path(format!("copy-user-{i}"), path)),
                    )
                    .child(div().text_sm().whitespace_normal().child(path.clone()))
                    .when(remove, |d| {
                        d.child(
                            div()
                                .text_sm()
                                .whitespace_normal()
                                .child(tr!("v3-root-remove-tip")),
                        )
                    })
                    .child(
                        Button::new(format!("remove-root-{i}"))
                            .label(tr!("v3-root-remove"))
                            .disabled(self.busy)
                            .when(remove, |b| b.danger())
                            .on_click(cx.listener(move |s, _, w, cx| {
                                if remove {
                                    s.send(FolderAction::Remove { name: name.clone() }, w, cx)
                                } else {
                                    s.removing = Some(name.clone());
                                    cx.notify()
                                }
                            })),
                    ),
            );
        }
        for (i, (name, path)) in self
            .listing
            .fixed
            .iter()
            .map(|(n, p)| (n.as_str(), p))
            .chain(std::iter::once((
                tr!("v3-draft-folder"),
                &self.listing.drafts,
            )))
            .filter(|(_, p)| !p.is_empty())
            .enumerate()
        {
            roots = roots.child(
                v_flex()
                    .flex_none()
                    .p_2()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(0xe1e8e5))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().font_semibold().child(name.to_owned()))
                            .child(copy_path(format!("copy-built-in-{i}"), path)),
                    )
                    .child(div().text_sm().whitespace_normal().child(path.clone())),
            );
        }
        let can_add = !self.busy
            && self.listing.parent.is_some()
            && self.address.read(cx).value().as_str() == self.listing.folder
            && !self.name.read(cx).value().trim().is_empty()
            && !self
                .listing
                .registered
                .values()
                .chain(self.listing.fixed.values())
                .any(|p| p == &self.listing.folder);
        v_flex()
            .w_full()
            .gap_3()
            .child(tabs)
            .child(
                div().text_sm().whitespace_normal().child(
                    if self.servers.items[self.servers.current]
                        .1
                        .manages_workspaces()
                    {
                        tr!("v3-root-remote-hint")
                    } else {
                        tr!("v3-root-hint")
                    },
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("root-home")
                            .label(tr!("v3-root-home"))
                            .disabled(self.busy)
                            .on_click(cx.listener(|s, _, w, cx| s.browse("", w, cx))),
                    )
                    .child(
                        Button::new("root-parent")
                            .label("↑")
                            .disabled(self.busy || self.listing.parent.is_none())
                            .on_click(cx.listener(|s, _, w, cx| {
                                if let Some(path) = s.listing.parent.clone() {
                                    s.browse(&path, w, cx)
                                }
                            })),
                    )
                    .child(div().flex_1().min_w_0().child(Input::new(&self.address)))
                    .child(
                        Button::new("root-go")
                            .label(tr!("v3-root-go"))
                            .disabled(self.busy)
                            .on_click(cx.listener(|s, _, w, cx| s.go(w, cx))),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .h((w.viewport_size().height - px(390.)).clamp(px(88.), px(268.)))
                    .gap_3()
                    .child(folders)
                    .child(roots),
            )
            .when(self.busy, |d| d.child(tr!("v3-loading")))
            .when(!self.error.is_empty(), |d| {
                d.child(
                    div()
                        .text_color(rgb(0xa2372b))
                        .whitespace_normal()
                        .child(self.error.clone()),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.name)))
                    .child(
                        Button::new("root-add")
                            .primary()
                            .label(tr!("v3-root-add"))
                            .disabled(!can_add)
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.send(
                                    FolderAction::Add {
                                        path: s.listing.folder.clone(),
                                        name: s.name.read(cx).value().trim().to_owned(),
                                    },
                                    w,
                                    cx,
                                )
                            })),
                    )
                    .child(
                        Button::new("root-close")
                            .label(tr!("v3-root-done"))
                            .disabled(self.busy)
                            .on_click(cx.listener(|s, _, w, cx| {
                                w.close_dialog(cx);
                                if let Some(done) = s.done.take() {
                                    done(s.servers.current, w, cx)
                                }
                            })),
                    ),
            )
    }
}

/// Only endpoints started together by this desktop can participate. The
/// conversation server never learns how to connect to, or manage, a peer.
#[derive(Clone)]
pub(super) struct Chat {
    host: Endpoint,
    peers: HashMap<String, (Endpoint, String)>,
}

impl Desk {
    pub(super) fn direct_chat(&self) -> Option<Chat> {
        key(&self.config.endpoint)?;
        Some(Chat {
            host: self.config.endpoint.clone(),
            peers: HashMap::new(),
        })
    }

    pub(super) fn desktop_chat(&self, cx: &Cx) -> Option<Chat> {
        if self.legacy_development() || !is_dialogue(&self.file) {
            if !is_dialogue(&self.file) && !self.chat_permission().is_some_and(|p| p.commands()) {
                return None;
            }
            return self.direct_chat();
        }
        self.tabs.desktop_projects.as_ref()?;
        let mut peers = HashMap::new();
        if let Some(workspace) = self.workspace.upgrade() {
            for (id, desk) in workspace.read(cx).desks.iter().enumerate() {
                if id == self.servers.current {
                    continue;
                }
                let (name, server) = &self.servers.items[id];
                if name.contains(':') || key(server).is_none() {
                    continue;
                }
                if let Some(roots) = &desk.read(cx).tabs.desktop_projects {
                    for alias in roots {
                        peers.insert(format!("{name}:{alias}"), (server.clone(), alias.clone()));
                    }
                }
            }
        }
        Some(Chat {
            host: self.config.endpoint.clone(),
            peers,
        })
    }
}

impl Chat {
    pub(super) fn has_peers(&self) -> bool {
        !self.peers.is_empty()
    }
    pub(super) fn ask(&self, mut request: Request) -> Result<Reply> {
        use fuzukue_v3::{wire, DesktopChat, WorkspaceQuery};
        let Request::Ask { desktop, .. } = &mut request else {
            bail!("Expected a dialogue")
        };
        *desktop = Some(DesktopChat {
            key: key(&self.host).context("Desktop unavailable")?,
            peers: self.peers.keys().cloned().collect(),
        });
        // Reserve a separate connection for this turn. No workspace reads
        // block UI synchronization, even behind WSL NAT.
        let mut pipe = self.host.connect()?;
        wire::write(&mut pipe, &request)?;
        let reply: Reply = wire::read(&mut pipe)?;
        if let Reply::Error { message } = reply {
            bail!("{message}")
        }
        if !self.peers.is_empty() && matches!(reply, Reply::Accepted) {
            let peers = self.peers.clone();
            std::thread::spawn(move || {
                while let Ok(call) = wire::read::<Option<WorkspaceQuery>>(&mut pipe) {
                    let response = if let Some(mut query) = call {
                        let result = peers.get(&query.workspace).and_then(|(server, alias)| {
                            query.workspace = alias.clone();
                            server
                                .book_connection()
                                .call(Request::WorkspaceQuery {
                                    key: key(server)?,
                                    query,
                                })
                                .ok()
                        });
                        result.unwrap_or_else(|| Reply::Error {
                            message: "Workspace unavailable".into(),
                        })
                    } else {
                        Reply::Accepted
                    };
                    if wire::write(&mut pipe, &response).is_err() {
                        break;
                    }
                }
            });
        }
        Ok(reply)
    }
}
