use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::symlink,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{DocumentLocator, EditorTab, EditorTabTarget, Request, Response};
use gpui_kit::{component::WindowExt as _, AsyncApp, ClipboardItem};
use sha2::{Digest as _, Sha256};
use smol::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpListener,
};

use crate::{unexpected, window_options, wire, Client};

use super::{rows_match, seed, Role, Runner};

impl Runner {
    pub(super) async fn verify_tabs(
        &self,
        address: SocketAddr,
        startup_document: &Path,
        legacy: EditorTab,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let original = fs::read_to_string(startup_document)?;
        let root = startup_document.parent().context("Missing fixture root")?;
        let alias = root.join("alias.md");
        symlink(startup_document, &alias)?;
        fs::create_dir(root.join("notes"))?;
        fs::write(root.join("notes/project-notes.md"), "# Project notes\n\nOpened from a Toryo folder.\n")?;

        self.wait(cx, "startup document tab", |view| {
            !view.fetching && !view.tab_busy && view.active_tab == Some(0) && view.tabs.len() == 1
        })
        .await?;
        ensure!(self.update(cx, |view, _, _| view.document_error.is_none())?, "Opening the startup argument failed");
        let document_viewer = self
            .update(cx, |view, _, _| {
                view.tabs[0]
                    .viewer
                    .as_ref()
                    .map(|viewer| viewer.downgrade())
            })?
            .context("Startup argument did not open an editor tab")?;
        let opening = open_tabs(address).await?.remove(0);
        ensure!(opening == legacy, "Migrating changed the document ID or tab generation");
        let EditorTabTarget::Document { document_id } = opening.target else {
            anyhow::bail!("Startup argument did not register a server document");
        };
        let response = wire::command(address, &Request::GetDocument { document_id }).await?;
        ensure!(
            matches!(response, Response::Document { document }
            if document.locator.toryo_id == "fixture-toryo"
                && document.locator.root_id == "documents"
                && document.locator.relative_path == "drug-a.md"),
            "The startup document did not use its configured Toryo root"
        );
        let first = seed(address, "Protocol notes", "Keep the conversation draft.").await?;
        let second = seed(
            address,
            "Design review",
            "Open the document next to this conversation.",
        )
        .await?;
        self.click(cx, "refresh-threads")?;
        self.wait(cx, "fixture conversation list", |view| {
            !view.fetching && view.threads.len() == 2 && view.active_tab == Some(0)
        })
        .await?;

        self.click(cx, &format!("thread-{first}"))?;
        self.wait(cx, "first conversation tab", |view| {
            view.active_tab == Some(1)
                && rows_match(
                    view,
                    &first,
                    &[
                        (Role::User, "Keep the conversation draft."),
                        (Role::Reply, "Fixture reply: Keep the conversation draft."),
                    ],
                )
        })
        .await?;
        self.update(cx, |view, window, cx| {
            view.drafts[&first].input.update(cx, |input, cx| {
                input.set_value("Unsent conversation draft", window, cx);
            });
        })?;
        self.click(cx, &format!("thread-{second}"))?;
        self.wait(cx, "second conversation tab", |view| {
            view.active_tab == Some(2)
                && rows_match(
                    view,
                    &second,
                    &[
                        (Role::User, "Open the document next to this conversation."),
                        (
                            Role::Reply,
                            "Fixture reply: Open the document next to this conversation.",
                        ),
                    ],
                )
        })
        .await?;
        self.click(cx, &format!("thread-{first}"))?;
        self.wait(
            cx,
            "existing conversation focused without duplication",
            |view| !view.tab_busy && view.active_tab == Some(1) && view.tabs.len() == 3,
        )
        .await?;
        self.click(cx, "tab-0")?;
        self.capture(cx, "stage1-document-tab.png")?;

        self.click(cx, "edit-intro")?;
        self.key(cx, "down")?;
        self.key(cx, "end")?;
        self.update(cx, |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(" (draft)".into()));
        })?;
        self.key(cx, "ctrl-v")?;
        ensure!(
            self.update(cx, |_, _, cx| document_viewer
                .upgrade()
                .unwrap()
                .read(cx)
                .has_unsaved_changes(cx))?,
            "The editor did not receive the draft"
        );
        self.click(cx, "tab-2")?;
        ensure!(
            self.update(cx, |view, _, cx| !view.window_can_close(cx))?,
            "Window close would discard a draft in a background tab"
        );
        self.click(cx, "keep-editing")?;

        self.browse_toryo(cx).await?;
        self.wait_document_button(cx, "document-entry:drug-a.md").await?;
        ensure!(!self.editor_element(cx, "document-entry:alias.md")?, "A symbolic link appeared in the listing");
        self.click(cx, "document-entry:drug-a.md")?;
        self.wait(cx, "Toryo entry focuses the existing tab", |view| {
            view.active_tab == Some(0) && view.tabs.len() == 3
        })
        .await?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.tabs[0]
                    .viewer
                    .as_ref()
                    .is_some_and(|viewer| viewer == &document_viewer)
                    && document_viewer
                        .upgrade()
                        .unwrap()
                        .read(cx)
                        .has_unsaved_changes(cx)
            })?,
            "Reopening from Toryo replaced the existing editor or its draft"
        );

        let before = open_tabs(address).await?;
        self.click(cx, "close-tab-0")?;
        self.capture(cx, "stage1-unsaved-close.png")?;
        self.click(cx, "keep-editing")?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.tabs.len() == 3
                    && document_viewer
                        .upgrade()
                        .unwrap()
                        .read(cx)
                        .has_unsaved_changes(cx)
            })?,
            "Canceling close lost the document draft"
        );
        ensure!(
            open_tabs(address).await? == before,
            "Cancel changed the server's open tabs"
        );

        // A second client can reopen the same identity before this client closes its old generation.
        let close = Request::CloseEditorTab {
            tab: before[0].clone(),
            client_request_id: "other-close".into(),
        };
        ensure!(matches!(
            wire::command(address, &close).await?,
            Response::EditorTabChanged { tab: Some(_) }
        ));
        let restore = Request::RestoreEditorTab {
            client_request_id: "other-restore".into(),
        };
        ensure!(matches!(
            wire::command(address, &restore).await?,
            Response::EditorTabChanged { tab: Some(_) }
        ));
        self.click(cx, "close-tab-0")?;
        self.click(cx, "discard-and-close")?;
        self.wait(cx, "stale close reconciled", |view| {
            !view.tab_busy
                && view.document_error.is_some()
                && view.tabs[0].opening.generation > before[0].generation
        })
        .await?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.tabs[0].viewer.as_ref().is_some_and(|viewer| {
                    viewer == &document_viewer && viewer.read(cx).has_unsaved_changes(cx)
                })
            })?,
            "A rejected close replaced the document or discarded its draft"
        );

        // Interrupt the connection after the real server commits the close.
        // Keep the second receipt waiting while checking that the client still owns its editor.
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let proxy_address = listener.local_addr()?;
        let (committed, receipt_lost) = futures::channel::oneshot::channel();
        let (resume, allow_reply) = futures::channel::oneshot::channel();
        let proxy = smol::spawn(replay_close(listener, address, committed, allow_reply));
        self.update(cx, |view, _, _| view.address = proxy_address)?;
        self.click(cx, "close-tab-0")?;
        self.click(cx, "discard-and-close")?;
        self.update(cx, |view, _, _| view.address = address)?;
        smol::future::race(async { Ok(receipt_lost.await?) }, async {
            smol::Timer::after(std::time::Duration::from_secs(8)).await;
            anyhow::bail!("The close never reached the fixture server")
        })
        .await?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.tabs.len() == 3
                    && document_viewer
                        .upgrade()
                        .unwrap()
                        .read(cx)
                        .has_unsaved_changes(cx)
            })?,
            "The pending close released the document before its acknowledgement"
        );
        ensure!(
            open_tabs(address).await?.len() == 2,
            "The close did not commit"
        );
        resume
            .send(())
            .map_err(|_| anyhow::anyhow!("The fixture proxy stopped"))?;
        self.wait(cx, "document closed after reconnect", |view| {
            !view.tab_busy && view.tabs.len() == 2
        })
        .await?;
        proxy.await?;
        ensure!(
            document_viewer.upgrade().is_none(),
            "Closing retained the document viewer"
        );
        ensure!(
            fs::read_to_string(startup_document)? == original,
            "Discard modified the file"
        );

        // Close the first conversation. The shortcut should restore it before the document.
        self.click(cx, "close-tab-0")?;
        self.wait(cx, "first conversation closed", |view| {
            !view.tab_busy && view.tabs.len() == 1
        })
        .await?;
        let response = wire::command(
            address,
            &Request::GetThread {
                thread_id: first.clone(),
            },
        )
        .await?;
        ensure!(
            matches!(response, Response::Thread { thread } if thread.events.len() >= 2),
            "Archived conversation history is unavailable"
        );
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "last-closed conversation restored", |view| {
            view.tabs.len() == 2
                && rows_match(
                    view,
                    &first,
                    &[
                        (Role::User, "Keep the conversation draft."),
                        (Role::Reply, "Fixture reply: Keep the conversation draft."),
                    ],
                )
        })
        .await?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.drafts[&first].input.read(cx).value().as_ref() == "Unsent conversation draft"
            })?,
            "Restoring a conversation lost its draft"
        );
        self.capture(cx, "stage1-conversation-restored.png")?;
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "document restored next", |view| {
            view.tabs.len() == 3 && view.active_tab == Some(0)
        })
        .await?;
        ensure!(
            self.update(cx, |view, _, cx| {
                view.tabs[0].viewer.as_ref().is_some_and(|viewer| {
                    viewer != &document_viewer
                        && !viewer.read(cx).has_unsaved_changes(cx)
                        && viewer.read(cx).shot_working_source(cx) == original
                })
            })?,
            "Restoring a discarded document resurrected its draft"
        );

        self.browse_toryo(cx).await?;
        self.wait_document_button(cx, "document-entry:notes").await?;
        self.click(cx, "document-entry:notes")?;
        self.wait_document_button(cx, "document-entry:notes/project-notes.md").await?;
        self.capture(cx, "toryo-document-picker.png")?;
        self.click(cx, "document-entry:notes/project-notes.md")?;
        self.wait(cx, "new file picker document", |view| {
            view.tabs.len() == 4 && view.active_tab == Some(3) && view.tabs[3].viewer.is_some()
        })
        .await?;
        self.capture(cx, "stage1-file-picker-opened.png")?;

        self.browse_toryo(cx).await?;
        self.wait_document_button(cx, "document-entry:notes").await?;
        self.click(cx, "document-folder-up")?;
        self.wait_document_button(cx, "document-toryo:fixture-toryo").await?;
        self.key(cx, "escape")?;
        ensure!(
            self.update(cx, |view, window, cx| {
                !window.has_active_dialog(cx) && view.tabs.len() == 4
            })?,
            "Canceling the file picker changed the tab list"
        );
        let open = open_tabs(address).await?;
        self.click(cx, "close-tab-3")?;
        self.wait(cx, "picker document closed", |view| {
            !view.tab_busy && view.tabs.len() == 3
        })
        .await?;
        self.pick_file(cx, "notes/project-notes.md").await?;
        self.wait(cx, "picker document explicitly reopened", |view| {
            !view.tab_busy && view.tabs.len() == 4
        })
        .await?;
        let reopened = open_tabs(address).await?;
        ensure!(
            open[3].target == reopened[3].target && open[3].generation < reopened[3].generation
        );
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "empty restore completed", |view| !view.tab_busy)
            .await?;
        ensure!(
            open_tabs(address).await? == reopened,
            "Restore duplicated an explicitly reopened tab"
        );

        self.click(cx, "close-tab-0")?;
        self.wait(cx, "startup document closed for restart", |view| {
            !view.tab_busy && view.tabs.len() == 3
        })
        .await?;
        let expected = open_tabs(address).await?;
        let (handle, view) = cx.update(|cx| {
            gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                use gpui_kit::AppContext as _;
                cx.new(|cx| Client::new(address, None, window, cx))
            })
        })?;
        let restarted = Runner {
            handle: handle.into(),
            view,
            output: self.output.clone(),
        };
        self.update(cx, |_, window, _| window.remove_window())?;
        restarted
            .wait(cx, "persisted tabs loaded at startup", |view| {
                !view.tab_busy
                    && !view.fetching
                    && view.tabs.iter().map(|tab| &tab.opening).eq(expected.iter())
                    && view.tabs[2].viewer.is_some()
            })
            .await?;
        restarted.key(cx, "ctrl-shift-t")?;
        restarted
            .wait(cx, "persisted closed tab restored", |view| {
                !view.tab_busy && view.tabs.len() == 4 && view.active_tab == Some(0)
            })
            .await?;
        ensure!(
            restarted.update(cx, |view, _, cx| {
                view.tabs[0].opening.target == before[0].target
                    && view.tabs[0]
                        .viewer
                        .as_ref()
                        .is_some_and(|viewer| viewer.read(cx).shot_working_source(cx) == original)
            })?,
            "Restart did not restore the same file and contents"
        );
        restarted.capture(cx, "tab-restored-after-restart.png")?;

        ensure!(
            restarted.update(cx, |view, window, cx| {
                view.title.update(cx, |input, cx| {
                    input.set_value("Conversation created in the client", window, cx);
                });
                view.create_thread(window, cx);
                view.fetching && view.tab_busy
            })?,
            "Creating a conversation did not reserve the tab operation"
        );
        restarted
            .wait(cx, "new conversation opened in a tab", |view| {
                !view.tab_busy
                    && !view.fetching
                    && view.tabs.len() == 5
                    && view.selected.as_ref().is_some_and(|id| {
                        view.threads.iter().any(|thread| {
                            &thread.id == id && thread.title == "Conversation created in the client"
                        })
                    })
            })
            .await?;
        Ok(())
    }

    pub(super) async fn pick_file(&self, cx: &mut AsyncApp, path: &str) -> Result<()> {
        self.browse_toryo(cx).await?;
        let mut relative = String::new();
        for component in path.split('/') {
            if !relative.is_empty() {
                relative.push('/');
            }
            relative.push_str(component);
            let id = format!("document-entry:{relative}");
            self.wait_document_button(cx, &id).await?;
            self.click(cx, &id)?;
        }
        Ok(())
    }

    async fn browse_toryo(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "open-document")?;
        self.wait_document_button(cx, "document-toryo:fixture-toryo").await?;
        self.click(cx, "document-toryo:fixture-toryo")
    }

    pub(super) async fn wait_document_button(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        let start = Instant::now();
        while !self.editor_element(cx, id)? {
            ensure!(start.elapsed() < Duration::from_secs(12), "Waiting for {id}");
            smol::Timer::after(Duration::from_millis(15)).await;
        }
        Ok(())
    }
}

pub(super) async fn seed_legacy_tab(address: SocketAddr, path: &Path) -> Result<EditorTab> {
    let path = path.canonicalize()?;
    let parent = path.parent().context("Missing fixture parent folder")?;
    let file = path.file_name().and_then(|name| name.to_str()).context("Missing fixture file name")?;
    let locator = DocumentLocator {
        toryo_id: "local-client-00000000000000000000000000000001".into(),
        root_id: format!("{:x}", Sha256::digest(parent.as_os_str().as_encoded_bytes())),
        relative_path: file.into(),
    };
    let state = fuzukue_proto::compat::state_home().join("fuzukue/client/document-paths");
    fs::create_dir_all(&state)?;
    fs::write(state.join("owner"), &locator.toryo_id)?;
    let mut hash = Sha256::new();
    hash.update(locator.root_id.as_bytes());
    hash.update([0]);
    hash.update(file.as_bytes());
    fs::write(state.join(format!("{:x}.json", hash.finalize())), serde_json::to_vec(path.as_os_str())?)?;
    let request = Request::RegisterDocument {
        locator,
        display_name: file.into(),
        origin_thread_id: None,
    };
    let document = match wire::command(address, &request).await? {
        Response::Document { document } => document,
        response => return Err(unexpected(response)),
    };
    let request = Request::OpenEditorTab {
        target: EditorTabTarget::Document { document_id: document.id },
        client_request_id: "seed-legacy-tab".into(),
    };
    match wire::command(address, &request).await? {
        Response::EditorTabChanged { tab: Some(tab) } => Ok(tab),
        response => Err(unexpected(response)),
    }
}

async fn open_tabs(address: SocketAddr) -> Result<Vec<EditorTab>> {
    match wire::command(address, &Request::ListEditorTabs).await? {
        Response::EditorTabs { tabs } => Ok(tabs),
        response => Err(unexpected(response)),
    }
}

async fn replay_close(
    listener: TcpListener,
    server: SocketAddr,
    committed: futures::channel::oneshot::Sender<()>,
    allow_reply: futures::channel::oneshot::Receiver<()>,
) -> Result<()> {
    let (first, _) = listener.accept().await?;
    let mut first = BufReader::new(first);
    let mut close = String::new();
    first.read_line(&mut close).await?;
    let request: Request = serde_json::from_str(&close)?;
    ensure!(matches!(request, Request::CloseEditorTab { .. }));
    let receipt = wire::command(server, &request).await?;
    ensure!(matches!(
        receipt,
        Response::EditorTabChanged { tab: Some(_) }
    ));
    drop(first);
    committed
        .send(())
        .map_err(|_| anyhow::anyhow!("The client fixture stopped"))?;

    let (repeated, _) = listener.accept().await?;
    let mut repeated = BufReader::new(repeated);
    let mut retry = String::new();
    repeated.read_line(&mut retry).await?;
    ensure!(
        close == retry,
        "Reconnect changed the close request ID or target"
    );
    allow_reply.await?;
    let ack = wire::command(server, &serde_json::from_str(&retry)?).await?;
    ensure!(serde_json::to_value(&receipt)? == serde_json::to_value(&ack)?);
    let mut line = serde_json::to_vec(&ack)?;
    line.push(b'\n');
    repeated.get_mut().write_all(&line).await?;

    let (list, _) = listener.accept().await?;
    let mut list = BufReader::new(list);
    let mut line = String::new();
    list.read_line(&mut line).await?;
    let request = serde_json::from_str(&line)?;
    ensure!(matches!(request, Request::ListEditorTabs));
    let mut snapshot = serde_json::to_vec(&wire::command(server, &request).await?)?;
    snapshot.push(b'\n');
    list.get_mut().write_all(&snapshot).await?;
    Ok(())
}
