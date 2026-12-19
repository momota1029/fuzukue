//! Exercise both the built-in book and a separately running, unsaved .yu file.
use super::{Runner, Viewer};
use anyhow::{ensure, Context as _, Result};
use gpui_kit::{px, AppContext as _, AsyncApp, EntityInputHandler as _};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

const ADD: &str = "yumark-app-button-add";
const MANUSCRIPT: &str = "yumark-app-editor-manuscript";
const OUTLINE: &str = "yumark-app-editor-outline";
const PARAGRAPH: &str = "川に沿って歩くと、橋の下に白い花が咲いていた。
朝の光が水面に揺れている。";

impl Runner {
    pub(super) async fn verify_yumark_app(&self, dir: &Path, cx: &mut AsyncApp) -> Result<()> {
        self.resize_scenario(cx, 1600., 1120.).await?;
        self.focus_editor_window(cx).await?;
        self.wait_document_button(cx, "launch-book").await?;
        self.verify_bundled_book(cx).await?;
        let file = dir.join("book.yu");
        let original = fs::read_to_string(&file)?;
        self.open_editor_file(cx, "book.yu").await?;
        self.wait_document_button(cx, "toggle-yumark-app").await?;
        self.click(cx, "toggle-yumark-app")?;
        self.wait_editor(cx, "empty book and idle Inbox", |v, _| {
            v.shot_app_revision().is_some()
                && v.shot_app_error().is_none()
                && v.shot_app_text("add") == Some("章を追加")
                && v.shot_app_text("outline") == Some("")
                && v.shot_app_text("status") == Some("待機")
        })
        .await?;
        let bounds = |cx: &mut AsyncApp, id: &str| {
            self.editor_bounds(cx, id)?
                .with_context(|| format!("Missing {id}"))
        };
        let editor = bounds(cx, MANUSCRIPT)?;
        let inbox = bounds(cx, "app-inbox")?;
        let chat = bounds(cx, "app-chat-overlay")?;
        ensure!(
            !self.editor_element(cx, "document-source-editor")?
                && bounds(cx, "app-workspace-1")?.right() <= editor.left()
                && editor.right() <= inbox.left()
                && editor.size.width > px(440.)
                && editor.size.height > px(380.)
                && editor.bottom() <= chat.top()
                && !self.editor_element(cx, "share-yumark-app")?
                && bounds(cx, OUTLINE)?.left() >= inbox.left()
                && bounds(cx, OUTLINE)?.right() <= inbox.right()
                && bounds(cx, OUTLINE)?.top() > bounds(cx, ADD)?.bottom()
                && bounds(cx, ADD)?.left() >= inbox.left()
                && bounds(cx, ADD)?.right() <= inbox.right()
                && chat.right() <= inbox.left()
                && bounds(cx, "app-inbox-tabs")?.top() > editor.top(),
            "Invalid three-pane geometry"
        );
        self.capture(cx, "yumark-app-initial.png")?;

        self.click(cx, ADD)?;
        self.wait_editor(cx, "first chapter and Inbox notice", |v, _| {
            v.shot_app_error().is_none()
                && v.shot_app_text("outline") == Some("第1章")
                && v.shot_app_text("status") == Some("追加　第1章")
        })
        .await?;
        let revision = self
            .update(cx, |client, _, cx| {
                client.tabs[client.active_tab?]
                    .viewer
                    .as_ref()?
                    .read(cx)
                    .shot_app_revision()
            })?
            .context("Missing first chapter revision")?;
        self.capture(cx, "yumark-app-added.png")?;
        let (index, first_session) = self
            .update(cx, |v, _, cx| {
                let index = v.active_tab?;
                let viewer = v.tabs[index].viewer.as_ref()?;
                Some((index, viewer.read(cx).desk_app_session()?.to_owned()))
            })?
            .context("Missing file application session")?;
        let selector = format!("switch-app-{index}");
        self.click(cx, "launch-book")?;
        self.wait_bundled_workspace(cx, "book retained after opening a developer file", |v| {
            v.shot_app_text("manuscript") == Some(PARAGRAPH)
                && v.desk_app_session().is_some_and(|id| id != first_session)
        })
        .await?;
        self.click(cx, &selector)?;
        self.wait(cx, "return to file application", |v| {
            !v.book_active && v.activating.is_none()
        })
        .await?;
        self.wait_document_button(cx, "app-source").await?;
        self.wait_editor(
            cx,
            "original file VM after leaving the built-in book",
            |v, _| {
                v.desk_app_session() == Some(first_session.as_str())
                    && v.shot_app_revision() == Some(revision)
                    && v.shot_app_text("manuscript") == Some("")
                    && v.shot_app_text("outline") == Some("第1章")
            },
        )
        .await?;
        self.click(cx, "app-inbox-tab-chapters")?;
        self.wait_document_button(cx, "yumark-app-editor-chapters-list")
            .await?;
        ensure!(!self.editor_element(cx, "yumark-app-editor-status")?);
        self.hover(cx, "app-chat-handle")?;
        self.wait_document_button(cx, "app-chat-field").await?;
        smol::Timer::after(Duration::from_millis(230)).await;
        self.click(cx, "app-chat-field")?;
        self.paste_editor(cx, "第1章の構成を一緒に考えたい")?;
        self.hover(cx, MANUSCRIPT)?;
        smol::Timer::after(Duration::from_millis(230)).await;
        let draft = |cx: &mut AsyncApp| -> Result<String> {
            self.update(cx, |client, _, cx| {
                let viewer = client.tabs[client.active_tab?].viewer.as_ref()?;
                let number = viewer.read(cx).app_workspace_number()?;
                let key = (viewer.entity_id(), number);
                Some(
                    client
                        .app_chats
                        .get(&key)?
                        .input
                        .read(cx)
                        .value()
                        .to_string(),
                )
            })?
            .context("Missing composer")
        };
        ensure!(
            self.editor_element(cx, "app-chat-field")?
                && draft(cx)? == "第1章の構成を一緒に考えたい"
                && bounds(cx, "app-chat-overlay")?.top() < chat.top()
                && editor == bounds(cx, MANUSCRIPT)?
                && inbox == bounds(cx, "app-inbox")?,
            "Chat lost focus or moved the document"
        );
        self.capture(cx, "yumark-app-chat.png")?;
        self.click(cx, "add-app-workspace")?;
        self.wait_editor(cx, "independent empty workspace", |v, _| {
            v.app_workspace_number() == Some(2)
                && v.shot_app_revision() == Some(1)
                && v.shot_app_text("outline") == Some("")
                && v.desk_app_session()
                    .is_some_and(|session| session != first_session.as_str())
        })
        .await?;
        ensure!(draft(cx)?.is_empty() && self.editor_element(cx, "yumark-app-editor-status")?);
        ensure!(!self.editor_element(cx, "toggle-yumark-app")?);
        self.click(cx, "app-source")?;
        self.click(cx, "toggle-yumark-app")?;
        ensure!(
            self.editor_element(cx, "app-workspace-2")?,
            "Lost a background chat draft"
        );
        self.click(cx, "app-source")?;
        ensure!(
            !self.editor_element(cx, &format!("tab-{index}"))?,
            "Program name exposed in app view"
        );
        ensure!(bounds(cx, &selector)?.top() > bounds(cx, "app-workspace-2")?.bottom());
        let other = self
            .update(cx, |v, _, _| {
                v.tabs.iter().position(|t| {
                    t.document
                        .as_ref()
                        .is_some_and(|d| d.locator.relative_path == "introduction.md")
                })
            })?
            .context("Missing introduction")?;
        self.click(cx, &format!("tab-{other}"))?;
        self.wait(cx, "ordinary document selected", |v| {
            v.activating.is_none() && v.active_tab == Some(other)
        })
        .await?;
        ensure!(!self.editor_element(cx, ADD)?);
        self.click(cx, &selector)?;
        self.wait_document_button(cx, ADD).await?;
        self.click(cx, "app-workspace-1")?;
        self.wait_document_button(cx, "yumark-app-editor-chapters-list")
            .await?;
        self.wait_editor(cx, "original chapter and selection", |v, _| {
            v.shot_app_revision() == Some(revision)
                && v.shot_app_text("outline") == Some("第1章")
                && v.shot_app_text("chapters-list") == Some("第1章")
        })
        .await?;
        ensure!(draft(cx)? == "第1章の構成を一緒に考えたい");
        self.capture(cx, "yumark-app-workspaces.png")?;
        self.hover(cx, "app-chat-handle")?;
        smol::Timer::after(Duration::from_millis(220)).await;
        self.click(cx, "app-chat-field")?;
        self.key(cx, "ctrl-a")?;
        self.key(cx, "backspace")?;
        ensure!(draft(cx)?.is_empty());
        self.resize_scenario(cx, 620., 840.).await?;
        self.click(cx, "app-inbox-tab-tasks")?;
        self.wait_document_button(cx, "yumark-app-editor-status")
            .await?;
        ensure!(self.editor_element(cx, OUTLINE)? && !self.editor_element(cx, MANUSCRIPT)?);
        self.capture(cx, "yumark-app-compact.png")?;
        self.click(cx, "app-workspace-center")?;
        self.wait_document_button(cx, MANUSCRIPT).await?;
        ensure!(!self.editor_element(cx, ADD)? && !self.editor_element(cx, OUTLINE)?);
        self.resize_scenario(cx, 1600., 1120.).await?;
        self.click(cx, "app-source")?;
        self.wait_document_button(cx, "document-source-editor")
            .await?;
        let source = self
            .editor_bounds(cx, "document-source-editor")?
            .context("Missing source editor")?;
        let center = bounds(cx, MANUSCRIPT)?;
        ensure!(
            source.right() <= center.left() && center.right() <= bounds(cx, OUTLINE)?.left(),
            "App overlaps source editor"
        );

        self.click(cx, OUTLINE)?;
        self.key(cx, "ctrl-a")?;
        self.wait_editor(cx, "select text in the native outline editor", |v, cx| {
            v.shot_app_selection("outline", cx).as_deref() == Some("第1章")
        })
        .await?;

        let replace = |cx: &mut AsyncApp, draft: &str| -> Result<()> {
            self.click(cx, "document-source-editor")?;
            self.key(cx, "ctrl-a")?;
            self.paste_editor(cx, draft)?;
            self.key(cx, "ctrl-home")
        };
        // Changing both parts makes a partial install visible even if the
        // rejected action alone would have left the entire screen unchanged.
        let renamed = original
            .replace("\r\n", "\n")
            .replace("[章を追加]", "[新規章]");
        let broken = renamed.replace("outline::append ch.title", "outline::append 1");
        replace(cx, &broken)?;
        self.wait_editor(cx, "last good book during a type error", |v, cx| {
            v.shot_working_source(cx) == broken
                && v.desk_app_session().is_none()
                && v.shot_app_error().is_some()
                && v.shot_app_revision() == Some(revision)
                && v.shot_app_text("add") == Some("章を追加")
                && v.shot_app_text("outline") == Some("第1章")
                && v.shot_app_text("status") == Some("追加　第1章")
        })
        .await?;
        ensure!(
            self.editor_element(cx, ADD)?,
            "Lost the book on an invalid draft"
        );
        self.capture(cx, "yumark-app-error.png")?;

        // A brand new control can also call an already registered operation.
        let fixed = renamed
            .replace(
                "outline::append ch.title",
                r#"outline::append: "改訂 " + ch.title"#,
            )
            .replace("[新規章]", concat!(
                "[新規章]\n\n",
                r#"\button("undo", "undo_chapter", removal {count:count, confirm:true})[末尾を取り消す]"#
            ));
        replace(cx, &fixed)?;
        self.wait_editor(cx, "reloaded button and retained chapter", |v, cx| {
            v.shot_working_source(cx) == fixed
                && v.desk_app_session()
                    .is_some_and(|session| session != first_session.as_str())
                && v.shot_app_error().is_none()
                && v.shot_app_revision()
                    .is_some_and(|current| current > revision)
                && v.shot_app_text("add") == Some("新規章")
                && v.shot_app_text("undo") == Some("末尾を取り消す")
                && v.shot_app_selection("outline", cx).as_deref() == Some("第1章")
                && v.shot_app_text("outline") == Some("第1章")
        })
        .await?;
        self.click(cx, ADD)?;
        self.wait_editor(cx, "reloaded append action and Inbox notice", |v, cx| {
            v.shot_app_error().is_none()
                && v.shot_app_text("outline") == Some("第1章\n改訂 第2章")
                && v.shot_app_text("status") == Some("追加　改訂 第2章")
                && v.shot_app_selection("outline", cx).as_deref() == Some("第1章")
                && v.shot_working_source(cx) == fixed
        })
        .await?;
        self.capture(cx, "yumark-app-recovered.png")?;
        self.click(cx, "app-workspace-2")?;
        self.wait_editor(cx, "updated source, independent second book", |v, _| {
            v.shot_app_error().is_none()
                && v.shot_app_text("add") == Some("新規章")
                && v.shot_app_text("outline") == Some("")
                && v.shot_app_text("undo").is_some()
        })
        .await?;
        self.click(cx, ADD)?;
        self.wait_editor(cx, "new handler in second book", |v, _| {
            v.shot_app_text("outline") == Some("改訂 第1章")
        })
        .await?;
        self.click(cx, "app-workspace-1")?;
        self.wait_editor(cx, "first book unaffected", |v, _| {
            v.shot_app_text("outline") == Some("第1章\n改訂 第2章")
        })
        .await?;
        self.click(cx, "close-app-workspace-2")?;
        ensure!(!self.editor_element(cx, "app-workspace-2")?);
        let undo = "yumark-app-button-undo";
        self.click(cx, undo)?;
        self.wait_editor(cx, "new button removes the last chapter", |v, _| {
            v.shot_app_error().is_none()
                && v.shot_app_text("outline") == Some("第1章")
                && v.shot_app_text("status") == Some("取り消し　改訂 第2章")
        })
        .await?;
        self.capture(cx, "yumark-app-undo.png")?;
        self.click(cx, undo)?;
        self.wait_editor(cx, "empty outline", |v, _| {
            v.shot_app_text("outline") == Some("")
        })
        .await?;
        self.click(cx, undo)?;
        self.wait_editor(
            cx,
            "rejected action leaves the last valid screen",
            |v, _| {
                v.shot_app_error()
                    .is_some_and(|e| e.contains("取り消せる章がない"))
                    && v.shot_app_text("outline") == Some("")
                    && v.shot_app_text("status") == Some("取り消し　第1章")
            },
        )
        .await?;
        self.click(cx, ADD)?;
        self.wait_editor(cx, "can still add after an action error", |v, _| {
            v.shot_app_error().is_none() && v.shot_app_text("outline") == Some("改訂 第1章")
        })
        .await?;
        let rejecting = fixed.replace(
            "my edit_outline(req: replacement) = outline::replace req.text",
            r#"my edit_outline(req: replacement) =
    if req.text == "保留": builtin::abort "章題を再確認"
    else: outline::replace req.text"#,
        );
        let current = |cx: &mut AsyncApp| -> Result<u64> {
            self.update(cx, |client, _, cx| {
                client.tabs[client.active_tab?]
                    .viewer
                    .as_ref()?
                    .read(cx)
                    .shot_app_revision()
            })?
            .context("Missing app revision")
        };
        let before = current(cx)?;
        replace(cx, &rejecting)?;
        self.wait_editor(cx, "new input validation", |v, cx| {
            v.shot_app_revision() == Some(before + 1) && v.shot_working_source(cx) == rejecting
        })
        .await?;
        self.click(cx, OUTLINE)?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, "序章\n")?;
        let outline = self
            .update(cx, |client, _, cx| {
                client.tabs[client.active_tab?]
                    .viewer
                    .as_ref()?
                    .read(cx)
                    .shot_app_editor("outline")
            })?
            .context("Missing outline")?;
        cx.update_window(self.handle, |_, window, cx| {
            outline.update(cx, |e, cx| {
                e.replace_and_mark_text_in_range(None, "ほんぶん", Some(4..4), window, cx)
            });
        })?;
        smol::Timer::after(Duration::from_millis(380)).await;
        ensure!(current(cx)? == before + 1, "Sent an incomplete IME edit");
        cx.update_window(self.handle, |_, window, cx| {
            outline.update(cx, |e, cx| {
                e.replace_text_in_range(None, "本文", window, cx)
            });
        })?;
        self.wait_editor(cx, "one commit for the complete outline", |v, cx| {
            v.shot_app_revision() == Some(before + 2)
                && v.shot_app_text("outline") == Some("序章\n本文")
                && v.shot_app_text("status") == Some("目次を編集")
                && v.shot_working_source(cx) == rejecting
        })
        .await?;
        self.capture(cx, "yumark-app-edited.png")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, "保留")?;
        self.wait_editor(cx, "invalid input stays local", |v, cx| {
            v.shot_app_error()
                .is_some_and(|e| e.contains("章題を再確認"))
                && v.shot_app_revision() == Some(before + 2)
                && outline.read(cx).value().as_ref() == "保留"
                && v.shot_app_text("outline") == Some("序章\n本文")
        })
        .await?;
        self.capture(cx, "yumark-app-draft.png")?;
        self.click(cx, "toggle-yumark-preview")?;
        ensure!(
            self.editor_element(cx, "discard-yumark-app-edit")?,
            "Lost rejected local edit"
        );
        self.click(cx, "discard-yumark-app-edit")?;
        self.wait_editor(cx, "discard restores the accepted input", |v, cx| {
            v.shot_app_error().is_none()
                && v.shot_app_revision() == Some(before + 2)
                && outline.read(cx).value().as_ref() == "序章\n本文"
        })
        .await?;
        replace(cx, &fixed)?;
        self.wait_editor(cx, "return to original handler", |v, cx| {
            v.shot_app_revision() == Some(before + 3) && v.shot_working_source(cx) == fixed
        })
        .await?;
        self.click(cx, "toggle-yumark-app")?;
        self.wait_editor(cx, "app closed", |v, _| v.shot_app_revision().is_none())
            .await?;
        self.click(cx, "toggle-yumark-app")?;
        self.wait_editor(
            cx,
            "reopened app uses the unsaved source with fresh state",
            |v, cx| {
                v.shot_app_revision() == Some(1)
                    && v.shot_app_text("outline") == Some("")
                    && v.shot_app_text("undo") == Some("末尾を取り消す")
                    && v.shot_working_source(cx) == fixed
            },
        )
        .await?;
        ensure!(
            fs::read_to_string(file)? == original,
            "Live reload saved the draft"
        );
        Ok(())
    }

    // A bundled app has its own Viewer. active_tab still describes the last
    // server-backed document and must not satisfy these assertions.
    async fn wait_bundled_workspace(
        &self,
        cx: &mut AsyncApp,
        description: &str,
        ready: impl Fn(&Viewer) -> bool,
    ) -> Result<()> {
        let started = Instant::now();
        loop {
            if self.update(cx, |v, _, cx| {
                v.book_active && v.book.as_ref().is_some_and(|book| ready(book.read(cx)))
            })? {
                return Ok(());
            }
            ensure!(
                started.elapsed() < Duration::from_secs(12),
                "Waiting for {description}"
            );
            smol::Timer::after(Duration::from_millis(15)).await;
        }
    }

    async fn verify_bundled_book(&self, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "launch-book")?;
        self.wait_bundled_workspace(cx, "empty built-in book", |v| {
            v.shot_app_text("manuscript") == Some("")
                && v.shot_app_text("outline") == Some("")
                && v.desk_app_session().is_some()
        })
        .await?;
        for id in [
            "app-source",
            "document-source-editor",
            "toggle-yumark-app",
            "share-yumark-app",
        ] {
            ensure!(!self.editor_element(cx, id)?, "Built-in book exposed {id}");
        }
        let bounds = |cx: &mut AsyncApp, id: &str| {
            self.editor_bounds(cx, id)?
                .with_context(|| format!("Missing {id}"))
        };
        let editor = bounds(cx, MANUSCRIPT)?;
        let inbox = bounds(cx, "app-inbox")?;
        ensure!(
            editor.size.width > px(440.)
                && editor.size.height > px(380.)
                && editor.right() <= inbox.left()
                && bounds(cx, ADD)?.left() >= inbox.left()
                && bounds(cx, OUTLINE)?.left() >= inbox.left()
                && bounds(cx, "app-chat-overlay")?.top() >= editor.bottom(),
            "Built-in manuscript missing writing space"
        );
        self.click(cx, MANUSCRIPT)?;
        self.paste_editor(cx, PARAGRAPH)?;
        self.wait_bundled_workspace(cx, "native manuscript edit accepted", |v| {
            v.shot_app_text("manuscript") == Some(PARAGRAPH)
                && v.shot_app_text("status") == Some("原稿を編集")
        })
        .await?;
        self.click(cx, ADD)?;
        self.wait_bundled_workspace(cx, "chapter and manuscript in the same book", |v| {
            v.shot_app_text("outline") == Some("第1章")
                && v.shot_app_text("manuscript") == Some(PARAGRAPH)
                && v.shot_app_error().is_none()
        })
        .await?;
        ensure!(
            editor == bounds(cx, MANUSCRIPT)?,
            "Manuscript shifted after entering text"
        );
        self.capture(cx, "yumark-app-book.png")?;
        self.hover(cx, "app-chat-handle")?;
        self.wait_visible(cx, "app-chat-field").await?;
        smol::Timer::after(Duration::from_millis(240)).await;
        self.capture(cx, "yumark-app-book-chat.png")?;
        self.hover(cx, MANUSCRIPT)?;
        self.click(cx, "add-app-workspace")?;
        self.wait_bundled_workspace(cx, "fresh second book", |v| {
            v.app_workspace_number() == Some(2)
                && v.shot_app_text("manuscript") == Some("")
                && v.shot_app_text("outline") == Some("")
        })
        .await?;
        self.click(cx, "close-app-workspace-1")?;
        self.wait_visible(cx, "keep-editing").await?;
        self.click(cx, "keep-editing")?;
        self.click(cx, "app-workspace-1")?;
        self.wait_bundled_workspace(cx, "first manuscript retained", |v| {
            v.app_workspace_number() == Some(1)
                && v.shot_app_text("manuscript") == Some(PARAGRAPH)
                && v.shot_app_text("outline") == Some("第1章")
        })
        .await?;
        Ok(())
    }
}
