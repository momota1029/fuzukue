use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::symlink,
    path::Path,
    sync::{Arc, atomic::{AtomicUsize, Ordering}},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{Document, DocumentCreation, DocumentLocator, DocumentSnapshot, EditorTab, EditorTabTarget, Request, Response};
use gpui_kit::{component::WindowExt as _, AppContext as _, AsyncApp, ClipboardItem};
use sha2::{Digest as _, Sha256};
use smol::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::{TcpListener, TcpStream},
};

use crate::{unexpected, window_options, wire, Client};

use super::{rows_match, seed, Role, Runner};

pub(super) const MEMO_RESTART_FIXTURE: &str = "FUZUKUE_SHOT_MEMO_RESTART";

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct MemoRestartFixture {
    saved: EditorTab,
    unsaved: EditorTab,
    text: String,
}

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
        if let Some(error) = self.update(cx, |view, _, _| view.document_error.clone())? {
            anyhow::bail!("Opening the startup argument failed: {error:?}");
        }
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
        ensure!(
            self.update(cx, |view, window, cx| {
                let focus = window.focused(cx);
                view.check_drafts(vec![opening.clone()], window, cx).is_empty()
                    && focus == window.focused(cx)
            })?,
            "The active editor must hold its tab and keep its focus during a draft check"
        );
        let EditorTabTarget::Document { document_id } = opening.target else {
            anyhow::bail!("Startup argument did not register a server document");
        };
        let response = wire::command(address, &Request::GetDocument { document_id }).await?;
        let Response::Document {
            document: main_document,
        } = response
        else {
            return Err(unexpected(response));
        };
        ensure!(
            main_document.locator.toryo_id == "fixture-toryo"
                && main_document.locator.root_id == "documents"
                && main_document.locator.relative_path == "drug-a.md",
            "The startup document did not use its configured Toryo root"
        );
        let first = seed(address, "Protocol notes", "Keep the conversation draft.").await?;
        let second = seed(
            address,
            "Design review",
            "Open the document next to this conversation.",
        )
        .await?;
        self.search(cx, "").await?;
        self.wait(cx, "fixture conversation list", |view| {
            !view.fetching && view.threads.len() == 2 && view.active_tab == Some(0)
        })
        .await?;

        self.find_thread(cx, &first).await?;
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
        self.find_thread(cx, &second).await?;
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
        self.find_thread(cx, &first).await?;
        self.wait(
            cx,
            "existing conversation focused without duplication",
            |view| !view.tab_busy && view.active_tab == Some(1) && view.tabs.len() == 3,
        )
        .await?;
        self.click(cx, "tab-0")?;
        self.wait(cx, "document tab activated", |view| view.active_tab == Some(0) && !view.tab_busy)
            .await?;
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
        self.wait(cx, "existing conversation tab reloaded its transcript", |view| {
            view.active_tab == Some(2)
                && !view.tab_busy
                && rows_match(
                    view,
                    &second,
                    &[
                        (Role::User, "Open the document next to this conversation."),
                        (Role::Reply, "Fixture reply: Open the document next to this conversation."),
                    ],
                )
        })
        .await?;
        ensure!(
            self.update(cx, |view, window, cx| {
                let candidates = view.tabs[..2].iter().map(|tab| tab.opening.clone()).collect();
                view.check_drafts(candidates, window, cx).is_empty()
            })?,
            "The draft check must hold the background file and conversation drafts"
        );
        ensure!(
            self.update(cx, |view, _, cx| !view.window_can_close(cx))?,
            "Window close would discard a draft in a background tab"
        );
        self.click(cx, "keep-editing")?;

        self.browse_toryo(cx).await?;
        self.wait_document_button(cx, "folder-row-1-drug-a.md").await?;
        ensure!(!self.editor_element(cx, "folder-row-1-alias.md")?, "A symbolic link appeared in the listing");
        self.click(cx, "folder-row-1-drug-a.md")?;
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
        ensure!(
            self.update(cx, |view, window, cx| {
                view.check_drafts(before.clone(), window, cx) == [before[2].clone()]
            })?,
            "The draft check must hold both the dirty file and the unsent conversation"
        );
        self.close_sidebar_tab(cx, 0).await?;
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
        self.close_sidebar_tab(cx, 0).await?;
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
        self.close_sidebar_tab(cx, 0).await?;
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
        self.close_sidebar_tab(cx, 0).await?;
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
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds("minor-notice").is_none(),
                "A stale tab error covered the restored draft");
            Ok::<_, anyhow::Error>(())
        })??;
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "document restored next", |view| {
            view.tabs.len() == 3 && view.active_tab == Some(0)
        })
        .await?;
        self.wait_document_button(cx, "edit-intro").await?;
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
        self.wait_document_button(cx, "folder-row-1-notes").await?;
        self.click(cx, "folder-row-1-notes")?;
        self.wait_document_button(cx, "folder-row-2-notes/project-notes.md").await?;
        self.capture(cx, "toryo-document-picker.png")?;
        self.click(cx, "folder-row-2-notes/project-notes.md")?;
        self.wait(cx, "new file picker document", |view| {
            view.tabs.len() == 4 && view.active_tab == Some(3) && view.tabs[3].viewer.is_some()
        })
        .await?;
        self.capture(cx, "stage1-file-picker-opened.png")?;

        self.browse_toryo(cx).await?;
        self.wait_document_button(cx, "folder-row-1-notes").await?;
        self.key(cx, "left")?;
        self.assert_visible(cx, "folder-picker-1", false)?;
        self.assert_visible(cx, "folder-root-0", true)?;
        self.key(cx, "escape")?;
        ensure!(
            self.update(cx, |view, window, cx| {
                view.folder_picker.is_none() && !window.has_active_dialog(cx) && view.tabs.len() == 4
            })?,
            "Canceling the file picker changed the tab list"
        );
        let open = open_tabs(address).await?;
        self.close_sidebar_tab(cx, 3).await?;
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

        self.close_sidebar_tab(cx, 0).await?;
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
        restarted.wait_document_button(cx, "edit-intro").await?;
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

        restarted.click(cx, "title-add")?;
        restarted.click(cx, "new-thread")?;
        restarted
            .wait(cx, "new conversation opened in a tab", |view| {
                !view.tab_busy
                    && !view.fetching
                    && view.tabs.len() == 5
                    && view.selected.as_ref().is_some_and(|id| {
                        view.threads.iter().any(|thread| {
                            &thread.id == id && thread.title == view.locale.text("fuzukue-client-new-thread")
                        })
                    })
            })
            .await?;
        restarted
            .verify_document_creations(address, startup_document, main_document, cx)
            .await
    }

    async fn verify_offline_memo_recovery(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<()> {
        const CONTENT: &str = "Draft first typed offline";
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let client_address = listener.local_addr()?;
        let connection_epoch = Arc::new(AtomicUsize::new(0));
        let _relay = smol::spawn(relay_tabs(listener, address, connection_epoch.clone()));

        let opening = create_memo(address, "capture-offline-memo").await?;
        let offline = self.open_client_window(client_address, cx)?;
        offline.select_memo(&opening, cx).await?;
        connection_epoch.fetch_add(1, Ordering::SeqCst);
        expire_for_capture(address, &opening).await?;
        offline.edit_memo(CONTENT, cx)?;
        ensure!(offline.update(cx, |view, _, cx| {
            let editor = view.tabs[view.active_tab.unwrap()].memo.as_ref().unwrap();
            editor.dirty(cx) && editor.saving
        })?, "Offline edit did not produce a local draft and pending save");
        ensure!(!open_tabs(address).await?.iter().any(|tab| tab.target == opening.target));

        connection_epoch.fetch_add(1, Ordering::SeqCst);
        offline.wait(cx, "offline memo reopened and saved", |view| {
            view.active_tab.is_some_and(|index| {
                let tab = &view.tabs[index];
                tab.opening.target == opening.target
                    && tab.opening.generation == opening.generation + 1
                    && tab.memo.as_ref().is_some_and(|memo| memo.saved_text() == CONTENT && !memo.saving)
            })
        }).await?;
        let mut matches = open_tabs(address).await?.into_iter().filter(|tab| tab.target == opening.target);
        let recovered = matches.next().context("Recovered memo is missing")?;
        ensure!(matches.next().is_none(), "Recovery duplicated the memo");
        offline.capture(cx, "memo-recovered-after-offline-edit.png")?;

        // The save must clear the window's durable protection too.
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            match expire_for_capture(address, &recovered).await {
                Ok(()) => break,
                Err(error) if std::time::Instant::now() >= deadline => return Err(error),
                Err(_) => smol::Timer::after(Duration::from_millis(20)).await,
            };
        }
        match wire::command(address, &Request::OpenEditorTab {
            target: recovered.target,
            client_request_id: "capture-open-saved-memo".into(),
        }).await? {
            Response::EditorTabChanged { tab: Some(_) } => {}
            response => return Err(unexpected(response)),
        }

        let unsaved = create_memo(address, "capture-restart-memo").await?;
        let old_client = self.open_client_window(client_address, cx)?;
        old_client.select_memo(&unsaved, cx).await?;
        connection_epoch.fetch_add(1, Ordering::SeqCst);
        expire_for_capture(address, &unsaved).await?;
        old_client.edit_memo("Unsaved text in the old window", cx)?;
        old_client.update(cx, |_, window, _| window.remove_window())?;
        drop(old_client);
        offline.update(cx, |_, window, _| window.remove_window())?;
        drop(offline);

        let fixture = serde_json::to_string(&MemoRestartFixture {
            saved: opening,
            unsaved,
            text: CONTENT.into(),
        })?;
        let executable = std::env::current_exe()?;
        let output = self.output.clone();
        let result = smol::unblock(move || {
            std::process::Command::new(executable)
                .arg("--headless-shot")
                .arg(output)
                .arg(address.to_string())
                .env(MEMO_RESTART_FIXTURE, fixture)
                .status()
        }).await?;
        ensure!(result.success(), "Memo restart capture exited with {result}");
        Ok(())
    }

    pub(super) async fn verify_memo_restart(
        &self,
        fixture: MemoRestartFixture,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.select_memo(&fixture.saved, cx).await?;
        ensure!(self.update(cx, |view, _, _| {
            view.tab_index(&fixture.unsaved.target).is_none()
                && view.tabs[view.active_tab.unwrap()].memo.as_ref()
                    .is_some_and(|memo| memo.saved_text() == fixture.text)
        })?, "A new process must load the saved memo and leave the unsaved tab closed");
        self.capture(cx, "memo-after-client-restart.png")
    }

    pub(super) fn open_client_window(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<Self> {
        let (handle, view) = cx.update(|cx| {
            use gpui_kit::AppContext as _;
            gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                cx.new(|cx| Client::new(address, None, window, cx))
            })
        })?;
        Ok(Self { handle: handle.into(), view, output: self.output.clone() })
    }

    async fn select_memo(&self, opening: &EditorTab, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "memo available in this window", |view| {
            !view.tab_busy && view.tab_index(&opening.target).is_some()
        }).await?;
        let index = self.update(cx, |view, _, _| view.tab_index(&opening.target).unwrap())?;
        self.click(cx, &format!("tab-{index}"))?;
        self.wait(cx, "memo selected", |view| !view.tab_busy && view.active_tab == Some(index)).await
    }

    fn edit_memo(&self, text: &str, cx: &mut AsyncApp) -> Result<()> {
        self.update(cx, |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())))?;
        self.key(cx, "ctrl-v")
    }

    async fn verify_sidebar(
        &self,
        cx: &mut AsyncApp,
        file: &fuzukue_server_protocol::EditorTabTarget,
    ) -> Result<()> {
        use fuzukue_server_protocol::EditorTabTarget;

        let EditorTabTarget::Document { document_id } = file else {
            anyhow::bail!("Expected the startup file identity");
        };
        let (file_index, file_title) = self.update(cx, |view, _, cx| {
            let index = view.tab_index(file).expect("startup file tab");
            (index, view.tab_label(&view.tabs[index], cx))
        })?;
        self.close_sidebar_tab(cx, file_index).await?;
        self.wait(cx, "file closed before search", |view| {
            !view.tab_busy && view.tab_index(file).is_none()
        }).await?;
        self.search(cx, &file_title.to_uppercase()).await?;
        self.capture(cx, "sidebar-search.png")?;
        self.click(cx, &format!("document-{document_id}"))?;
        self.wait(cx, "closed file reopened from search", |view| {
            !view.tab_busy && view.active_tab.is_some()
                && view.active_tab == view.tab_index(file)
                && view.active_document().is_some_and(|result| result.is_ok())
        }).await?;
        let (opening, file_index, count) = self.update(cx, |view, _, _| {
            let index = view.active_tab.unwrap();
            (view.tabs[index].opening.clone(), index, view.tabs.len())
        })?;
        self.click(cx, &format!("tab-menu-{file_index}"))?;
        self.click(cx, "tab-menu-rename")?;
        ensure!(
            self.update(cx, |view, window, cx| {
                window.has_active_dialog(cx) && view.active_tab == Some(file_index)
            })?,
            "File rename did not open its entry point"
        );
        self.key(cx, "escape")?;
        let chat_index = self.update(cx, |view, _, _| {
            view.tabs.iter().position(|tab| matches!(tab.opening.target, EditorTabTarget::Conversation { .. }))
                .expect("open conversation")
        })?;
        self.click(cx, &format!("tab-{chat_index}"))?;
        self.wait(cx, "conversation activated before searching again", |view| {
            !view.tab_busy && view.active_tab == Some(chat_index)
        }).await?;
        self.search(cx, &file_title).await?;
        self.click(cx, &format!("document-{document_id}"))?;
        self.wait(cx, "existing file focused from search with its original generation", |view| {
            !view.tab_busy && view.tabs.len() == count && view.active_tab.is_some_and(|index| {
                view.tabs[index].opening == opening
            })
        }).await?;

        let chat = self.update(cx, |view, _, _| view.tabs[chat_index].opening.clone())?;
        let EditorTabTarget::Conversation { thread_id } = &chat.target else {
            anyhow::bail!("Expected a conversation in the open list");
        };
        self.rename_tab(cx, chat_index, "Updated conversation", true).await?;
        self.wait(cx, "conversation title updated from its menu", |view| {
            !view.fetching
                && view.threads.iter().any(|thread| &thread.id == thread_id && thread.title == "Updated conversation")
                && view.active_tab == Some(chat_index)
        }).await?;
        ensure!(
            matches!(
                wire::command(self.update(cx, |view, _, _| view.address)?, &Request::GetThread {
                    thread_id: thread_id.clone(),
                }).await?,
                Response::Thread { thread } if thread.title == "Updated conversation"
            ),
            "Renaming a conversation did not persist its title"
        );

        self.click(cx, "title-add")?;
        self.click(cx, "new-memo")?;
        self.wait(cx, "new memo opened from the add menu", |view| {
            !view.tab_busy && view.tabs.len() == count + 1 && view.active_tab.is_some_and(|index| {
                view.tabs[index].memo.is_some()
            })
        }).await?;
        let text = "Research notes\n\nA fragment to find later.";
        let (memo_id, memo_index) = self.update(cx, |view, _, cx| {
            let index = view.active_tab.unwrap();
            let tab = &view.tabs[index];
            let EditorTabTarget::Memo { memo_id } = &tab.opening.target else {
                unreachable!("new memo identity");
            };
            cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
            (memo_id.clone(), index)
        })?;
        self.key(cx, "ctrl-v")?;
        self.wait(cx, "memo autosaved", |view| {
            view.tabs[memo_index].memo.as_ref().is_some_and(|memo| {
                !memo.saving && memo.saved_text() == text
            })
        }).await?;
        self.rename_tab(cx, memo_index, "Updated research notes", false).await?;
        let text = "Updated research notes\n\nA fragment to find later.";
        self.wait(cx, "memo renamed without changing its body", |view| {
            view.tabs[memo_index].memo.as_ref().is_some_and(|memo| {
                !memo.saving && memo.saved_text() == text
            })
        }).await?;
        self.verify_pin_menu(cx, memo_index).await?;
        self.click(cx, &format!("tab-{chat_index}"))?;
        self.wait(cx, "memo in the background", |view| {
            !view.tab_busy && view.active_tab == Some(chat_index)
        }).await?;
        ensure!(
            self.update(cx, |view, window, cx| {
                let tab = &mut view.tabs[memo_index];
                let opening = tab.opening.clone();
                let input = tab.memo.as_ref().unwrap().input.clone();
                tab.memo.as_mut().unwrap().saving = true;
                let saving_blocks = view.check_drafts(vec![opening.clone()], window, cx).is_empty();
                input.update(cx, |state, cx| state.set_value("Local unsaved edit", window, cx));
                view.tabs[memo_index].memo.as_mut().unwrap().saving = false;
                let dirty_blocks = view.check_drafts(vec![opening.clone()], window, cx).is_empty();
                input.update(cx, |state, cx| state.set_value(text, window, cx));
                saving_blocks && dirty_blocks && view.check_drafts(vec![opening.clone()], window, cx) == [opening]
            })?,
            "A pending save and a dirty memo must each hold a background tab"
        );
        self.close_sidebar_tab(cx, memo_index).await?;
        self.wait(cx, "memo closed", |view| !view.tab_busy && view.tabs.len() == count).await?;
        self.search(cx, "fragment to find").await?;
        self.click(cx, &format!("memo-result-{memo_id}"))?;
        self.wait(cx, "memo reopened from search", |view| {
            !view.tab_busy && view.active_tab.is_some_and(|index| view.tabs[index].memo.is_some())
        }).await?;
        ensure!(self.update(cx, |view, _, cx| {
            view.tabs[view.active_tab.unwrap()].memo.as_ref().unwrap().input.read(cx).value().as_ref() == text
        })?, "Reopened memo lost its saved text");

        self.close_sidebar_tab(cx, chat_index).await?;
        self.wait(cx, "conversation closed before search", |view| {
            !view.tab_busy && view.tab_index(&chat.target).is_none()
        }).await?;
        self.find_thread(cx, thread_id).await?;
        self.wait(cx, "archived conversation reopened from search", |view| {
            !view.tab_busy && view.selected.as_ref() == Some(thread_id)
                && view.active_tab.is_some_and(|index| {
                    let opened = &view.tabs[index].opening;
                    opened.target == chat.target && opened.generation > chat.generation
                })
        }).await?;
        Ok(())
    }

    pub(super) async fn select_sidebar_tab(&self, cx: &mut AsyncApp, index: usize) -> Result<()> {
        self.wait(cx, "sidebar ready for selection", |view| !view.tab_busy).await?;
        if !self.update(cx, |view, _, _| {
            view.files_panes.active.is_none() && view.active_tab == Some(index) && !view.sidebar_search.visible
        })? {
            self.click(cx, &format!("tab-{index}"))?;
        }
        self.wait(cx, "sidebar tab selected", |view| {
            view.files_panes.active.is_none() && view.active_tab == Some(index) && !view.sidebar_search.visible && !view.tab_busy
        })
        .await
    }

    pub(super) async fn close_sidebar_tab(&self, cx: &mut AsyncApp, index: usize) -> Result<()> {
        self.select_sidebar_tab(cx, index).await?;
        self.click(cx, &format!("close-tab-{index}"))
    }

    async fn rename_tab(&self, cx: &mut AsyncApp, index: usize, title: &str, enter: bool) -> Result<()> {
        self.select_sidebar_tab(cx, index).await?;
        self.click(cx, &format!("tab-menu-{index}"))?;
        self.click(cx, "tab-menu-rename")?;
        self.update(cx, |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(title.into())))?;
        self.key(cx, "ctrl-v")?;
        if enter {
            self.key(cx, "enter")
        } else {
            self.click(cx, "tab-rename-submit")
        }
    }

    fn tap_tab_action(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        use gpui_kit::{AppContext as _, PlatformInput, TouchEvent, TouchId, TouchPhase};

        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let position = window.shot_element_bounds(id)
                .with_context(|| format!("Missing touch target {id}"))?.center();
            for phase in [TouchPhase::Started, TouchPhase::Ended] {
                window.dispatch_event(PlatformInput::Touch(TouchEvent {
                    id: TouchId(1),
                    phase,
                    position,
                    predicted_position: None,
                    force: None,
                }), cx);
            }
            Ok(())
        })?
    }

    async fn verify_pin_menu(&self, cx: &mut AsyncApp, index: usize) -> Result<()> {
        use gpui_kit::AppContext as _;

        let (address, opening, count) = self.update(cx, |view, _, _| {
            (view.address, view.tabs[index].opening.clone(), view.tabs.len())
        })?;
        let menu = format!("tab-menu-{index}");
        let close = cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.shot_element_bounds(&format!("close-tab-{index}"))
                .context("Selected tab has no close button")
        })??;
        ensure!(cx.update_window(self.handle, |_, window, cx| {
            use gpui_kit::px;

            window.draw(cx).clear(cx);
            let row_bounds = |row| window.shot_element_bounds(&format!("tab-{row}"));
            let selected = row_bounds(index).expect("Selected tab");
            close.size.width >= px(44.)
                && close.size.height >= px(44.)
                && selected.size.height >= px(44.)
                && (0..count).filter(|&row| row != index).all(|row| {
                    row_bounds(row).is_some_and(|bounds| {
                        bounds.size.height >= px(44.)
                            && bounds.size.width == selected.size.width
                    }) && window.shot_element_bounds(&format!("tab-menu-{row}")).is_some()
                        && window.shot_element_bounds(&format!("close-tab-{row}"))
                            .is_some_and(|bounds| bounds.origin.x == close.origin.x && bounds.size == close.size)
                })
        })?, "Sidebar tab actions shifted between rows or had undersized hit areas");
        self.capture(cx, "sidebar-selected-en.png")?;
        self.update(cx, |view, _, cx| {
            view.locale = fuzukue_i18n::Locale::supported("ja").expect("Japanese locale");
            cx.notify();
        })?;
        self.capture(cx, "sidebar-selected-ja.png")?;
        self.update(cx, |view, _, cx| {
            view.locale = fuzukue_i18n::Locale::supported("en").expect("English locale");
            cx.notify();
        })?;
        self.search(cx, "drug-a.md").await?;
        self.capture(cx, "sidebar-unselected-en.png")?;
        self.update(cx, |view, _, cx| {
            view.locale = fuzukue_i18n::Locale::supported("ja").expect("Japanese locale");
            cx.notify();
        })?;
        self.capture(cx, "sidebar-unselected-ja.png")?;
        self.update(cx, |view, _, cx| {
            view.locale = fuzukue_i18n::Locale::supported("en").expect("English locale");
            cx.notify();
        })?;
        self.select_sidebar_tab(cx, index).await?;

        self.tap_tab_action(cx, &menu)?;
        ensure!(cx.update_window(self.handle, |_, window, cx| {
            use gpui_kit::px;

            window.draw(cx).clear(cx);
            [&menu[..], "tab-menu-rename", "tab-menu-pin", "tab-menu-close"]
                .into_iter()
                .all(|id| window.shot_element_bounds(id).is_some_and(|bounds| {
                    bounds.size.width >= px(44.) && bounds.size.height >= px(44.)
                }))
        })?, "A tab action has a touch target smaller than 44 logical pixels");
        self.capture(cx, "sidebar-tab-menu-en.png")?;
        self.key(cx, "escape")?;
        ensure!(cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.shot_element_bounds("tab-menu-pin").is_none()
        })?, "Escape did not dismiss the menu");

        self.click(cx, &menu)?;
        ensure!(cx.update_window(self.handle, |_, window, cx| {
            use gpui_kit::{point, px};

            window.draw(cx).clear(cx);
            let list = window.shot_element_bounds("open-tabs").expect("Tab list");
            super::click_at(window, cx, list.bottom_left() + point(px(12.), px(-12.)));
            window.draw(cx).clear(cx);
            window.shot_element_bounds("tab-menu-pin").is_none()
        })?, "Clicking outside did not dismiss the menu");
        self.click(cx, &menu)?;
        self.tap_tab_action(cx, "tab-menu-pin")?;
        self.wait(cx, "memo pinned by the sidebar menu", |view| {
            !view.tab_busy && view.tabs[index].pinned && view.active_tab == Some(index)
        }).await?;
        let mut pinned_order: Vec<_> = (0..count).collect();
        pinned_order.retain(|&row| row != index);
        pinned_order.insert(0, index);
        ensure!(self.tab_order(cx)? == pinned_order, "Pinning changed the relative order of unpinned tabs");
        ensure!(cx.update_window(self.handle, |_, window, _| {
            let pin = window.shot_element_bounds(&format!("unpin-tab-{index}"));
            pin.is_some_and(|pin| pin.origin.x == close.origin.x && pin.size == close.size)
                && window.shot_element_bounds(&format!("close-tab-{index}")).is_none()
                && window.shot_element_bounds("tab-menu-pin").is_none()
        })?, "The pinned tab did not place the pin in the close button slot");
        self.capture(cx, "sidebar-selected-pin-en.png")?;
        let other = (0..count).find(|&row| row != index).expect("Another tab");
        self.tap_tab_action(cx, &format!("tab-{other}"))?;
        self.wait(cx, "another tab selected by touch", |view| {
            !view.tab_busy && view.active_tab == Some(other)
        }).await?;
        ensure!(cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.shot_element_bounds(&format!("unpin-tab-{index}")).is_some()
                && window.shot_element_bounds(&menu).is_some()
                && window.shot_element_bounds(&format!("close-tab-{index}")).is_none()
                && window.shot_element_bounds(&format!("tab-menu-{other}")).is_some()
                && window.shot_element_bounds(&format!("close-tab-{other}")).is_some()
        })?, "Unselected pinned tab must retain its pin and menu");
        self.capture(cx, "sidebar-unselected-pin-en.png")?;
        self.update(cx, |view, _, cx| {
            view.locale = fuzukue_i18n::Locale::supported("ja").expect("Japanese locale");
            cx.notify();
        })?;
        self.capture(cx, "sidebar-unselected-pin-ja.png")?;
        self.tap_tab_action(cx, &format!("tab-{index}"))?;
        self.wait(cx, "pinned tab selected by touch", |view| {
            !view.tab_busy && view.active_tab == Some(index)
        }).await?;
        self.capture(cx, "sidebar-selected-pin-ja.png")?;
        self.click(cx, &menu)?;
        self.capture(cx, "sidebar-tab-menu-ja.png")?;
        self.key(cx, "escape")?;
        self.update(cx, |view, _, cx| {
            view.locale = fuzukue_i18n::Locale::supported("en").expect("English locale");
            cx.notify();
        })?;

        let (handle, view) = cx.update(|cx| {
            gpui_kit::open_window(window_options(cx), cx, |window, cx| {
                use gpui_kit::AppContext as _;
                cx.new(|cx| Client::new(address, None, window, cx))
            })
        })?;
        let restarted = Runner { handle: handle.into(), view, output: self.output.clone() };
        restarted.wait(cx, "pinned memo loaded by a new client", |view| {
            !view.fetching && !view.tab_busy && view.tabs.len() == count
                && view.tabs.get(index).is_some_and(|tab| tab.opening == opening && tab.pinned)
        }).await?;
        ensure!(restarted.tab_order(cx)? == pinned_order, "Restart changed the pinned order");
        restarted.update(cx, |_, window, _| window.remove_window())?;

        self.click(cx, &menu)?;
        self.click(cx, "tab-menu-pin")?;
        self.wait(cx, "memo unpinned by the sidebar menu", |view| {
            !view.tab_busy && !view.tabs[index].pinned && view.active_tab == Some(index)
        }).await?;
        ensure!(self.tab_order(cx)? == (0..count).collect::<Vec<_>>(), "Unpinning did not restore the original order");
        Ok(())
    }

    fn tab_order(&self, cx: &mut AsyncApp) -> Result<Vec<usize>> {
        use gpui_kit::AppContext as _;

        let count = self.update(cx, |view, _, _| view.tabs.len())?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let mut rows: Vec<_> = (0..count).map(|index| {
                let bounds = window.shot_element_bounds(&format!("tab-{index}")).expect("Tab row");
                (index, bounds.origin.y)
            }).collect();
            rows.sort_by(|(_, y), (_, other)| y.partial_cmp(other).expect("Valid tab position"));
            rows.into_iter().map(|(index, _)| index).collect()
        })
    }

    pub(super) async fn search(&self, cx: &mut AsyncApp, query: &str) -> Result<()> {
        if !self.update(cx, |view, _, _| view.sidebar_search.visible)? {
            self.click(cx, "search-tabs")?;
        }
        self.wait(cx, "sidebar search catalogue loaded", |view| {
            view.sidebar_search.visible && !view.sidebar_search.loading && !view.fetching
        }).await?;
        self.update(cx, |view, window, cx| {
            view.sidebar_search.input.update(cx, |input, cx| {
                input.set_value(query, window, cx);
            });
        })?;
        Ok(())
    }

    pub(super) async fn find_thread(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        let title = self.update(cx, |view, _, _| {
            view.threads.iter().find(|thread| thread.id == id).map(|thread| thread.title.clone())
        })?.context("Conversation missing from the search catalogue")?;
        self.search(cx, &title).await?;
        self.click(cx, &format!("thread-{id}"))
    }

    async fn verify_document_creations(
        &self,
        address: SocketAddr,
        startup_document: &Path,
        main: Document,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let main_id = main.id.clone();
        let thread = self
            .update(cx, |view, _, _| view.selected.clone())?
            .context("The creation test needs an open conversation")?;
        let original_tabs = open_tabs(address).await?;
        emit_creation(
            address,
            &thread,
            "explicit",
            vec![main.clone()],
            Some(main.id.clone()),
        )
        .await?;
        self.wait(cx, "creation focused the existing document", |view| {
            !view.tab_busy && view.active_tab == Some(0) && view.tabs[0].viewer.is_some()
        })
        .await?;
        ensure!(
            open_tabs(address).await? == original_tabs,
            "Creation changed the open tab set"
        );
        self.click(cx, "tab-4")?;
        self.wait(cx, "creation replay preserved conversation focus", |view| {
            !view.tab_busy
                && view.selected.as_deref() == Some(&thread)
                && view
                    .transcript
                    .as_ref()
                    .is_some_and(|transcript| transcript.cursor > 0)
        })
        .await?;

        let name = "supporting-notes.md";
        fs::write(
            startup_document.with_file_name(name),
            "# Supporting notes\n",
        )?;
        let mut locator = main.locator.clone();
        locator.relative_path = name.into();
        let response = wire::command(
            address,
            &Request::RegisterDocument {
                locator,
                display_name: name.into(),
                origin_thread_id: Some(thread.clone()),
            },
        )
        .await?;
        let Response::Document { document: support } = response else {
            return Err(unexpected(response));
        };
        emit_creation(
            address,
            &thread,
            "ambiguous",
            vec![main, support.clone()],
            None,
        )
        .await?;
        self.wait(cx, "ambiguous creation displayed both candidates", |view| {
            !view.tab_busy
                && view.selected.as_deref() == Some(&thread)
                && view.transcript.as_ref().is_some_and(|transcript| {
                    transcript.document_candidates.values().any(|creation| {
                        creation.documents.len() == 2 && creation.main_document_id.is_none()
                    })
                })
        })
        .await?;
        ensure!(
            open_tabs(address).await? == original_tabs,
            "Ambiguous creation added a tab"
        );
        self.capture(cx, "chat-created-document-candidates.png")?;
        self.click_view_item(cx, "inbox")?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            ensure!(window.shot_element_bounds(&format!("inbox-generated-{}", support.id)).is_some());
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "dogfood-inbox-generated.png")?;
        self.click_view_item(cx, "inbox")?;

        self.close_sidebar_tab(cx, 0).await?;
        self.wait(cx, "generated document explicitly closed", |view| {
            !view.tab_busy && view.tabs.len() == 4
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
            .wait(
                cx,
                "closed generated tab stayed closed at startup",
                |view| {
                    !view.tab_busy
                        && !view.fetching
                        && view.tabs.iter().map(|tab| &tab.opening).eq(expected.iter())
                },
            )
            .await?;
        restarted.find_thread(cx, &thread).await?;
        restarted
            .wait(
                cx,
                "creation history replayed without reopening the closed tab",
                |view| {
                    !view.tab_busy
                        && view.selected.as_deref() == Some(&thread)
                        && view
                            .transcript
                            .as_ref()
                            .is_some_and(|transcript| transcript.document_candidates.len() == 1)
                        && view.tabs.iter().map(|tab| &tab.opening).eq(expected.iter())
                },
            )
            .await?;
        restarted.capture(cx, "chat-created-documents-after-restart.png")?;

        let index = restarted.update(cx, |view, _, _| {
            view.transcript
                .as_ref()
                .unwrap()
                .document_candidates
                .keys()
                .copied()
                .next()
                .unwrap()
        })?;
        restarted.click(cx, &format!("created-document-{index}-{}", support.id))?;
        restarted
            .wait(
                cx,
                "candidate opened explicitly from conversation",
                |view| {
                    !view.tab_busy
                        && view.tabs.len() == expected.len() + 1
                        && view.active_tab.is_some_and(|index| {
                            view.tabs[index].opening.target
                                == EditorTabTarget::Document {
                                    document_id: support.id.clone(),
                                }
                                && view.tabs[index].viewer.is_some()
                        })
                },
            )
            .await?;
        restarted.verify_document_command(address, startup_document, &thread, support, cx).await?;
        restarted.search(cx, "drug-a.md").await?;
        restarted.click(cx, &format!("document-{main_id}"))?;
        let main = EditorTabTarget::Document { document_id: main_id };
        restarted.wait(cx, "closed startup document reopened from search", |view| {
            !view.tab_busy && view.active_tab.is_some() && view.active_tab == view.tab_index(&main)
        }).await?;
        restarted.verify_sidebar(cx, &main).await?;
        restarted.verify_offline_memo_recovery(address, cx).await
    }

    async fn verify_document_command(
        &self,
        address: SocketAddr,
        startup_document: &Path,
        thread: &str,
        support: Document,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.find_thread(cx, thread).await?;
        self.wait(cx, "parent conversation is open", |view| {
            !view.tab_busy && view.selected.as_deref() == Some(thread) && view.transcript.is_some()
        }).await?;
        let previous = open_tabs(address).await?;
        let name = "generated-main.md";
        let path = startup_document.with_file_name(name);
        let original = "# Generated draft\n\n猫のメモ\n";
        fs::write(&path, original)?;
        let mut locator = support.locator.clone();
        locator.relative_path = name.into();
        let response = wire::command(address, &Request::RegisterDocument {
            locator, display_name: name.into(), origin_thread_id: Some(thread.into()),
        }).await?;
        let Response::Document { document } = response else { return Err(unexpected(response)) };
        emit_creation(address, thread, "unique-main", vec![document.clone(), support], Some(document.id.clone())).await?;
        let target = EditorTabTarget::Document { document_id: document.id.clone() };
        self.wait(cx, "unique main document opened and focused", |view| {
            !view.tab_busy && view.active_tab.is_some_and(|index| view.tabs[index].opening.target == target)
        }).await?;
        let opened = open_tabs(address).await?;
        ensure!(opened.len() == previous.len() + 1 && opened[..previous.len()] == previous
            && opened.last().is_some_and(|tab| tab.target == target));
        let command = "Add a short concluding line.";
        let viewer = self.update(cx, |view, _, _| view.tabs[view.active_tab.unwrap()].viewer.clone())?
            .context("Missing generated document viewer")?;
        let start = Instant::now();
        while !self.update(cx, |_, _, cx| viewer.read(cx).shot_content_ready())? {
            ensure!(start.elapsed() < Duration::from_secs(12), "Waiting for the generated document text");
            smol::Timer::after(Duration::from_millis(15)).await;
        }
        self.click(cx, "toggle-document-source")?;
        self.key(cx, "ctrl-a")?;
        self.update(cx, |view, window, cx| {
            let id = &document.id;
            view.document_commands[id].input.update(cx, |input, cx| input.set_value(command, window, cx));
        })?;
        self.capture(cx, "document-command.png")?;
        self.click(cx, "document-command-send")?;
        self.wait(cx, "command arrived in the document's parent conversation", |view| {
            view.selected.as_deref() == Some(thread) && view.transcript.as_ref().is_some_and(|transcript| {
                transcript.lines.iter().any(|line| line.role == Role::User && line.text == command)
                    && transcript.document_edits.values().any(|reference| reference.document_id == document.id)
            })
        }).await?;
        let (index, reference) = self.update(cx, |view, _, _| {
            view.transcript.as_ref().unwrap().document_edits.iter()
                .find(|(_, reference)| reference.document_id == document.id)
                .map(|(index, reference)| (*index, reference.clone())).unwrap()
        })?;
        let proposal = wire::command(address, &Request::GetDocumentEditProposal {
            document_id: document.id.clone(), client_request_id: reference.client_request_id.clone(),
        }).await?;
        let Response::DocumentEditProposal { edit, proposal, .. } = proposal else { return Err(unexpected(proposal)) };
        ensure!(edit.base == DocumentSnapshot::new(original.into()) && proposal.base_revision == edit.base.revision
            && edit.selection.is_some_and(|range| range.start == 0 && range.end == original.len()),
            "The first command did not send the displayed document and its revision");
        ensure!(fs::read_to_string(&path)? == original, "The proposal wrote to the file before confirmation");
        ensure!(open_tabs(address).await? == opened, "Sending to the existing parent changed the tab set");

        let review = format!("review-document-edit-{index}");
        let apply = format!("apply-document-edit-{index}");
        self.click(cx, &review)?;
        self.wait(cx, "initial conversation edit preview", |view| {
            view.edit_reviews.get(&reference).and_then(|state| state.preview.as_ref())
                .is_some_and(|preview| preview.current_revision == edit.base.revision && preview.text == proposal.text)
        }).await?;
        self.scroll_to_conversation_action(cx, &apply).await?;
        self.capture(cx, "conversation-edit-preview.png")?;
        let external = format!("Reviewer note.\n\n{original}");
        fs::write(&path, &external)?;
        self.click(cx, &apply)?;
        self.wait(cx, "WriteDocument rejected the stale preview", |view| {
            view.edit_reviews.get(&reference).and_then(|state| state.notice.as_deref())
                == Some(view.locale.text("fuzukue-client-edit-revision-changed"))
        }).await?;
        ensure!(fs::read_to_string(&path)? == external, "A stale preview overwrote a concurrent edit");
        self.click(cx, &review)?;
        let expected = format!("Reviewer note.\n\n{}", proposal.text);
        self.wait(cx, "refreshed preview includes the external change", |view| {
            view.edit_reviews.get(&reference).and_then(|state| state.preview.as_ref())
                .is_some_and(|preview| preview.text == expected && preview.conflicts.is_empty())
        }).await?;
        self.scroll_to_conversation_action(cx, &apply).await?;
        self.click(cx, &apply)?;
        self.wait(cx, "the merged edit was saved through WriteDocument", |view| {
            view.edit_reviews.get(&reference).and_then(|state| state.notice.as_deref())
                == Some(view.locale.text("fuzukue-client-edit-applied"))
        }).await?;
        ensure!(fs::read_to_string(&path)? == expected, "The file does not match the confirmed preview");
        self.capture(cx, "conversation-edit-applied.png")
    }

    pub(super) async fn pick_file(&self, cx: &mut AsyncApp, path: &str) -> Result<()> {
        self.browse_toryo(cx).await?;
        let mut relative = String::new();
        for (depth, component) in path.split('/').enumerate() {
            if !relative.is_empty() {
                relative.push('/');
            }
            relative.push_str(component);
            let id = format!("folder-row-{}-{relative}", depth + 1);
            self.wait_document_button(cx, &id).await?;
            self.click(cx, &id)?;
        }
        Ok(())
    }

    async fn scroll_to_conversation_action(&self, cx: &mut AsyncApp, id: &str) -> Result<()> {
        self.update(cx, |view, _, cx| {
            view.scroll.scroll_to_end();
            cx.notify();
        })?;
        self.wait_document_button(cx, id).await
    }

    async fn browse_toryo(&self, cx: &mut AsyncApp) -> Result<()> {
        self.search(cx, "").await?;
        self.click(cx, "open-document")?;
        self.wait_document_button(cx, "folder-root-0").await?;
        self.click(cx, "folder-root-0")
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

async fn emit_creation(
    address: SocketAddr,
    thread: &str,
    operation: &str,
    documents: Vec<Document>,
    main_document_id: Option<String>,
) -> Result<()> {
    let event_id = format!("fixture-{thread}-{operation}");
    let creation = DocumentCreation {
        event_id: event_id.clone(),
        conversation_id: thread.into(),
        operation_id: operation.into(),
        documents,
        main_explicit: main_document_id.is_some(),
        main_document_id,
    };
    match wire::command(
        address,
        &Request::ExternalEvent {
            thread_id: thread.into(),
            idempotency_key: event_id,
            text: serde_json::to_string(&creation)?,
        },
    )
    .await?
    {
        Response::ExternalEventAccepted { thread_id } if thread_id == thread => Ok(()),
        response => Err(unexpected(response)),
    }
}

pub(super) async fn open_tabs(address: SocketAddr) -> Result<Vec<EditorTab>> {
    match wire::command(address, &Request::ListEditorTabs).await? {
        Response::EditorTabs { tabs, .. } => Ok(tabs),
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
    let close = read_proxy_request(&mut first, server).await?;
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
    let retry = read_proxy_request(&mut repeated, server).await?;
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
    drop(repeated); // Also exercise reconnecting a cached command socket.

    let (list, _) = listener.accept().await?;
    let mut list = BufReader::new(list);
    let line = read_proxy_request(&mut list, server).await?;
    let request = serde_json::from_str(&line)?;
    ensure!(matches!(request, Request::ListEditorTabs));
    let mut snapshot = serde_json::to_vec(&wire::command(server, &request).await?)?;
    snapshot.push(b'\n');
    list.get_mut().write_all(&snapshot).await?;
    drop(list);

    let (fallback, _) = listener.accept().await?;
    let mut fallback = BufReader::new(fallback);
    let line = read_proxy_request(&mut fallback, server).await?;
    let request = serde_json::from_str(&line)?;
    ensure!(matches!(request, Request::RecordEditorTabUse { .. }));
    let mut response = serde_json::to_vec(&wire::command(server, &request).await?)?;
    response.push(b'\n');
    fallback.get_mut().write_all(&response).await?;
    Ok(())
}

async fn read_proxy_request(client: &mut BufReader<TcpStream>, server: SocketAddr) -> Result<String> {
    let mut line = String::new();
    ensure!(client.read_line(&mut line).await? > 0, "The client closed before sending a request");
    if matches!(serde_json::from_str::<Request>(&line)?, Request::Hello { .. }) {
        let mut target = BufReader::new(TcpStream::connect(server).await?);
        target.get_mut().write_all(line.as_bytes()).await?;
        let mut response = String::new();
        ensure!(target.read_line(&mut response).await? > 0, "The fixture did not answer Hello");
        client.get_mut().write_all(response.as_bytes()).await?;
        line.clear();
        ensure!(client.read_line(&mut line).await? > 0, "The client closed after Hello");
    }
    Ok(line)
}

pub(super) async fn create_memo(address: SocketAddr, key: &str) -> Result<EditorTab> {
    match wire::command(address, &Request::CreateMemo { client_request_id: key.into() }).await? {
        Response::EditorTabChanged { tab: Some(tab) } => Ok(tab),
        response => Err(unexpected(response)),
    }
}

async fn expire_for_capture(address: SocketAddr, tab: &EditorTab) -> Result<()> {
    let mut connection = BufReader::new(TcpStream::connect(address).await?);
    let mut request = serde_json::to_vec(&serde_json::json!({
        "op": "fixture_expire_editor_tab", "tab": tab,
    }))?;
    request.push(b'\n');
    connection.get_mut().write_all(&request).await?;
    let mut line = String::new();
    connection.read_line(&mut line).await?;
    match serde_json::from_str(&line)? {
        Response::EditorTabChanged { tab: Some(expired) } if expired == *tab => Ok(()),
        response => Err(unexpected(response)),
    }
}

async fn relay_tabs(listener: TcpListener, address: SocketAddr, connection_epoch: Arc<AtomicUsize>) {
    while let Ok((client, _)) = listener.accept().await {
        // Odd epochs reject connections. Every new epoch also drops existing streams.
        let epoch = connection_epoch.load(Ordering::SeqCst);
        if epoch % 2 != 0 {
            continue;
        }
        let connection_epoch = connection_epoch.clone();
        smol::spawn(async move {
            let Ok(server) = TcpStream::connect(address).await else { return };
            let client_writer = client.clone();
            let server_writer = server.clone();
            smol::future::race(
                async {
                    smol::future::race(
                        smol::io::copy(client, server_writer),
                        smol::io::copy(server, client_writer),
                    ).await.ok();
                },
                async {
                    while connection_epoch.load(Ordering::SeqCst) == epoch {
                        smol::Timer::after(Duration::from_millis(10)).await;
                    }
                },
            ).await;
        }).detach();
    }
}
