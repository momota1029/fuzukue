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
            "sidebar" => self.verify_chat_sidebar(address, cx).await,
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

    async fn verify_chat_sidebar(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<()> {
        self.resize_scenario(cx, 1440., 900.).await?;
        self.key(cx, "ctrl-shift-h")?;
        self.wait_visible(cx, "desk-heading").await?;
        self.check_lounge_tabs(cx, 0).await?;
        let ja = self.update(cx, |v, _, _| v.locale.tag() == "ja")?;
        let title = if ja {
            "観測地点別の気温と開花日の関係を調べる"
        } else {
            "Review the observations by site and date"
        };
        for (index, title) in ["Field notes", title].into_iter().enumerate() {
            self.update(cx, |v, window, cx| v.load_threads(Some(title.into()), window, cx))?;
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
        self.verify_sidebar_resize(cx).await?;
        self.verify_lounge_navigation(address, cx).await
    }

    pub(super) async fn check_lounge_tabs(&self, cx: &mut AsyncApp, count: usize) -> Result<()> {
        ensure!(self.update(cx, |v, _, _| v.research.active && v.work_tab_count() == count)?);
        for id in ["research-sidebar-row", "research-tab", "research-close"] {
            self.assert_visible(cx, id, false)?;
        }
        self.key(cx, "ctrl-shift-o")?;
        self.wait_visible(cx, "workspace-query").await?;
        if count > 0 {
            self.assert_visible(cx, &format!("workspace-result-{}", count - 1), true)?;
        }
        self.assert_visible(cx, &format!("workspace-result-{count}"), false)?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "workspace-switcher", false)
    }

    async fn verify_lounge_navigation(&self, address: SocketAddr, cx: &mut AsyncApp) -> Result<()> {
        const DRAFT: &str = "Compare the two sites";
        const FILE: &str = "開花記録と気象データの比較方法.md";
        const FOLDER: &str = "Field notes and supporting observations";
        let root = std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        std::fs::write(root.join(FILE), "# Field notes\n")?;
        std::fs::create_dir(root.join(FOLDER))?;
        self.resize_scenario(cx, 1280., 900.).await?;
        self.update(cx, |_, w, cx| select(Appearance::Light, w, cx))?;
        let (chat, input) = self.update(cx, |v, w, cx| {
            let chat = v.selected.clone().unwrap();
            let input = v.drafts[&chat].input.clone();
            input.update(cx, |i, cx| i.set_value(DRAFT, w, cx));
            (chat, input)
        })?;
        super::restart::new_memo(address, "sidebar-memo", "観測ノート · 次の調査で確かめること").await?;
        self.pick_file(cx, FILE).await?;
        self.wait(cx, "mixed editor tabs", |v| {
            v.tabs_available()
                && v.tabs.len() == 4
                && v.tabs[2].memo.is_some()
                && v.tabs[3].document.is_some()
        })
        .await?;
        self.update(cx, |v, w, cx| v.open_files(crate::files_tab::Pane::Main, w, cx))?;
        self.wait_visible(cx, "files-main-root-0").await?;
        self.click(cx, "files-main-root-0")?;
        let folder = format!("files-main-row-{FOLDER}");
        self.wait_visible(cx, &folder).await?;
        self.click(cx, &folder)?;
        let id = self.update(cx, |v, _, _| v.files_panes.active.unwrap())?;
        self.click(cx, "tab-1")?;
        self.wait(cx, "return to chat", |v| {
            v.selected.as_ref() == Some(&chat) && v.transcript.is_some() && v.tabs_available()
        })
        .await?;
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 900.).await?;
            if width < 700. {
                self.key(cx, "ctrl-b")?;
            }
            self.assert_visible(cx, "tab-mark-1", true)?;
            self.update(cx, |v, w, _| -> Result<()> {
                ensure!(v.work_tab_count() == 5);
                let bounds = |key: &str| {
                    w.shot_element_bounds(key)
                        .with_context(|| format!("Missing {key}"))
                };
                for key in (0..4).map(|i| i.to_string()).chain([format!("files-{id}")]) {
                    let icon = bounds(&format!("tab-icon-{key}"))?;
                    let title = bounds(&format!("tab-title-{key}"))?;
                    let end = if key.starts_with("files-") {
                        bounds(&format!("files-sidebar-close-{id}"))?
                    } else {
                        bounds(&format!("tab-menu-{key}"))?
                    };
                    ensure!(icon.size.width >= crate::sizes::ICON_SIZE);
                    ensure!(icon.right() <= title.left() && title.right() <= end.left());
                    ensure!(f32::from(icon.center().y - title.center().y).abs() <= 1.);
                    ensure!(title.size.width > px(0.) && end.size.width >= TOUCH_TARGET);
                }
                Ok(())
            })??;
            self.capture(cx, &format!("sidebar-mixed{suffix}.png"))?;
            if width < 700. {
                self.assert_visible(cx, "sidebar-backdrop", true)?;
                self.key(cx, "escape")?;
                self.assert_visible(cx, "open-tabs", false)?;
                self.key(cx, "ctrl-b")?;
                self.tap(cx, "sidebar-backdrop")?;
                self.assert_visible(cx, "open-tabs", false)?;
                self.key(cx, "ctrl-b")?;
                self.tap(cx, "tab-1")?;
                self.assert_visible(cx, "open-tabs", false)?;
                self.key(cx, "ctrl-b")?;
            }
            self.click(cx, "workspace-home")?;
            self.assert_visible(cx, "sidebar-backdrop", false)?;
            self.wait_visible(cx, "desk-heading").await?;
            self.check_lounge_tabs(cx, 5).await?;
            self.capture(cx, &format!("sidebar-lounge{suffix}.png"))?;
            self.key(cx, "ctrl-tab")?;
            self.wait(cx, "chat draft after Lounge", |v| {
                v.selected.as_ref() == Some(&chat) && v.transcript.is_some() && v.tabs_available()
            })
            .await?;
            ensure!(self.update(cx, |_, w, cx| input.read(cx).value() == DRAFT
                && input.read(cx).focus_handle(cx).is_focused(w))?);
        }
        self.resize_scenario(cx, 1280., 900.).await?;
        if !self.update(cx, |v, _, _| v.sidebar.visible())? {
            self.key(cx, "ctrl-b")?;
        }
        self.key(cx, "ctrl-shift-h")?;
        self.click(cx, &format!("files-sidebar-close-{id}"))?;
        for index in (0..4).rev() {
            self.click(cx, &format!("close-tab-{index}"))?;
            self.wait(cx, "closed behind Lounge", |v| {
                v.tabs_available() && v.tabs.len() == index && v.research.active
            })
            .await?;
        }
        self.check_lounge_tabs(cx, 0).await?;
        ensure!(self.update(cx, |v, _, _| v.previous_place().is_none())?);
        self.key(cx, "ctrl-shift-t")?;
        self.wait(cx, "restore last closed chat", |v| {
            v.tabs_available() && v.work_tab_count() == 1 && v.selected.is_some() && !v.research.active
        })
        .await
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
