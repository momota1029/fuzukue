//! Only local UI gestures live here. All external operations go through the
//! live post's MCP connection in the resident desk fixture.
use super::Runner;
use anyhow::{bail, ensure, Result};
use gpui_kit::{AsyncApp, EntityInputHandler as _};

const SHARE: &str = "share-yumark-app";
const ADD: &str = "yumark-app-button-add";

impl Runner {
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
