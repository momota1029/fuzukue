//! Only local UI gestures live here. All external operations go through the
//! live post's MCP connection in the resident desk fixture.
use super::Runner;
use anyhow::{bail, ensure, Result};
use gpui_kit::{AsyncApp, EntityInputHandler as _};
use std::time::Duration;

const ADD: &str = "yumark-app-button-add";

impl Runner {
    pub(super) async fn send_app_post(&self, cx: &mut AsyncApp, scene: &str) -> Result<()> {
        let bundled = scene != "app_file";
        if bundled {
            self.wait_visible(cx, "launch-book").await?;
            self.click(cx, "launch-book")?;
        } else {
            self.update(cx, |v, w, cx| {
                let i = v
                    .tabs
                    .iter()
                    .position(|t| {
                        t.document
                            .as_ref()
                            .is_some_and(|d| d.locator.relative_path == "book.yu")
                    })
                    .unwrap();
                v.activate_tab(i, w, cx);
            })?;
        }
        self.wait(cx, "active app", |v| {
            v.tabs_available()
                && v.activating.is_none()
                && v.book_active == bundled
                && v.active_app_host().is_some()
        })
        .await?;
        let number = if scene == "app_second" { 2 } else { 1 };
        self.wait_document_button(cx, &format!("app-workspace-{number}"))
            .await?;
        self.click(cx, &format!("app-workspace-{number}"))?;
        match scene {
            "app_file" | "app_post" | "app_second" => self.wait_book(cx, "", "待機").await?,
            "app_return" => self.wait_book(cx, "付録", "追加　付録").await?,
            _ => bail!("unexpected workspace scene"),
        }
        let message = format!("Fixture audit {scene}");
        let (book, before, parent) = self.update(cx, |v, _, _| {
            let book = v.active_app_host().unwrap().0.entity_id();
            (
                book,
                v.app_chats
                    .get(&(book, number))
                    .and_then(|c| c.thread.clone()),
                v.tabs
                    .iter()
                    .find_map(|t| t.document.as_ref().map(|d| d.parent.clone())),
            )
        })?;
        ensure!(before.is_some() == (scene == "app_return"));
        self.wait_visible(cx, "app-chat-handle").await?;
        self.hover(cx, "app-chat-handle")?;
        self.wait_visible(cx, "app-chat-field").await?;
        smol::Timer::after(Duration::from_millis(240)).await;
        self.click(cx, "app-chat-field")?;
        self.paste_editor(cx, &message)?;
        // Moving the pointer out while typing must leave the composer open.
        self.hover(cx, ADD)?;
        smol::Timer::after(Duration::from_millis(240)).await;
        self.assert_visible(cx, "app-chat-send", true)?;
        let key = self.update(cx, |v, _, cx| {
            let number = v.active_app_host()?.0.read(cx).app_workspace_number()?;
            let key = (book, number);
            let chat = v.app_chats.get(&key)?;
            (chat.input.read(cx).value().as_ref() == message.as_str()).then_some(key)
        })?;
        let Some(key) = key else {
            bail!("Missing app chat input")
        };
        self.click(cx, "app-chat-send")?;
        self.wait(cx, "accepted app chat", |v| {
            v.app_chats.get(&key).is_some_and(|chat| !chat.sending)
        })
        .await?;
        ensure!(
            self.update(cx, |v, _, cx| {
                let chat = &v.app_chats[&key];
                chat.error.is_none()
                    && chat.input.read(cx).value().is_empty()
                    && v.active_app_host()
                        .is_some_and(|(host, _)| host.entity_id() == key.0)
                    && v.tabs
                        .iter()
                        .find_map(|t| t.document.as_ref().map(|d| d.parent.clone()))
                        == parent
                    && chat.thread.as_ref().is_some_and(|id| {
                        before.as_ref().is_none_or(|previous| previous == id)
                            && v.app_chats
                                .iter()
                                .all(|(other, c)| other == &key || c.thread.as_ref() != Some(id))
                    })
            })?,
            "App chat did not acknowledge the post in place"
        );
        Ok(())
    }

    pub(super) async fn inspect_yumark_app(&self, cx: &mut AsyncApp, name: &str) -> Result<()> {
        const FIRST: &str = "第1章";
        const BOTH: &str = "第1章\n第2章";
        ensure!(
            self.update(cx, |v, _, _| {
                v.book_active
                    || v.active_tab
                        .and_then(|i| v.tabs[i].document.as_ref())
                        .is_some_and(|doc| doc.locator.relative_path == "book.yu")
            })?,
            "MCP left the active book tab"
        );
        match name {
            "yumark-app-open" => {
                self.wait_document_button(cx, "toggle-yumark-app").await?;
                self.click(cx, "toggle-yumark-app")?;
                self.wait_book(cx, "", "待機").await?;
                self.assert_visible(cx, "share-yumark-app", false)?;
                self.capture(cx, "mcp-yumark-app-private.png")?;
            }
            "yumark-app-click" => {
                self.wait_book(cx, FIRST, "追加　第1章").await?;
                self.wait_visible(cx, ADD).await?;
                self.capture(cx, "mcp-yumark-app-chat.png")?;
                self.click(cx, ADD)?;
                self.wait_book(cx, BOTH, "追加　第2章").await?;
                self.capture(cx, "mcp-yumark-app-button.png")?;
            }
            "yumark-app-undo" => {
                self.wait_book(cx, FIRST, "取り消し　第2章").await?;
                self.capture(cx, "mcp-yumark-app-undo.png")?;
            }
            "yumark-app-posted" => {
                self.wait_book(cx, "付録", "追加　付録").await?;
                self.capture(cx, "mcp-yumark-app-posted.png")?;
            }
            "yumark-app-other" => {
                self.click(cx, "add-app-workspace")?;
                self.wait_book(cx, "", "待機").await?;
                ensure!(
                    self.update(cx, |v, _, cx| {
                        v.book.as_ref().is_some_and(|viewer| {
                            let app = viewer.read(cx);
                            app.app_workspace_number() == Some(2)
                                && app.desk_app_session().is_some()
                        })
                    })?,
                    "Expected a fresh second workspace"
                );
                self.capture(cx, "mcp-yumark-app-other.png")?;
            }
            "yumark-app-back" => {
                self.wait_book(cx, "", "待機").await?;
                self.click(cx, "app-workspace-1")?;
                self.wait_book(cx, "付録", "追加　付録").await?;
            }
            "yumark-app-ime" | "yumark-app-commit" => {
                let composing = name == "yumark-app-ime";
                if composing {
                    self.wait_book(cx, "序論\n結論", "目次を編集").await?;
                    self.click(cx, "yumark-app-editor-outline")?;
                    self.key(cx, "ctrl-a")?;
                    self.paste_editor(cx, "序論\n")?;
                }
                self.update(cx, |v, w, cx| {
                    let outline = v.tabs[v.active_tab.unwrap()]
                        .viewer
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .shot_app_editor("outline")
                        .unwrap();
                    outline.update(cx, |e, cx| {
                        if composing {
                            e.replace_and_mark_text_in_range(None, "ほんぶん", Some(4..4), w, cx);
                        } else {
                            e.replace_text_in_range(None, "本文", w, cx);
                        }
                    });
                })?;
                if !composing {
                    self.wait_book(cx, "序論\n本文", "目次を編集").await?;
                    self.capture(cx, "mcp-yumark-app-edited.png")?;
                }
            }
            _ => bail!("Unknown Yumark app fixture step {name}"),
        }
        Ok(())
    }

    async fn wait_book(&self, cx: &mut AsyncApp, outline: &str, status: &str) -> Result<()> {
        let start = std::time::Instant::now();
        loop {
            if self.update(cx, |client, _, cx| {
                client.active_app_host().is_some_and(|(v, _)| {
                    let viewer = v.read(cx);
                    viewer.shot_app_revision().is_some()
                        && viewer.shot_app_error().is_none()
                        && viewer.shot_app_text("outline") == Some(outline)
                        && viewer.shot_app_text("status") == Some(status)
                })
            })? {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "Waiting for {status}"
            );
            smol::Timer::after(Duration::from_millis(20)).await;
        }
    }
}
