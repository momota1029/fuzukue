use crate::sizes::touch_button;

use std::net::SocketAddr;

use anyhow::Result;
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{is_environment_path, DocumentLocator, DocumentRoot, FileEntry, Request, Response, ENVIRONMENT_DOCUMENT_ROOT};
use gpui_kit::{
    base::StyledExt as _,
    component::{
        button::ButtonVariants as _,
        input::{Input, InputState},
        h_flex, v_flex, ActiveTheme as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, Context, Entity, Window,
};

use super::{document_content::DocumentFile, unexpected, wire, Client};

type Selection = Box<dyn FnOnce(DocumentFile, &mut Window, &mut gpui_kit::App)>;
type FolderSelection = Box<dyn FnOnce(fuzukue_server_protocol::ReferenceFolder, &mut Window, &mut gpui_kit::App)>;

pub(super) struct DocumentBrowser {
    address: SocketAddr,
    locale: Locale,
    select: Option<Selection>,
    select_folder: Option<FolderSelection>,
    roots: Vec<DocumentRoot>,
    folder: Option<(usize, String)>,
    entries: Vec<FileEntry>,
    error: Option<String>,
    pending: Option<u128>,
    path_input: Entity<InputState>,
}

pub(super) async fn document_roots(address: SocketAddr) -> Result<Vec<DocumentRoot>> {
    if let Ok(Response::DocumentRoots { roots }) = wire::command(address, &Request::ListEnvironments).await {
        return Ok(roots);
    }
    legacy_document_roots(address).await
}

pub(super) async fn document_roots_with_legacy(address: SocketAddr) -> Result<Vec<DocumentRoot>> {
    let mut roots = document_roots(address).await?;
    if let Ok(legacy) = legacy_document_roots(address).await {
        for root in legacy {
            if !roots.iter().any(|candidate| {
                candidate.toryo_id == root.toryo_id && candidate.root_id == root.root_id
            }) {
                roots.push(root);
            }
        }
    }
    Ok(roots)
}

pub(super) async fn legacy_document_roots(address: SocketAddr) -> Result<Vec<DocumentRoot>> {
    match wire::command(address, &Request::ListDocumentRoots).await? {
        Response::DocumentRoots { roots } => Ok(roots),
        response => Err(unexpected(response)),
    }
}

pub(super) async fn list_folder(
    address: SocketAddr,
    toryo: &str,
    folder: &str,
) -> Result<Vec<FileEntry>> {
    let request = Request::ListFiles {
        toryo_id: toryo.into(),
        relative_path: folder.into(),
    };
    list_entries(address, toryo, folder, request).await
}

pub(super) async fn list_environment_files(address: SocketAddr, toryo: &str, path: &str) -> Result<Vec<FileEntry>> {
    let request = Request::ListEnvironmentFiles { toryo_id: toryo.into(), path: path.into() };
    list_entries(address, toryo, path, request).await
}

async fn list_entries(address: SocketAddr, toryo: &str, folder: &str, request: Request) -> Result<Vec<FileEntry>> {
    match wire::command(address, &request).await? {
        Response::FileEntries {
            toryo_id,
            relative_path,
            mut entries,
        } if toryo_id == toryo && relative_path == folder => {
            entries.sort_by_key(|entry| !entry.is_directory);
            Ok(entries)
        }
        response => Err(unexpected(response)),
    }
}

impl Client {
    pub(super) fn pick_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.weak_entity();
        DocumentBrowser::open(
            self.address,
            self.locale,
            "fuzukue-client-open-file",
            window,
            cx,
            move |file, window, cx| {
                let _ = view.update(cx, |this, cx| this.open_document(file.id, window, cx));
            },
        );
    }
}

impl DocumentBrowser {
    pub(super) fn open(
        address: SocketAddr,
        locale: Locale,
        title: &'static str,
        window: &mut Window,
        cx: &mut gpui_kit::App,
        select: impl FnOnce(DocumentFile, &mut Window, &mut gpui_kit::App) + 'static,
    ) {
        let browser = cx.new(|cx| Self {
            address,
            locale,
            select: Some(Box::new(select)),
            select_folder: None,
            roots: Vec::new(),
            folder: None,
            entries: Vec::new(),
            error: None,
            pending: None,
            path_input: cx.new(|cx| InputState::new(window, cx).placeholder(locale.text("fuzukue-client-absolute-path"))),
        });
        browser.update(cx, |browser, cx| {
            browser.load_document_folder(None, window, cx)
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .close_button(false).title(crate::sizes::dialog_title(
                    locale.text(title), locale.text("fuzukue-client-close"),
                ))
                .w(px(460.))
                .on_ok(|_, _, _| false)
                .child(browser.clone())
        });
    }

    pub(super) fn open_folder_picker(
        address: SocketAddr, locale: Locale, window: &mut Window, cx: &mut gpui_kit::App,
        select: impl FnOnce(fuzukue_server_protocol::ReferenceFolder, &mut Window, &mut gpui_kit::App) + 'static,
    ) {
        let browser = cx.new(|cx| Self {
            address, locale, select: None, select_folder: Some(Box::new(select)),
            roots: Vec::new(), folder: None, entries: Vec::new(), error: None, pending: None,
            path_input: cx.new(|cx| InputState::new(window, cx).placeholder(locale.text("fuzukue-client-absolute-path"))),
        });
        browser.update(cx, |browser, cx| browser.load_document_folder(None, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.close_button(false).title(crate::sizes::dialog_title(
                    locale.text("fuzukue-client-add-folder"), locale.text("fuzukue-client-close"),
                )).w(px(460.)).child(browser.clone())
        });
    }

    pub(super) fn open_saved_folder(
        address: SocketAddr, locale: Locale, folder: fuzukue_server_protocol::ReferenceFolder,
        window: &mut Window, cx: &mut Context<Client>,
        select: impl FnOnce(DocumentFile, &mut Window, &mut gpui_kit::App) + 'static,
    ) {
        let browser = cx.new(|cx| Self {
            address, locale, select: Some(Box::new(select)), select_folder: None,
            roots: Vec::new(), folder: None, entries: Vec::new(), error: None, pending: None,
            path_input: cx.new(|cx| InputState::new(window, cx).placeholder(locale.text("fuzukue-client-absolute-path"))),
        });
        let view = browser.downgrade();
        cx.spawn_in(window, async move |_, cx| {
            let roots = if is_environment_path(&folder.path) {
                document_roots(address).await
            } else {
                legacy_document_roots(address).await
            };
            let _ = view.update_in(cx, |browser, window, cx| {
                if let Ok(roots) = roots {
                    browser.roots = roots;
                    if let Some(index) = browser.roots.iter().position(|root| root.toryo_id == folder.toryo_id) {
                        browser.load_document_folder(Some((index, folder.path)), window, cx);
                        return;
                    }
                }
                browser.error = Some(locale.text("fuzukue-client-no-toryos").into());
                cx.notify();
            });
        }).detach();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.close_button(false).title(crate::sizes::dialog_title(
                    locale.text("fuzukue-client-open-file"), locale.text("fuzukue-client-close"),
                )).w(px(460.)).child(browser.clone())
        });
    }

    fn load_document_folder(
        &mut self,
        folder: Option<(usize, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = folder.as_ref().map(|(index, path)| {
            self.path_input.update(cx, |input, cx| input.set_value(path, window, cx));
            self.roots[*index].clone()
        });
        let request_id = rand::random();
        self.pending = Some(request_id);
        self.folder = folder.clone();
        self.entries.clear();
        self.error = None;
        cx.notify();

        let address = self.address;
        cx.spawn_in(window, async move |view, cx| {
            let mut roots = None;
            let result = if let (Some(root), Some((_, folder))) = (root, folder) {
                if root.root_id == ENVIRONMENT_DOCUMENT_ROOT {
                    list_environment_files(address, &root.toryo_id, &folder).await
                } else {
                    list_folder(address, &root.toryo_id, &folder).await
                }
            } else {
                document_roots(address).await.map(|loaded| {
                    roots = Some(loaded);
                    Vec::new()
                })
            };
            let _ = view.update_in(cx, |this, _, cx| {
                if this.pending != Some(request_id) {
                    return;
                }
                this.pending = None;
                if let Some(roots) = roots {
                    this.roots = roots;
                }
                match result {
                    Ok(entries) => this.entries = entries,
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn environment_parent(path: &str) -> Option<String> {
    if path.is_empty() { return None; }
    let path = if path.as_bytes().get(1) == Some(&b':') || path.starts_with("\\\\") {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    if path == "/" || path.strip_prefix("//").is_some_and(|path| path.trim_end_matches('/').matches('/').count() < 2) {
        return Some(String::new());
    }
    let parent = path.trim_end_matches('/').rsplit_once('/').map(|(parent, _)| parent);
    Some(match parent {
        Some("") => "/".into(),
        Some(drive) if drive.ends_with(':') => format!("{drive}/"),
        Some(parent) => parent.into(),
        None => String::new(),
    })
}

impl gpui_kit::Render for DocumentBrowser {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = self.folder.clone();
        let listing = v_flex()
            .id("document-folder-list")
            .gap(crate::sizes::TARGET_GAP)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let (heading, listing) = if let Some((index, path)) = &folder {
            let root = &self.roots[*index];
            let parent = if root.root_id == ENVIRONMENT_DOCUMENT_ROOT {
                environment_parent(path).map(|parent| (*index, parent))
            } else if let Some((parent, _)) = path.rsplit_once('/') {
                Some((*index, parent.into()))
            } else if path.is_empty() {
                None
            } else {
                Some((*index, String::new()))
            };
            let parent_button = touch_button("document-folder-up")
                .ghost()
                .label(self.locale.text("fuzukue-client-folder-back"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if parent.is_some() {
                        this.load_document_folder(parent.clone(), window, cx);
                    } else {
                        this.folder = None;
                        this.entries.clear();
                        this.error = None;
                        this.pending = None;
                        cx.notify();
                    }
                }));
            let heading = h_flex().gap_3().child(parent_button).child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(if root.root_id == ENVIRONMENT_DOCUMENT_ROOT || path.is_empty() {
                        root.name.clone()
                    } else {
                        format!("{} / {path}", root.name)
                    }),
            );
            let index = *index;
            let listing = listing.children(self.entries.iter().filter(|entry| self.select_folder.is_none() || entry.is_directory).map(|entry| {
                let path = entry.relative_path.clone();
                let file = entry.document_id.as_ref().map(|id| DocumentFile {
                    id: id.clone(),
                    locator: DocumentLocator {
                        toryo_id: root.toryo_id.clone(),
                        root_id: root.root_id.clone(),
                        relative_path: path.clone(),
                    },
                });
                let is_directory = entry.is_directory;
                let name = if is_directory {
                    format!("{}/", entry.name)
                } else {
                    entry.name.clone()
                };
                touch_button(format!("document-entry:{path}"))
                    .ghost()
                    .w_full()
                    .child(div().w_full().truncate().text_left().child(name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if is_directory {
                            this.load_document_folder(Some((index, path.clone())), window, cx);
                        } else if let (Some(file), Some(select)) = (&file, this.select.take()) {
                            window.close_dialog(cx);
                            select(file.clone(), window, cx);
                        }
                    }))
            }));
            (heading, listing)
        } else {
            let heading = h_flex()
                .font_semibold()
                .child(self.locale.text("fuzukue-client-choose-toryo"));
            let listing = listing.children(self.roots.iter().enumerate().map(|(index, root)| {
                touch_button(format!("document-toryo:{}", root.toryo_id))
                    .ghost()
                    .w_full()
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_left()
                            .child(root.name.clone()),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.load_document_folder(Some((index, String::new())), window, cx);
                    }))
            }));
            (heading, listing)
        };
        let status = if self.pending.is_some() {
            Some(self.locale.text("fuzukue-client-folder-loading").to_owned())
        } else if let Some(error) = &self.error {
            Some(error.clone())
        } else if folder.is_some() && self.entries.is_empty() {
            Some(self.locale.text("fuzukue-client-folder-empty").to_owned())
        } else if folder.is_none() && self.roots.is_empty() {
            Some(self.locale.text("fuzukue-client-no-toryos").to_owned())
        } else {
            None
        };
        let path_field = folder.as_ref().and_then(|(index, _)| {
            let index = *index;
            (self.roots[index].root_id == ENVIRONMENT_DOCUMENT_ROOT).then(|| {
                h_flex().gap_2()
                    .child(div().flex_1().child(Input::new(&self.path_input).h(crate::sizes::CONTROL_HEIGHT).id("environment-path")))
                    .child(touch_button("open-environment-path")
                        .label(self.locale.text("fuzukue-client-open-path"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let path = this.path_input.read(cx).value().to_string();
                            this.load_document_folder(Some((index, path)), window, cx);
                        })))
            })
        });
        v_flex()
            .gap_2()
            .h(px(320.))
            .min_h_0()
            .child(heading)
            .children(path_field)
            .child(listing.children(status.map(|status| {
                div()
                    .p_2()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(status)
            })))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .when(self.error.is_some() || (folder.is_none() && self.roots.is_empty() && self.pending.is_none()), |row| {
                        row.child(
                            touch_button("document-browser-retry")
                                .label(self.locale.text("fuzukue-client-refresh"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.load_document_folder(folder.clone(), window, cx);
                                })),
                        )
                    })
                    .when(self.select_folder.is_some() && self.folder.is_some()
                        && self.pending.is_none() && self.error.is_none()
                        && self.folder.as_ref().is_some_and(|(index, path)| {
                            self.roots[*index].root_id != ENVIRONMENT_DOCUMENT_ROOT || is_environment_path(path)
                        }), |row| row.child(
                        touch_button("confirm-reference-folder").primary()
                            .label(self.locale.text("fuzukue-client-add-folder"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let (Some((index, path)), Some(select)) = (this.folder.clone(), this.select_folder.take()) {
                                    let folder = fuzukue_server_protocol::ReferenceFolder {
                                        toryo_id: this.roots[index].toryo_id.clone(), path,
                                    };
                                    window.close_dialog(cx);
                                    select(folder, window, cx);
                                }
                            }))))
                    .child(
                        touch_button("document-browser-cancel")
                            .ghost()
                            .label(self.locale.text("fuzukue-client-folder-cancel"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select = None;
                                window.close_dialog(cx);
                                cx.notify();
                            })),
                    ),
            )
    }
}
