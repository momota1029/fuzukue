use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

use anyhow::{bail, ensure, Context as _, Result};
use gpui_kit::{px, size, AppContext as _, AsyncApp, Focusable as _};

use super::{posted_messages, Runner};
use crate::appearance::{select, Appearance};
use crate::sizes::TOUCH_TARGET;

pub(super) async fn resize_window(
    handle: gpui_kit::AnyWindowHandle, cx: &mut AsyncApp, width: f32, height: f32,
) -> Result<()> {
    let target = size(px(width), px(height));
    cx.update_window(handle, |_, window, _| window.resize(target))?;
    let start = Instant::now();
    while cx.update_window(handle, |_, window, _| window.viewport_size())? != target {
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "Waiting for {target:?}"
        );
        smol::Timer::after(Duration::from_millis(20)).await;
    }
    Ok(())
}

impl Runner {
    pub(super) async fn verify_scenario(
        &self,
        suite: &str,
        address: SocketAddr,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait(cx, "initial tabs", |v| {
            !v.fetching && !v.tab_busy && v.list_error.is_none()
        })
        .await?;
        match suite {
            "chat" => self.verify_chat(address, cx).await,
            "tree" => {
                self.resize_scenario(cx, 1280., 960.).await?;
                self.verify_file_tree(cx, true).await
            }
            "sidebar" => self.verify_chat_sidebar(cx).await,
            _ => bail!("Unknown client scenario: {suite}"),
        }
    }

    pub(super) async fn resize_scenario(
        &self,
        cx: &mut AsyncApp,
        width: f32,
        height: f32,
    ) -> Result<()> {
        resize_window(self.handle, cx, width, height).await
    }

    async fn verify_chat(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<()> {
        const REQUEST: &str = "定理**A**と第2章の証明を比較。 [approval] Save the notes?";
        const DRAFT: &str = "**Next step**\n記号$x$とコード`値A1件`を確認。";
        self.resize_scenario(cx, 1360., 860.).await?;
        self.click(cx, "title-add")?;
        self.click(cx, "new-thread")?;
        self.wait(cx, "new conversation", |v| {
            v.transcript.is_some() && !v.tab_busy
        })
        .await?;
        let id = self
            .update(cx, |v, window, cx| {
                select(Appearance::Light, window, cx);
                v.selected.clone()
            })?
            .context("Missing conversation")?;
        self.capture(cx, "composer-empty-light.png")?;
        self.click(cx, "send")?;
        ensure!(posted_messages(address, &id).await?.is_empty());
        let draft = |cx: &mut AsyncApp, text| {
            self.update(cx, |v, window, cx| {
                let input = &v.drafts[&id].input;
                input.update(cx, |input, cx| input.set_value(text, window, cx));
                input.read(cx).focus_handle(cx).focus(window, cx);
            })
        };
        draft(cx, REQUEST)?;
        self.capture_composer_button(cx, "composer-send-wide.png")?;
        self.resize_scenario(cx, 420., 860.).await?;
        self.capture_composer_button(cx, "composer-send-narrow.png")?;
        self.resize_scenario(cx, 1360., 860.).await?;
        self.click(cx, "send")?;
        self.wait_visible(cx, "decline").await?;
        ensure!(posted_messages(address, &id).await? == [REQUEST]);
        draft(cx, DRAFT)?;
        // This fixture does not offer follow-ups. Clicking a populated
        // composer during approval must leave the active turn alone.
        self.click(cx, "send")?;
        self.capture(cx, "chat-light.png")?;
        self.update(cx, |_, window, cx| select(Appearance::Dark, window, cx))?;
        self.capture(cx, "chat-dark.png")?;
        self.click(cx, "decline")?;
        self.wait(cx, "declined approval", |v| {
            v.transcript.as_ref().is_some_and(|t| {
                !t.active && t.pending.is_none() && t.lines.iter().any(|line| line.text == "denied")
            })
        })
        .await?;
        ensure!(self.update(cx, |v, _, cx| v.drafts[&id].input.read(cx).value() == DRAFT)?);
        self.capture(cx, "chat-approval-resolved.png")?;

        draft(cx, "A question to answer. [question]")?;
        self.key(cx, "ctrl-enter")?;
        self.wait(cx, "question ready to answer", |v| {
            v.transcript.as_ref().is_some_and(|t| t.active && t.pending.is_some())
                && v.drafts[&id].post.is_none()
        }).await?;
        draft(cx, "Yes")?;
        self.click(cx, "send")?;
        self.wait(cx, "question answered", |v| {
            !v.drafts[&id].action_pending && v.transcript.as_ref().is_some_and(|t| {
                !t.active && t.lines.iter().any(|line| line.text == "Yes")
            })
        }).await?;

        draft(cx, "A turn to stop. [question]")?;
        self.key(cx, "ctrl-enter")?;
        self.wait(cx, "active turn with an empty composer", |v| {
            v.transcript.as_ref().is_some_and(|t| t.active && t.pending.is_some())
                && v.drafts[&id].post.is_none()
        }).await?;
        self.capture_composer_button(cx, "composer-stop-wide.png")?;
        self.resize_scenario(cx, 420., 860.).await?;
        self.capture_composer_button(cx, "composer-stop-narrow.png")?;
        self.key(cx, "ctrl-enter")?;
        draft(cx, "An unsent answer")?;
        cx.update_window(self.handle, |_, window, cx| {
            use gpui_kit::{MouseDownEvent, MouseUpEvent, PlatformInput};

            window.draw(cx).clear(cx);
            let position = window.shot_element_bounds("send").context("Missing composer button")?.center();
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                position, click_count: 1, ..Default::default()
            }), cx);
            self.view.update(cx, |v, cx| {
                v.drafts[&id].input.update(cx, |input, cx| input.set_value("", window, cx));
            });
            window.draw(cx).clear(cx);
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                position, click_count: 1, ..Default::default()
            }), cx);
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
                position, click_count: 2, ..Default::default()
            }), cx);
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
                position, click_count: 2, ..Default::default()
            }), cx);
            Ok::<_, anyhow::Error>(())
        })??;
        ensure!(!self.update(cx, |v, _, _| v.drafts[&id].action_pending)?);
        self.click(cx, "send")?;
        self.wait(cx, "cancelled turn", |v| {
            v.transcript.as_ref().is_some_and(|t| {
                !t.active && t.lines.iter().any(|line| line.text == "Cancelled")
            })
        }).await
    }

    fn capture_composer_button(&self, cx: &mut AsyncApp, file: &str) -> Result<()> {
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = window.shot_element_bounds("send").context("Missing composer button")?;
            ensure!(
                bounds.size == size(TOUCH_TARGET, TOUCH_TARGET),
                "Expected a square composer touch target in {file}, got {:?}",
                bounds.size
            );
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, file)
    }

    async fn verify_chat_sidebar(&self, cx: &mut AsyncApp) -> Result<()> {
        self.resize_scenario(cx, 1440., 900.).await?;
        for (index, title) in ["Field notes", "Review the observations"]
            .into_iter()
            .enumerate()
        {
            self.update(cx, |v, window, cx| {
                v.load_threads(Some(title.into()), window, cx)
            })?;
            self.wait(cx, title, |v| {
                v.active_tab == Some(index) && v.transcript.is_some() && !v.tab_busy
            })
            .await?;
        }
        self.update(cx, |_, window, cx| select(Appearance::Light, window, cx))?;
        self.click(cx, "tab-menu-1")?;
        self.wait_visible(cx, "tab-menu-pin").await?;
        self.capture(cx, "sidebar-thread-menu-light.png")?;
        self.click(cx, "tab-menu-pin")?;
        self.wait(cx, "pinned tab", |v| !v.tab_busy && v.tabs[1].pinned)
            .await?;
        self.hover(cx, "tab-0")?;
        self.assert_visible(cx, "unpin-tab-1", true)?;
        self.capture(cx, "sidebar-light.png")?;
        self.update(cx, |_, window, cx| select(Appearance::Dark, window, cx))?;
        self.capture(cx, "sidebar-dark.png")?;
        self.click(cx, "unpin-tab-1")?;
        self.wait(cx, "unpinned tab", |v| !v.tab_busy && !v.tabs[1].pinned)
            .await?;
        // The grip checks require the reply to reach the edge of the chat pane.
        self.resize_scenario(cx, 980., 690.).await?;
        self.verify_sidebar_resize(cx).await
    }

    pub(super) async fn verify_file_tree(
        &self,
        cx: &mut AsyncApp,
        compare_widths: bool,
    ) -> Result<()> {
        self.click(cx, "title-main-menu")?;
        self.click(cx, "menu-file")?;
        self.click(cx, "open-path")?;
        self.wait_visible(cx, "document-toryo:fixture-toryo")
            .await?;
        self.click(cx, "document-toryo:fixture-toryo")?;
        let directory = std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?;
        self.click(cx, "environment-path")?;
        self.update(cx, |_, _, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(directory.clone()))
        })?;
        self.key(cx, "ctrl-v")?;
        self.click(cx, "open-environment-path")?;
        self.wait_visible(cx, &format!("document-entry:{directory}/AGENTS.md"))
            .await?;
        let hidden = format!("document-entry:{directory}/.gitignore");
        self.assert_visible(cx, &hidden, false)?;
        self.click(cx, "document-tree-options")?;
        self.click(cx, "document-tree-show-hidden")?;
        self.assert_visible(cx, &hidden, true)?;
        self.click(cx, "document-tree-options")?;
        self.click(cx, "document-tree-show-hidden")?;
        self.assert_visible(cx, &hidden, false)?;
        let notes = format!("{directory}/notes");
        let chapter = format!("{notes}/chapter2");
        let file = format!("{chapter}/field-notes.md");
        self.tap(cx, &format!("document-expand:{notes}"))?;
        self.wait_visible(cx, &format!("document-expand:{chapter}"))
            .await?;
        self.click(cx, &format!("document-expand:{chapter}"))?;
        self.wait_visible(cx, &format!("document-entry:{file}"))
            .await?;
        self.click(cx, &format!("document-expand:{notes}"))?;
        self.assert_visible(cx, &format!("document-entry:{file}"), false)?;
        self.click(cx, &format!("document-expand:{notes}"))?;
        self.wait_visible(cx, &format!("document-entry:{file}"))
            .await?;
        if compare_widths {
            self.capture(cx, "file-browser-tree-wide.png")?;
            self.resize_scenario(cx, 640., 960.).await?;
            self.wait_visible(cx, &format!("document-entry:{file}"))
                .await?;
            self.capture(cx, "file-browser-tree-narrow.png")?;
            self.resize_scenario(cx, 1280., 960.).await?;
        }
        self.click(cx, &format!("document-entry-menu:{file}"))?;
        self.wait_visible(cx, "document-menu-open").await?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let bounds = |id: &str| {
                window
                    .shot_element_bounds(id)
                    .with_context(|| format!("Missing {id}"))
            };
            ensure!(
                bounds(&format!("document-entry:{chapter}"))?.top()
                    < bounds(&format!("document-entry:{notes}/chapter10"))?.top()
            );
            for id in [
                format!("document-expand:{chapter}"),
                format!("document-entry:{file}"),
                format!("document-entry-menu:{file}"),
                "document-menu-reveal".into(),
                "document-menu-pin".into(),
            ] {
                let size = bounds(&id)?.size;
                ensure!(
                    size.height >= crate::sizes::TOUCH_TARGET
                        && size.width >= crate::sizes::TOUCH_TARGET
                );
            }
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "dogfood-environment-file-browser.png")?;
        self.click(cx, "document-menu-copy-relative-path")?;
        ensure!(
            self.update(cx, |_, _, cx| cx
                .read_from_clipboard()
                .and_then(|item| item.text()))?
                .as_deref()
                == Some("notes/chapter2/field-notes.md")
        );
        self.click(cx, &format!("document-entry-menu:{file}"))?;
        self.click(cx, "document-menu-reveal")?;
        let start = Instant::now();
        while self
            .assert_visible(cx, &format!("document-expand:{notes}"), false)
            .is_err()
        {
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "Reveal did not open the containing folder"
            );
            smol::Timer::after(Duration::from_millis(20)).await;
        }
        self.wait_visible(cx, &format!("document-entry:{file}"))
            .await?;
        if compare_widths {
            self.tap(cx, "document-folder-up")?;
            let menu = format!("document-entry-menu:{chapter}");
            self.wait_visible(cx, &menu).await?;
            self.tap(cx, &menu)?;
            self.wait_visible(cx, "document-menu-new-tab").await?;
            self.tap(cx, "document-menu-new-tab")?;
            self.wait_visible(cx, "files-main-row-field-notes.md").await?;
            ensure!(self.update(cx, |v, _, cx| v.files_panes.main()
                .is_some_and(|tab| tab.read(cx).sidebar_title() == "chapter2"))?);
            self.click(cx, "files-main-close")?;
        } else {
            self.key(cx, "escape")?;
        }
        Ok(())
    }
}
