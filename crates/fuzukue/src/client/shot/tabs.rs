use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{EditorTab, Request, Response};
use gpui_kit::{component::WindowExt as _, AsyncApp, ClipboardItem};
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
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let original = fs::read_to_string(startup_document)?;
        let fixtures = tempfile::tempdir()?;
        let alias = fixtures.path().join("alias.md");
        symlink(startup_document, &alias)?;
        let notes = fixtures.path().join("local-notes.md");
        fs::write(&notes, "# Local notes\n\nOpened from the file picker.\n")?;

        self.wait(cx, "startup document tab", |view| {
            !view.fetching && view.active_tab == Some(0) && view.tabs.len() == 1
        })
        .await?;
        let document_viewer = self
            .update(cx, |view, _, _| {
                view.tabs[0]
                    .viewer
                    .as_ref()
                    .map(|viewer| viewer.downgrade())
            })?
            .context("Startup argument did not open an editor tab")?;
        let opening = open_tabs(address).await?.remove(0);
        ensure!(
            self.update(cx, |view, window, cx| {
                let focus = window.focused(cx);
                view.check_drafts(vec![opening.clone()], window, cx).is_empty()
                    && focus == window.focused(cx)
            })?,
            "The active editor must hold its tab and keep its focus during a draft check"
        );
        let fuzukue_server_protocol::EditorTabTarget::Document { document_id } = opening.target
        else {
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
        self.wait(cx, "conversation tab activated", |view| view.active_tab == Some(2) && !view.tab_busy)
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

        self.pick_file(cx, Some(alias)).await?;
        self.wait(cx, "canonical alias focuses the existing tab", |view| {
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
            "Opening an alias replaced the existing editor or its draft"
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

        self.pick_file(cx, Some(notes.clone())).await?;
        self.wait(cx, "new file picker document", |view| {
            view.tabs.len() == 4 && view.active_tab == Some(3) && view.tabs[3].viewer.is_some()
        })
        .await?;
        self.capture(cx, "stage1-file-picker-opened.png")?;

        self.pick_file(cx, Some(fixtures.path().join("missing.md"))).await?;
        self.wait(
            cx,
            "missing file reported without replacing the editor",
            |view| {
                view.document_error.is_some() && view.tabs.len() == 4 && view.active_tab == Some(3)
            },
        )
        .await?;
        self.click(cx, "dismiss-document-error")?;
        self.pick_file(cx, None).await?;
        ensure!(
            self.update(cx, |view, _, _| {
                view.shot_document_selection.is_none() && view.tabs.len() == 4
            })?,
            "Canceling the file picker changed the tab list"
        );
        let open = open_tabs(address).await?;
        self.close_sidebar_tab(cx, 3).await?;
        self.wait(cx, "picker document closed", |view| {
            !view.tab_busy && view.tabs.len() == 3
        })
        .await?;
        self.pick_file(cx, Some(notes)).await?;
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
        restarted.verify_sidebar(cx, &before[0].target).await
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

        self.click(cx, "new-memo")?;
        self.wait(cx, "new memo opened from the sidebar", |view| {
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

    async fn select_sidebar_tab(&self, cx: &mut AsyncApp, index: usize) -> Result<()> {
        if !self.update(cx, |view, _, _| {
            view.active_tab == Some(index) && !view.sidebar_search.visible
        })? {
            self.click(cx, &format!("tab-{index}"))?;
        }
        self.wait(cx, "sidebar tab selected", |view| {
            view.active_tab == Some(index) && !view.sidebar_search.visible && !view.tab_busy
        })
        .await
    }

    async fn close_sidebar_tab(&self, cx: &mut AsyncApp, index: usize) -> Result<()> {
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
                            && bounds.size.width >= selected.size.width + close.size.width
                    }) && window.shot_element_bounds(&format!("tab-menu-{row}")).is_none()
                        && window.shot_element_bounds(&format!("close-tab-{row}")).is_none()
                })
        })?, "Unselected tabs exposed menu or close controls, or tab hit areas were too small");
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
        ensure!(cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            (0..count).all(|row| {
                window.shot_element_bounds(&format!("tab-menu-{row}")).is_none()
                    && window.shot_element_bounds(&format!("close-tab-{row}")).is_none()
            })
        })?, "Search left a tab menu or close button visible");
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
                && window.shot_element_bounds(&menu).is_none()
                && window.shot_element_bounds(&format!("close-tab-{index}")).is_none()
                && window.shot_element_bounds(&format!("tab-menu-{other}")).is_some()
                && window.shot_element_bounds(&format!("close-tab-{other}")).is_some()
        })?, "Unselected pinned tab must retain its pin but hide its menu");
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

    pub(super) async fn pick_file(&self, cx: &mut AsyncApp, path: Option<PathBuf>) -> Result<()> {
        self.search(cx, "").await?;
        // Xvfb does not run a desktop portal. Reply to GPUI's file selection
        // channel and exercise the same callback as the native dialog.
        let (reply, selection) = futures::channel::oneshot::channel();
        self.update(cx, |view, _, _| {
            view.shot_document_selection = Some(selection)
        })?;
        self.click(cx, "open-document")?;
        ensure!(
            reply.send(Ok(path.map(|path| vec![path]))).is_ok(),
            "File picker dropped its response"
        );
        Ok(())
    }
}

async fn open_tabs(address: SocketAddr) -> Result<Vec<EditorTab>> {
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

    let (fallback, _) = listener.accept().await?;
    let mut fallback = BufReader::new(fallback);
    let mut line = String::new();
    fallback.read_line(&mut line).await?;
    let request = serde_json::from_str(&line)?;
    ensure!(matches!(request, Request::RecordEditorTabUse { .. }));
    let mut response = serde_json::to_vec(&wire::command(server, &request).await?)?;
    response.push(b'\n');
    fallback.get_mut().write_all(&response).await?;
    Ok(())
}
