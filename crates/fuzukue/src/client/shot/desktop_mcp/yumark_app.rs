//! Only local UI gestures live here. All external operations go through the
//! live post's MCP connection in the resident desk fixture.
use super::Runner;
use anyhow::{bail, ensure, Result};
use gpui_kit::{AsyncApp, EntityInputHandler as _};
use std::time::Duration;

const SHARE: &str = "share-yumark-app";
const ADD: &str = "yumark-app-button-add";

impl Runner {
    pub(super) async fn send_app_post(&self, cx: &mut AsyncApp) -> Result<()> {
        let book = self.update(cx, |v, w, cx| {
            let i = v.tabs.iter().position(|t| {
                t.document
                    .as_ref()
                    .is_some_and(|d| d.locator.relative_path == "book.yu")
            })?;
            let id = v.tabs[i].document.as_ref()?.id.clone();
            v.activate_tab(i, w, cx);
            Some(id)
        })?;
        let Some(book) = book else {
            bail!("Missing book tab")
        };
        self.wait(cx, "active app", |v| {
            v.tabs_available()
                && v.activating.is_none()
                && v.active_tab
                    .and_then(|i| v.tabs[i].document.as_ref())
                    .is_some_and(|d| d.id == book)
        })
        .await?;
        self.wait_book(cx, "序論\n本文", "目次を編集").await?;
        self.wait_visible(cx, "app-chat-handle").await?;
        self.hover(cx, "app-chat-handle")?;
        self.wait_visible(cx, "app-chat-field").await?;
        smol::Timer::after(Duration::from_millis(240)).await;
        self.click(cx, "app-chat-field")?;
        self.paste_editor(cx, "Fixture audit app_post")?;
        // Moving the pointer out while typing must leave the composer open.
        self.hover(cx, ADD)?;
        smol::Timer::after(Duration::from_millis(240)).await;
        self.assert_visible(cx, "app-chat-send", true)?;
        let key = self.update(cx, |v, _, cx| {
            let number = v.tabs[v.active_tab?]
                .viewer
                .as_ref()?
                .read(cx)
                .app_workspace_number()?;
            let key = (book, number);
            let chat = v.app_chats.get(&key)?;
            (chat.input.read(cx).value().as_ref() == "Fixture audit app_post").then_some(key)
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
                    && v.active_tab
                        .and_then(|i| v.tabs[i].document.as_ref())
                        .is_some_and(|d| {
                            d.id == key.0
                                && d.parent
                                    .as_ref()
                                    .is_some_and(|p| chat.thread.as_ref() == Some(&p.thread_id))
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
                v.active_tab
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
                self.wait_visible(cx, SHARE).await?;
                self.capture(cx, "mcp-yumark-app-private.png")?;
            }
            "yumark-app-share" => {
                self.click(cx, SHARE)?;
            }
            "yumark-app-click" => {
                self.wait_book(cx, FIRST, "追加　第1章").await?;
                self.wait_visible(cx, ADD).await?;
                self.capture(cx, "mcp-yumark-app-shared.png")?;
                self.click(cx, ADD)?;
                self.wait_book(cx, BOTH, "追加　第2章").await?;
                self.capture(cx, "mcp-yumark-app-button.png")?;
            }
            "yumark-app-revoke" => {
                self.wait_book(cx, FIRST, "取り消し　第2章").await?;
                self.capture(cx, "mcp-yumark-app-undo.png")?;
                self.click(cx, SHARE)?;
            }
            "yumark-app-private" => {
                self.wait_book(cx, FIRST, "取り消し　第2章").await?;
                self.capture(cx, "mcp-yumark-app-unshared.png")?;
            }
            "yumark-app-posted" => {
                self.wait_book(cx, "序論\n本文\n付録", "追加　付録").await?;
                self.capture(cx, "mcp-yumark-app-posted.png")?;
            }
            "yumark-app-other" => {
                self.click(cx, "add-app-workspace")?;
                self.wait_book(cx, "", "待機").await?;
                self.click(cx, SHARE)?;
                ensure!(
                    self.update(cx, |v, _, cx| {
                        v.tabs[v.active_tab.unwrap()]
                            .viewer
                            .as_ref()
                            .is_some_and(|viewer| {
                                let app = viewer.read(cx);
                                app.app_workspace_number() == Some(2)
                                    && app.desk_app_session().is_some()
                            })
                    })?,
                    "Second workspace should also be shared"
                );
                self.capture(cx, "mcp-yumark-app-other.png")?;
            }
            "yumark-app-back" => {
                self.wait_book(cx, "", "待機").await?;
                self.click(cx, "app-workspace-1")?;
                self.wait_book(cx, "序論\n本文\n付録", "追加　付録").await?;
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
        self.wait_editor(cx, status, |viewer, _| {
            viewer.shot_app_revision().is_some()
                && viewer.shot_app_error().is_none()
                && viewer.shot_app_text("outline") == Some(outline)
                && viewer.shot_app_text("status") == Some(status)
        })
        .await
    }
}
