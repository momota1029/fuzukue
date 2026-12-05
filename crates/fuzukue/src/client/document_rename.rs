use std::{fs, io::ErrorKind, net::SocketAddr, path::PathBuf};

use anyhow::Result;
use fuzukue_i18n::FluentArgs;
use fuzukue_server_protocol::{Document, DocumentLocator, EditorTabTarget, Request, Response};
use gpui_kit::{
    base::Disableable as _,
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        popover::Popover,
        WindowExt as _,
    },
    prelude::*,
    px, Anchor, Context, Entity, Focusable as _, Window,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{composing, rich_document::Viewer, wire, Client};

const FAILURE: &str = "fuzukue-client-document-rename-failure";
const PENDING: &str = "fuzukue-client-document-rename-pending";
const UNCONFIRMED: &str = "fuzukue-client-document-rename-unconfirmed";
const TOUCH_SIZE: f32 = 44.;

// Store the exact wire arguments before sending. A lost response can leave the
// file moved and ReadDocument blocked until the original request is replayed.
#[derive(Clone, Serialize, Deserialize)]
struct PendingRename {
    source: DocumentLocator,
    operation_id: String,
    destination: String,
    expected_revision: String,
}

fn journal_path(address: SocketAddr, document_id: &str) -> PathBuf {
    let key = Sha256::digest(format!("{address}/{document_id}").as_bytes());
    fuzukue_proto::compat::state_home()
        .join("fuzukue/client/document-renames")
        .join(format!("{key:x}.json"))
}

fn pending_rename(address: SocketAddr, document_id: &str) -> Result<Option<PendingRename>> {
    match fs::read(journal_path(address, document_id)) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl PendingRename {
    fn record(&self, address: SocketAddr, document_id: &str) -> Result<()> {
        let path = journal_path(address, document_id);
        let directory = path.parent().expect("rename journal directory");
        fs::create_dir_all(directory)?;
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(temp.as_file_mut(), self)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path)?;
        Ok(())
    }
}

enum RenameResult {
    Renamed(Document),
    Retry(&'static str),
    Rejected(&'static str),
}

fn status_key(response: &Response) -> &'static str {
    match response {
        Response::Error { code, .. } => match code.as_str() {
            "document_destination_exists" => "fuzukue-client-document-rename-collision",
            "document_revision_changed" => "fuzukue-client-document-rename-revision",
            "document_rename_unconfirmed" => UNCONFIRMED,
            "document_rename_pending" => PENDING,
            _ => FAILURE,
        },
        _ => FAILURE,
    }
}

async fn send_rename(address: SocketAddr, id: &str, rename: &PendingRename) -> RenameResult {
    let request = Request::RenameDocument {
        document_id: id.to_owned(),
        operation_id: rename.operation_id.clone(),
        destination: rename.destination.clone(),
        expected_revision: rename.expected_revision.clone(),
    };
    match wire::command(address, &request).await {
        Ok(Response::DocumentRenamed {
            document_id,
            operation_id,
            ..
        }) if document_id == id && operation_id == rename.operation_id => {
            // A receipt is immutable. Read the current locator in case the
            // document moved again while the client was disconnected.
            match wire::command(address, &Request::GetDocument { document_id }).await {
                Ok(Response::Document { document }) if document.id == id => {
                    RenameResult::Renamed(document)
                }
                _ => RenameResult::Retry(PENDING),
            }
        }
        Ok(response @ Response::Error { .. }) => {
            let key = status_key(&response);
            match &response {
                Response::Error { code, .. }
                    if matches!(code.as_str(), "document_rename_pending" | "storage") =>
                {
                    RenameResult::Retry(PENDING)
                }
                _ if key == UNCONFIRMED => RenameResult::Retry(UNCONFIRMED),
                _ => RenameResult::Rejected(key),
            }
        }
        _ => RenameResult::Retry(PENDING),
    }
}

fn filename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn valid_name(name: &str, previous: &str) -> bool {
    name != previous
        && !name.trim().is_empty()
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\', '\n', '\r', '\0'])
}

impl Client {
    fn rename_available(&self) -> bool {
        !self.tab_busy && !self.fetching && self.close_request.is_none()
    }

    pub(super) fn guard_pending_document_rename(&self, id: &str, viewer: &mut Viewer) {
        viewer.set_rename_pending(!matches!(pending_rename(self.address, id), Ok(None)));
    }

    pub(super) fn document_tab_actions(
        &self,
        index: usize,
        document: &Document,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let locale = self.locale;
        let id = document.id.clone();
        let mut args = FluentArgs::new();
        args.set("title", document.display_name.clone());
        let name = locale.format("fuzukue-client-tab-menu", &args);
        let available = self.rename_available();
        let view = cx.weak_entity();
        Popover::new(format!("document-tab-actions-{id}"))
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new(format!("tab-menu-{index}"))
                    .ghost()
                    .size(px(TOUCH_SIZE))
                    .icon(
                        gpui_kit::component::Icon::default()
                            .data(include_bytes!("../../assets/icons/ellipsis.svg")),
                    )
                    .accessibility_label(name.clone())
                    .tooltip(name)
                    .disabled(!available),
            )
            .content(move |_, _, cx| {
                let id = id.clone();
                let view = view.clone();
                Button::new("tab-menu-rename")
                    .ghost()
                    .h(px(TOUCH_SIZE))
                    .label(locale.text("fuzukue-client-rename"))
                    .on_click(cx.listener(move |menu, _, window, cx| {
                        menu.dismiss(window, cx);
                        let _ =
                            view.update(cx, |this, cx| this.open_document_rename(&id, window, cx));
                    }))
            })
    }

    fn open_document_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.rename_available() {
            return;
        }
        let Some(document) = self
            .tabs
            .iter()
            .filter_map(|tab| tab.document.as_ref())
            .find(|document| document.id == id)
            .cloned()
        else {
            return;
        };
        let pending = match pending_rename(self.address, id) {
            Ok(pending) => pending,
            Err(_) => {
                self.document_error = Some(self.locale.text(FAILURE).into());
                cx.notify();
                return;
            }
        };

        let locale = self.locale;
        let previous = filename(&document.locator.relative_path).to_owned();
        let initial = pending
            .as_ref()
            .map_or(previous.as_str(), |rename| filename(&rename.destination));
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx);
            input.set_value(initial, window, cx);
            input
        });
        let view = cx.weak_entity();
        let dialog_input = input.clone();
        let retry = pending.is_some();
        let submit = move |this: &mut Client,
                           input: &Entity<InputState>,
                           window: &mut Window,
                           cx: &mut Context<Client>| {
            this.submit_document_rename(
                &document,
                pending.clone(),
                &input.read(cx).value(),
                window,
                cx,
            );
        };
        cx.subscribe_in(&input, window, {
            let submit = submit.clone();
            move |this, input, event, window, cx| match event {
                InputEvent::Change => window.refresh(),
                InputEvent::PressEnter { .. } if !composing(input, window, cx) => {
                    submit(this, input, window, cx)
                }
                _ => {}
            }
        })
        .detach();
        window.open_dialog(cx, move |dialog, _, cx| {
            let input = dialog_input.clone();
            let view = view.clone();
            let submit = submit.clone();
            let enabled = retry || valid_name(&input.read(cx).value(), &previous);
            dialog
                .title(locale.text("fuzukue-client-rename-file"))
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(
                    Input::new(&input)
                        .id("tab-rename-name")
                        .h(px(TOUCH_SIZE))
                        .aria_label(locale.text("fuzukue-client-tab-name"))
                        .disabled(retry),
                )
                .footer(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("tab-rename-cancel")
                                .ghost()
                                .h(px(TOUCH_SIZE))
                                .label(locale.text("fuzukue-client-cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("tab-rename-submit")
                                .h(px(TOUCH_SIZE))
                                .label(locale.text(if retry {
                                    "fuzukue-client-document-rename-retry"
                                } else {
                                    "fuzukue-client-rename-confirm"
                                }))
                                .disabled(!enabled)
                                .on_click(move |_, window, cx| {
                                    let _ = view
                                        .update(cx, |this, cx| submit(this, &input, window, cx));
                                }),
                        ),
                )
        });
        if !retry {
            input.read(cx).focus_handle(cx).focus(window, cx);
            input.update(cx, |input, cx| input.select_all(window, cx));
        }
    }

    fn submit_document_rename(
        &mut self,
        document: &Document,
        pending: Option<PendingRename>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = EditorTabTarget::Document {
            document_id: document.id.clone(),
        };
        let Some(index) = self.tab_index(&target) else {
            return;
        };
        let source = document.locator.clone();
        if !self.rename_available()
            || (pending.is_none() && !valid_name(name, filename(&source.relative_path)))
        {
            return;
        }
        let destination = source
            .relative_path
            .rsplit_once('/')
            .map_or_else(|| name.to_owned(), |(parent, _)| format!("{parent}/{name}"));
        window.close_dialog(cx);
        self.tab_busy = true;
        self.document_error = None;
        if let Some(viewer) = &self.tabs[index].viewer {
            viewer.update(cx, |viewer, _| viewer.set_rename_pending(true));
        }
        cx.notify();

        let address = self.address;
        let id = document.id.clone();
        cx.spawn_in(window, async move |view, cx| {
            let prepared = match pending {
                Some(rename) => Ok(rename),
                None => prepare_rename(address, &id, source, destination).await,
            };
            let result = match &prepared {
                Ok(rename) => send_rename(address, &id, rename).await,
                Err(key) => RenameResult::Rejected(key),
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.tab_busy = false;
                let key = match result {
                    RenameResult::Renamed(document) => {
                        let renamed = this.apply_document_rename(
                            document,
                            &prepared.as_ref().expect("sent rename").source,
                            window,
                            cx,
                        );
                        if renamed.is_ok() {
                            clear_pending(address, &id, &prepared);
                            "fuzukue-client-document-rename-success"
                        } else {
                            "fuzukue-client-document-rename-local-failure"
                        }
                    }
                    RenameResult::Retry(key) => key,
                    RenameResult::Rejected(key) => {
                        clear_pending(address, &id, &prepared);
                        if let Some(viewer) = this
                            .tab_index(&target)
                            .and_then(|index| this.tabs[index].viewer.as_ref())
                        {
                            viewer.update(cx, |viewer, _| {
                                this.guard_pending_document_rename(&id, viewer)
                            });
                        }
                        key
                    }
                };
                this.document_error = Some(this.locale.text(key).into());
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_document_rename(
        &mut self,
        document: Document,
        source: &DocumentLocator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let target = EditorTabTarget::Document {
            document_id: document.id.clone(),
        };
        let Some(index) = self.tab_index(&target) else {
            return Ok(());
        };
        self.tabs[index].document = Some(document.clone());
        let paths = self
            .document_paths
            .as_ref()
            .map_err(|error| anyhow::anyhow!("{error}"))?;
        let path = paths.resolve(&document.locator)?;
        let previous = paths.previous_path(source)?;
        Viewer::move_view_preferences(&previous, &path)?;
        if let Some(viewer) = &self.tabs[index].viewer {
            viewer.update(cx, |viewer, cx| {
                viewer.rebind_document(path.clone());
                cx.notify();
            });
        } else {
            let mut viewer = Viewer::open_canonical(path.clone(), px(super::tabs::SIDEBAR_WIDTH))?;
            self.tabs[index].viewer = Some(cx.new(|cx| {
                viewer.start_workspace(window, self.locale, cx);
                viewer
            }));
        }
        self.tabs[index].error = None;
        for viewer in self.tabs.iter().filter_map(|tab| tab.viewer.as_ref()) {
            viewer.update(cx, |viewer, cx| {
                viewer.rebind_reference(&previous, &path, window, cx)
            });
        }
        Ok(())
    }
}

async fn prepare_rename(
    address: SocketAddr,
    id: &str,
    source: DocumentLocator,
    destination: String,
) -> Result<PendingRename, &'static str> {
    let document_id = id.to_owned();
    let response = wire::command(address, &Request::ReadDocument { document_id })
        .await
        .map_err(|_| FAILURE)?;
    let Response::DocumentRead {
        document_id,
        snapshot,
    } = response
    else {
        return Err(status_key(&response));
    };
    if document_id != id || !snapshot.is_valid() {
        return Err(FAILURE);
    }
    let rename = PendingRename {
        source,
        destination,
        operation_id: format!("{:032x}", rand::random::<u128>()),
        expected_revision: snapshot.revision,
    };
    rename.record(address, id).map_err(|_| FAILURE)?;
    Ok(rename)
}

fn clear_pending(address: SocketAddr, id: &str, prepared: &Result<PendingRename, &'static str>) {
    if let Ok(rename) = prepared {
        if pending_rename(address, id)
            .ok()
            .flatten()
            .is_some_and(|saved| saved.operation_id == rename.operation_id)
        {
            let _ = fs::remove_file(journal_path(address, id));
        }
    }
}
