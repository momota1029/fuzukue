//! A window-local chooser. Directory work runs outside GPUI and no local
//! destination is ever sent to the typesetting server.
mod choice;
mod paths;
mod server;

use crate::appearance::rgb;
pub(super) use choice::Choice;
use choice::{Folder, Purpose};
use futures::channel::oneshot;
use fuzukue_v3::wire::Endpoint;
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex, Icon, Sizable as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, uniform_list, AnyElement, App, Context, Entity, Focusable as _, UniformListScrollHandle,
    Window,
};
use paths::Target;
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

const GREEN: u32 = 0x126759;
const MUTED: u32 = 0x657876;
const LINE: u32 = 0xe1e8e5;
const ACTIVE: u32 = 0xe5f3ee;

#[derive(Clone)]
pub(super) struct Servers {
    pub current: usize,
    pub items: Vec<(String, Endpoint)>,
}

impl Servers {
    pub(super) fn endpoint(&self, server: usize) -> anyhow::Result<&Endpoint> {
        self.items
            .get(server)
            .map(|(_, endpoint)| endpoint)
            .ok_or_else(|| anyhow::anyhow!(tr!("v3-choose-server")))
    }
    pub(super) fn name(&self, server: usize) -> &str {
        self.items
            .get(server)
            .map_or(tr!("v3-server"), |(name, _)| name)
    }
}

struct Picker {
    purpose: Purpose,
    servers: Servers,
    suggested: String,
    roots: Vec<String>,
    initial_root: Option<String>,
    result: Option<oneshot::Sender<Choice>>,
    places: Vec<(String, PathBuf)>,
    folder: Folder,
    address: Entity<InputState>,
    name: Entity<InputState>,
    entries: Rc<Vec<paths::Entry>>,
    scroll: UniformListScrollHandle,
    all: bool,
    error: Option<String>,
    pending: Option<Arc<AtomicBool>>,
    overwrite: Option<Choice>,
    confirm_focus: gpui_kit::FocusHandle,
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.cancel_read()
    }
}

pub(super) fn open_manuscript(
    servers: Servers,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    choose(servers, Purpose::Manuscript, "", w, cx)
}

pub(super) fn in_workspace(
    servers: Servers,
    name: &str,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    choose(servers, Purpose::Manuscript, name, w, cx)
}

pub(super) fn save_manuscript(
    servers: Servers,
    suggested: &str,
    draft: bool,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    let purpose = if draft {
        Purpose::NameDraft(servers.current)
    } else {
        Purpose::Save("yu")
    };
    choose(servers, purpose, suggested, w, cx)
}

pub(super) fn image(w: &mut Window, cx: &mut App) -> oneshot::Receiver<Choice> {
    choose(
        Servers {
            current: 0,
            items: vec![],
        },
        Purpose::Image,
        "",
        w,
        cx,
    )
}

pub(super) fn app_source(w: &mut Window, cx: &mut App) -> oneshot::Receiver<Choice> {
    choose(
        Servers {
            current: 0,
            items: vec![],
        },
        Purpose::AppSource,
        "",
        w,
        cx,
    )
}

pub(super) fn material(
    servers: Servers,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    choose(servers, Purpose::Material, "", w, cx)
}

pub(super) fn project(
    servers: &Servers,
    library: bool,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    folder(
        servers,
        if library {
            Purpose::Library
        } else {
            Purpose::Project
        },
        w,
        cx,
    )
}
pub(super) fn development(
    servers: &Servers,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    folder(servers, Purpose::Development, w, cx)
}
fn folder(
    servers: &Servers,
    purpose: Purpose,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    let server = servers.items[servers.current].clone();
    choose(
        Servers {
            current: 0,
            items: vec![server],
        },
        purpose,
        "",
        w,
        cx,
    )
}
pub(super) fn copy_folder(
    servers: Servers,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    choose(servers, Purpose::FolderCopy, "", w, cx)
}

pub(super) fn save_as(
    servers: Servers,
    format: &'static str,
    suggested: &str,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    let leaf = suggested.rsplit(['/', '\\']).next().unwrap_or_default();
    choose(servers, Purpose::Save(format), leaf, w, cx)
}

/// Dropping the sender is cancellation, including Escape, outside click,
/// window teardown and dismissal while a slow share is still responding.
fn choose(
    servers: Servers,
    purpose: Purpose,
    suggested: &str,
    w: &mut Window,
    cx: &mut App,
) -> oneshot::Receiver<Choice> {
    let (tx, rx) = oneshot::channel();
    let initial_root = (matches!(purpose, Purpose::Manuscript) && !suggested.is_empty())
        .then(|| suggested.to_owned());
    let suggested = if initial_root.is_some() {
        ""
    } else {
        suggested
    };
    let picker = cx.new(|cx: &mut Context<Picker>| {
        let owner = cx.weak_entity();
        let window_id = w.window_handle().window_id();
        let keys = cx.intercept_keystrokes(move |event, w, cx| {
            if event.keystroke.key == "escape"
                && window_id == w.window_handle().window_id()
                && w.has_active_dialog(cx)
                && !w.has_marked_text(cx)
            {
                let _ = owner.update(cx, |this, cx| {
                    if this.result.is_some() {
                        this.cancel();
                        cx.stop_propagation();
                        w.close_dialog(cx);
                    }
                });
            }
        });
        cx.on_release(move |_, _| drop(keys)).detach();
        let address = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-folder-path")));
        let name = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(if matches!(purpose, Purpose::FolderCopy) {
                    tr!("v3-folder-copy-name")
                } else {
                    tr!("v3-name-or-path")
                })
                .default_value(suggested.to_owned())
        });
        for (field, location) in [(&address, true), (&name, false)] {
            cx.subscribe_in(field, w, move |this, _, event, w, cx| match event {
                InputEvent::PressEnter { .. } if !w.has_marked_text(cx) => {
                    this.submit(location, w, cx)
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            })
            .detach();
        }
        if purpose.device_allowed() {
            cx.spawn_in(w, async move |picker, cx| {
                let places = smol::unblock(paths::places).await;
                let _ = picker.update_in(cx, |this, w, cx| {
                    this.places = places;
                    if matches!(&this.folder, Folder::Local(p) if p.as_os_str().is_empty())
                        && this.pending.is_none()
                        && this.address.read(cx).value().is_empty()
                    {
                        this.browse(this.home(), w, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        Picker {
            purpose,
            servers,
            suggested: suggested.to_owned(),
            roots: vec![],
            initial_root,
            result: Some(tx),
            places: vec![],
            folder: if purpose.device_allowed() {
                Folder::Local(PathBuf::new())
            } else {
                Folder::Server(String::new())
            },
            address,
            name,
            entries: Rc::default(),
            scroll: UniformListScrollHandle::new(),
            all: false,
            error: None,
            pending: None,
            overwrite: None,
            confirm_focus: cx.focus_handle(),
        }
    });
    let title = match purpose {
        Purpose::Library => tr!("v3-bind-library"),
        Purpose::Development => tr!("v3-dev-folder"),
        Purpose::AppSource => tr!("v3-apps-picker"),
        Purpose::Project => tr!("v3-choose-project"),
        Purpose::FolderCopy => tr!("v3-folder-copy"),
        Purpose::Save("pdf") => tr!("v3-save-pdf"),
        Purpose::Save("tex") => tr!("v3-save-tex"),
        Purpose::Save("zip") => tr!("v3-save-tex-zip"),
        Purpose::Save(_) => tr!("v3-save-manuscript"),
        Purpose::NameDraft(_) => tr!("v3-save-draft-as"),
        Purpose::Manuscript => tr!("v3-open-manuscript"),
        Purpose::Material => tr!("v3-open-material"),
        Purpose::Image => tr!("v3-insert-image"),
    };
    let dialog = picker.clone();
    w.open_dialog(cx, move |d, w, _| {
        let close = dialog.downgrade();
        d.title(title)
            .w((w.viewport_size().width - px(42.)).min(px(780.)))
            .close_button(false)
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, cx| {
                let _ = close.update(cx, |this, _| this.cancel());
            })
            .child(dialog.clone())
    });
    if !purpose.device_allowed() {
        picker.update(cx, |this, cx| this.submit(true, w, cx));
    }
    let name = picker.read(cx).name.clone();
    name.update(cx, |e, cx| {
        e.focus(w, cx);
        e.select_all(w, cx)
    });
    rx
}

enum Outcome {
    Listing(Folder, Vec<paths::Entry>),
    File(Choice),
}

impl Picker {
    fn cancel_read(&mut self) {
        if let Some(flag) = self.pending.take() {
            flag.store(true, Ordering::Relaxed);
        }
    }
    fn cancel(&mut self) {
        self.result.take();
        self.cancel_read();
    }
    fn done(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(tx) = self.result.take() {
            let _ = tx.send(choice);
            w.close_dialog(cx);
        }
    }
    fn home(&self) -> Folder {
        Folder::Local(
            self.places
                .iter()
                .find(|(name, _)| name == tr!("v3-documents"))
                .or_else(|| self.places.first())
                .map(|(_, p)| p.clone())
                .unwrap_or_else(std::env::temp_dir),
        )
    }
    fn switch(&mut self, server: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) || self.overwrite.is_some() {
            return;
        }
        self.folder = if let Some(i) = server {
            self.servers.current = i;
            Folder::Server(String::new())
        } else if self.purpose.device_allowed() {
            self.home()
        } else {
            return;
        };
        self.entries = Rc::default();
        self.roots.clear();
        self.initial_root = None;
        self.name.update(cx, |e, cx| {
            e.set_value(self.suggested.clone(), w, cx);
            e.focus(w, cx);
            e.select_all(w, cx);
        });
        self.browse(self.folder.clone(), w, cx)
    }
    fn browse(&mut self, folder: Folder, w: &mut Window, cx: &mut Context<Self>) {
        self.address
            .update(cx, |e, cx| e.set_value(folder.address(), w, cx));
        self.submit(true, w, cx)
    }
    fn submit(&mut self, address: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.overwrite.is_some() || w.has_marked_text(cx) {
            return;
        }
        let folder = self.folder.clone();
        let browse = address;
        self.cancel_read();
        self.error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.pending = Some(cancel.clone());
        let (purpose, all) = (self.purpose, self.all);
        let servers = self.servers.clone();
        let roots = self.roots.clone();
        let address = self.address.read(cx).value();
        let name = self.name.read(cx).value();
        cx.notify();
        cx.spawn_in(w, async move |picker, cx| {
            let stop = cancel.clone();
            let directory = address.clone();
            let filename = name.clone();
            let result = smol::unblock(move || -> anyhow::Result<_> {
                let Folder::Local(folder) = folder else {
                    return server::submit(
                        &servers,
                        &roots,
                        purpose,
                        all,
                        &directory,
                        (!browse).then_some(filename.as_str()),
                    );
                };
                let item = if browse {
                    // "Go" only visits directories. A typo must never start an export.
                    Target::Folder(paths::resolve(&folder, &directory)?)
                } else {
                    let base = if std::path::Path::new(filename.as_str()).is_absolute()
                        || directory.is_empty()
                    {
                        folder
                    } else {
                        paths::resolve(&folder, &directory)?
                    };
                    paths::inspect(paths::resolve(&base, &filename)?, purpose.extension())?
                };
                Ok(match item {
                    Target::Folder(p) => {
                        let list = paths::listing(p, purpose.filter(), all, || {
                            stop.load(Ordering::Relaxed)
                        })?;
                        Outcome::Listing(Folder::Local(list.dir), list.entries)
                    }
                    Target::File(file) => {
                        let choice = Choice::Local(file);
                        purpose.check_name(&choice.name()?)?;
                        Outcome::File(choice)
                    }
                })
            })
            .await;
            let _ = picker.update_in(cx, |this, w, cx| {
                if cancel.load(Ordering::Relaxed) || this.result.is_none() {
                    return;
                }
                this.pending = None;
                cx.notify();
                // A typed path can change while opening a network folder.
                let address_changed = this.address.read(cx).value() != address;
                // Typing a public path while Roots is arriving should not
                // discard the only list of valid aliases or erase the input.
                let top = matches!(&result, Ok(Outcome::Listing(Folder::Server(path), _)) if path.is_empty());
                if (address_changed && !top) || (!browse && this.name.read(cx).value() != name) {
                    return;
                }
                match result {
                    Ok(Outcome::Listing(dir, entries)) => {
                        if matches!(&dir, Folder::Server(path) if path.is_empty()) {
                            this.roots = entries.iter().map(|e| e.name.clone()).collect();
                            if let Some(path) = this.initial_root.take().filter(|name| !address_changed && this.roots.contains(name)) {
                                this.browse(Folder::Server(path), w, cx);
                                return;
                            }
                        }
                        if this.folder != dir
                            && this.purpose.extension().is_none()
                            && this.name.read(cx).value() == name
                        {
                            this.name.update(cx, |e, cx| e.set_value("", w, cx));
                        }
                        this.folder = dir;
                        if !address_changed {
                            this.address.update(cx, |e, cx| e.set_value(this.folder.address(), w, cx));
                        }
                        this.entries = Rc::new(entries);
                        this.scroll = UniformListScrollHandle::new();
                    }
                    Ok(Outcome::File(file)) if file.exists() => {
                        this.overwrite = Some(file);
                        this.confirm_focus.focus(w, cx);
                    }
                    Ok(Outcome::File(file)) => this.done(file, w, cx),
                    Err(e) => this.error = Some(e.to_string()),
                }
            });
        })
        .detach();
    }

    fn rows(&self, cx: &Context<Self>) -> AnyElement {
        if self.entries.is_empty() {
            return div()
                .flex_1()
                .p_3()
                .text_color(rgb(MUTED))
                .child(if self.pending.is_some() {
                    tr!("v3-loading")
                } else if matches!(&self.folder, Folder::Server(path) if path.is_empty()) {
                    tr!("v3-no-shares")
                } else {
                    tr!("v3-no-match")
                })
                .into_any_element();
        }
        let entries = self.entries.clone();
        let owner = cx.weak_entity();
        let name = self.name.read(cx).value();
        uniform_list("files-rows", entries.len(), move |range, _, _| {
            range
                .map(|i| {
                    let entry = &entries[i];
                    let folder = entry.folder;
                    let file = entry.name.clone();
                    let owner = owner.clone();
                    let entries = entries.clone();
                    let icon = if folder {
                        Icon::default().data(include_bytes!("../../assets/icons/folder.svg"))
                    } else {
                        Icon::default().data(include_bytes!("../../assets/icons/file-text.svg"))
                    };
                    h_flex()
                        .id(("files-entry", i))
                        .w_full()
                        .h(px(32.))
                        .px_2()
                        .gap_2()
                        .cursor_pointer()
                        .rounded_md()
                        .when(name.as_str() == file, |e| e.bg(rgb(ACTIVE)))
                        .hover(|e| e.bg(rgb(0xf0f8f5)))
                        .child(icon.with_size(px(16.)).text_color(rgb(if folder {
                            GREEN
                        } else {
                            MUTED
                        })))
                        .child(div().flex_1().min_w_0().truncate().child(file.clone()))
                        .on_click(move |event, w, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if !Rc::ptr_eq(&entries, &this.entries) || this.pending.is_some() {
                                    return;
                                }
                                if folder {
                                    this.browse(this.folder.child(&file), w, cx);
                                } else {
                                    this.address.update(cx, |e, cx| {
                                        e.set_value(this.folder.address(), w, cx)
                                    });
                                    this.name.update(cx, |e, cx| {
                                        e.set_value(file.clone(), w, cx);
                                        e.focus(w, cx)
                                    });
                                    this.error = None;
                                    if event.click_count() >= 2 {
                                        this.submit(false, w, cx)
                                    }
                                    cx.notify();
                                }
                            });
                        })
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .h_full()
        .flex_1()
        .min_w_0()
        .into_any_element()
    }
}

impl Render for Picker {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(file) = &self.overwrite {
            return v_flex()
                .track_focus(&self.confirm_focus)
                .gap_3()
                .child(div().font_semibold().child(tr!("v3-overwrite-confirm")))
                .child(
                    div()
                        .text_color(rgb(MUTED))
                        .whitespace_normal()
                        .child(file.label(&self.servers)),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("files-back").label(tr!("v3-back")).on_click(
                            cx.listener(|this, _, w, cx| {
                                this.overwrite = None;
                                this.name.read(cx).focus_handle(cx).focus(w, cx);
                                cx.notify()
                            }),
                        ))
                        .child(
                            Button::new("files-replace")
                                .label(tr!("v3-overwrite"))
                                .on_click(cx.listener(|this, _, w, cx| {
                                    if let Some(file) = this.overwrite.take() {
                                        this.done(file, w, cx)
                                    }
                                })),
                        ),
                )
                .into_any_element();
        }
        let mut places = v_flex()
            .id("files-places")
            .overflow_y_scroll()
            .h_full()
            .w(px(154.))
            .pr_2()
            .gap_1()
            .border_r_1()
            .border_color(rgb(LINE));
        let server = matches!(self.folder, Folder::Server(_));
        if self.purpose.device_allowed() {
            places = places.child(
                Button::new("files-device")
                    .ghost()
                    .label(tr!("v3-device"))
                    .justify_start()
                    .flex_none()
                    .when(!server, |b| b.bg(rgb(ACTIVE)))
                    .on_click(cx.listener(|this, _, w, cx| this.switch(None, w, cx))),
            );
        }
        for (i, (label, _)) in self.servers.items.iter().enumerate() {
            places = places.child(
                Button::new(format!("files-server-{i}"))
                    .ghost()
                    .justify_start()
                    .flex_none()
                    .accessibility_label(label.clone())
                    .tooltip(label.clone())
                    .child(div().w_full().min_w_0().truncate().child(label.clone()))
                    .when(server && i == self.servers.current, |b| b.bg(rgb(ACTIVE)))
                    .on_click(cx.listener(move |this, _, w, cx| this.switch(Some(i), w, cx))),
            );
        }
        places = places.child(
            div()
                .border_t_1()
                .border_color(rgb(LINE))
                .pt_2()
                .px_2()
                .text_size(px(12.))
                .text_color(rgb(MUTED))
                .child(if server {
                    tr!("v3-shared")
                } else {
                    tr!("v3-location")
                }),
        );
        if server && crate::roots::available(&self.servers) {
            places = places.child(
                Button::new("manage-roots")
                    .ghost()
                    .justify_start()
                    .flex_none()
                    .label(tr!("v3-picker-add-root"))
                    .tooltip(tr!("v3-manage-roots"))
                    .on_click(cx.listener(|s, _, w, cx| {
                        let picker = cx.weak_entity();
                        crate::roots::open(
                            s.servers.clone(),
                            Some(Rc::new(move |id, w, cx| {
                                let _ = picker.update(cx, |s, cx| s.switch(Some(id), w, cx));
                            })),
                            w,
                            cx,
                        )
                    })),
            );
        }
        let locations: Vec<_> = if server {
            self.roots
                .iter()
                .map(|root| (root.clone(), Folder::Server(root.clone())))
                .collect()
        } else {
            self.places
                .iter()
                .map(|(label, dir)| (label.clone(), Folder::Local(dir.clone())))
                .collect()
        };
        for (i, (label, target)) in locations.into_iter().enumerate() {
            places = places.child(
                Button::new(if server {
                    format!("files-root-{i}")
                } else {
                    format!("files-place-{i}")
                })
                .ghost()
                .justify_start()
                .accessibility_label(label.clone())
                .tooltip(label.clone())
                .child(div().w_full().min_w_0().truncate().child(label))
                .flex_none()
                .when(target == self.folder, |b| b.bg(rgb(ACTIVE)))
                .on_click(cx.listener(move |this, _, w, cx| this.browse(target.clone(), w, cx))),
            );
        }
        let hint = if self.pending.is_some() {
            tr!("v3-loading").into()
        } else if let Some(e) = self.error.as_ref() {
            e.clone()
        } else if matches!(&self.folder, Folder::Server(path) if path.is_empty()) {
            tr!("v3-shared-hint").into()
        } else if matches!(self.purpose, Purpose::Library) {
            tr!("v3-library-hint").into()
        } else if matches!(self.purpose, Purpose::Development) {
            tr!("v3-dev-direct").into()
        } else if matches!(self.purpose, Purpose::Project) {
            tr!("v3-project-hint").into()
        } else if matches!(self.purpose, Purpose::FolderCopy) {
            tr!("v3-folder-copy-hint").into()
        } else if matches!(self.purpose, Purpose::NameDraft(origin) if origin != self.servers.current)
        {
            tr!("v3-draft-copy-hint").into()
        } else {
            tr!("v3-file-count", count = self.entries.len())
        };
        let height = (w.viewport_size().height - px(312.)).clamp(px(88.), px(344.));
        let filter = match self.purpose.filter() {
            _ if self.purpose.selects_directory() => tr!("v3-here"),
            _ if matches!(self.purpose, Purpose::FolderCopy) => tr!("v3-folder-copy-name"),
            Some("yu") => tr!("v3-yu-file"),
            Some("pdf") => "PDF（.pdf）",
            Some("zip") => "TeX (.zip)",
            Some(_) => "TeX（.tex）",
            None if self.all => tr!("v3-all-files"),
            None => tr!("v3-text-pdf"),
        };
        v_flex()
            .gap_3()
            .text_size(px(14.))
            .text_color(rgb(0x203138))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(144.))
                            .truncate()
                            .font_semibold()
                            .text_color(rgb(GREEN))
                            .child(if server {
                                self.servers.name(self.servers.current).to_owned()
                            } else {
                                tr!("v3-device").into()
                            }),
                    )
                    .child(
                        Button::new("files-up")
                            .ghost()
                            .label(tr!("v3-up"))
                            .disabled(self.folder.parent().is_none())
                            .on_click(cx.listener(|this, _, w, cx| {
                                if let Some(dir) = this.folder.parent() {
                                    this.browse(dir, w, cx)
                                }
                            })),
                    )
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.address)
                                .id("files-path")
                                .aria_label(tr!("v3-folder-path")),
                        ),
                    )
                    .child(
                        Button::new("files-go")
                            .label(tr!("v3-go"))
                            .on_click(cx.listener(|this, _, w, cx| this.submit(true, w, cx))),
                    ),
            )
            .child(
                h_flex()
                    .h(height)
                    .gap_2()
                    .child(places)
                    .child(self.rows(cx)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().min_w_0().flex_1().child(
                            Input::new(&self.name)
                                .id("files-name")
                                .aria_label(tr!("v3-filename")),
                        ),
                    )
                    .when(matches!(self.purpose, Purpose::Material), |d| {
                        d.child(
                            Button::new("files-filter")
                                .ghost()
                                .label(if self.all {
                                    tr!("v3-text-pdf-only")
                                } else {
                                    tr!("v3-show-all")
                                })
                                .on_click(cx.listener(|this, _, w, cx| {
                                    this.all = !this.all;
                                    this.browse(this.folder.clone(), w, cx)
                                })),
                        )
                    })
                    .child(div().text_color(rgb(MUTED)).child(filter)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_color(rgb(if self.error.is_some() {
                                0xa2372b
                            } else {
                                MUTED
                            }))
                            .child(hint),
                    )
                    .child(
                        Button::new("files-cancel")
                            .ghost()
                            .label(tr!("v3-cancel"))
                            .on_click(cx.listener(|this, _, w, cx| {
                                this.cancel();
                                w.close_dialog(cx)
                            })),
                    )
                    .child(
                        Button::new("files-choose")
                            .label(
                                if self.purpose.extension().is_some()
                                    || matches!(self.purpose, Purpose::FolderCopy)
                                {
                                    tr!("v3-save")
                                } else {
                                    tr!("v3-open")
                                },
                            )
                            .disabled(self.pending.is_some())
                            .on_click(cx.listener(|this, _, w, cx| this.submit(false, w, cx))),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
pub(super) fn new_destination(path: PathBuf, format: &str) -> anyhow::Result<Choice> {
    match paths::inspect(path, Some(format))? {
        Target::File(choice) if !choice.exists() => Ok(Choice::Local(choice)),
        _ => anyhow::bail!("Expected a fresh destination"),
    }
}
