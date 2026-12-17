use super::*;
use crate::{
    shot::{posted_messages, seed},
    wire,
};
use fuzukue_server_protocol::{Request, Response};

const INLINE: &str = r"\(a+b\)";
const DISPLAY: &str = r"\[c^2=a^2+b^2\]";
const MIXED: &str = "\\(a+b\\) を使う。\n\n次に、直角三角形の辺の長さを比べる。\n\\[c^2=a^2+b^2\\]";

impl Runner {
    pub(super) async fn verify_manuscript_comments(
        &self,
        dir: &Path,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let name = "comments.tex";
        let original = format!(
            "\\documentclass{{article}}\n\\begin{{document}}\n\\section{{長さの比較}}\nまず {MIXED}\n\n最後に単位を確認する。\n\\end{{document}}\n"
        );
        fs::write(dir.join(name), &original)?;
        self.resize_scenario(cx, 1200., 860.).await?;
        self.focus_editor_window(cx).await?;
        let address = self.update(cx, |v, _, _| v.address)?;
        let busy = seed(address, "Geometry", "[question] first").await?;
        let other = seed(address, "Other paper", "Unrelated").await?;
        self.open_editor_file(cx, name).await?;
        self.wait(cx, "comments tab", |v| {
            v.active_tab == Some(1) && !v.tab_busy
        })
        .await?;
        let inline = self.wait_tex_fragment(cx, INLINE).await?;
        let display = self.wait_tex_fragment(cx, DISPLAY).await?;
        let start = point(inline.left() + inline.size.width * 0.2, inline.center().y);
        let end = point(
            display.right() - display.size.width * 0.2,
            display.center().y,
        );
        for event in [
            PlatformInput::MouseDown(MouseDownEvent {
                position: end,
                click_count: 1,
                ..Default::default()
            }),
            PlatformInput::MouseMove(MouseMoveEvent {
                position: start,
                pressed_button: Some(MouseButton::Left),
                ..Default::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position: start,
                click_count: 1,
                ..Default::default()
            }),
        ] {
            cx.update_window(self.handle, |_, window, cx| {
                window.dispatch_event(event, cx);
                window.draw(cx).clear(cx);
            })?;
        }
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.capture(cx, "comment-selection.png")?;
        self.key(cx, "ctrl-c")?;
        ensure!(
            self.update(cx, |_, _, cx| cx
                .read_from_clipboard()
                .and_then(|item| item.text()))?
                .as_deref()
                == Some(MIXED),
            "Mixed TeX clipboard differs"
        );
        self.click(cx, "manuscript-comment")?;
        if !self.editor_element(cx, "comment-input")? {
            self.capture(cx, "comment-input-error.png")?;
            anyhow::bail!("Comment click lost selection or draft editor");
        }
        self.paste_editor(cx, "Discard this note")?;
        self.click(cx, "comment-cancel")?;
        ensure!(!self.editor_element(cx, "comment-input")?);
        self.wait_editor(cx, "cancel retained selection", |v, cx| {
            v.shot_tex_state(cx) == Some((None, MIXED))
        })
        .await?;
        self.click(cx, "manuscript-comment")?;
        self.paste_editor(cx, "辺の長さの定義を補いたい。")?;
        self.capture(cx, "comment-draft.png")?;
        self.click(cx, "comment-save")?;
        self.wait_document_button(cx, "comment-choose").await?;
        self.click(cx, "comment-choose")?;
        self.wait_document_button(cx, "comment-target-0").await?;
        self.click(cx, "comment-stop-choosing")?;
        ensure!(!self.editor_element(cx, "comment-send-0")?);
        self.click(cx, "comment-choose")?;
        self.wait_document_button(cx, "comment-target-0").await?;
        self.click(cx, "comment-target-0")?;
        self.click(cx, "comment-edit-0")?;
        self.key(cx, "ctrl-a")?;
        self.paste_editor(cx, "図を加えて説明したい。")?;
        self.click(cx, "comment-save")?;
        self.click(cx, "comment-jump-0")?;
        self.key(cx, "left")?;
        self.key(cx, "shift-right")?;
        self.wait_editor(cx, "inline math selected", |v, cx| {
            v.shot_tex_state(cx) == Some((None, INLINE))
        })
        .await?;
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.click(cx, "manuscript-comment")?;
        self.paste_editor(cx, "符号を確認する。")?;
        self.click(cx, "comment-save")?;
        self.capture(cx, "comment-review.png")?;
        ensure!(
            self.editor_element(cx, "comment-edit-1")?,
            "Second note not visible"
        );
        self.capture_narrow_editor(cx, "comment-narrow.png").await?;
        self.click(cx, "comment-jump-0")?;
        self.key(cx, "ctrl-home")?;
        self.paste_editor(cx, "Draft ")?;
        self.wait_document_button(cx, "comment-reattach-0").await?;
        self.capture(cx, "comment-stale.png")?;
        ensure!(self.update(cx, |v, _, cx| {
            v.tabs[1]
                .viewer
                .as_ref()
                .unwrap()
                .read(cx)
                .has_unsaved_changes(cx)
        })?);
        self.click(cx, "comment-jump-0")?;
        self.wait_editor(cx, "moved quote selected", |v, cx| {
            v.shot_tex_state(cx) == Some((None, MIXED))
        })
        .await?;
        self.click(cx, "comment-reattach-0")?;
        ensure!(!self.editor_element(cx, "comment-reattach-0")?);
        self.click(cx, "comment-close")?;
        let expected = original.replace("長さの比較", "Draft 長さの比較");
        let actual = self.update(cx, |v, _, cx| {
            v.tabs[1]
                .viewer
                .as_ref()
                .unwrap()
                .read(cx)
                .shot_working_source(cx)
        })?;
        ensure!(actual == expected, "Unexpected heading source: {actual:?}");
        self.save_and_reopen(dir, name, &original, &expected, cx)
            .await?;
        self.click(cx, "manuscript-comments")?;
        self.wait_document_button(cx, "comment-send-0").await?;
        ensure!(
            self.editor_element(cx, "comment-reattach-1")?
                && !self.editor_element(cx, "comment-reattach-0")?
        );
        ensure!(
            posted_messages(address, &busy).await?.len() == 1,
            "Saving a draft posted a message"
        );
        self.click(cx, "comment-send-0")?;
        self.wait(cx, "busy rejection", |v| {
            v.manuscript_comments
                .values()
                .any(|s| s.shot_notice() == Some("editor-comment-failed"))
        })
        .await?;
        ensure!(self.editor_element(cx, "comment-edit-1")?);
        ensure!(matches!(
            wire::command(
                address,
                &Request::Cancel {
                    thread_id: busy.clone()
                }
            )
            .await?,
            Response::Accepted { .. }
        ));
        self.click(cx, "comment-send-0")?;
        self.wait(cx, "accepted comments", |v| {
            v.manuscript_comments
                .values()
                .any(|s| s.shot_notice() == Some("editor-comment-sent"))
        })
        .await?;
        let messages = posted_messages(address, &busy).await?;
        ensure!(
            messages.len() == 2
                && messages[1].contains(MIXED)
                && messages[1].contains("図を加えて説明したい。")
                && messages[1].contains("符号を確認する。")
                && !messages[1].contains("Discard this note"),
            "Batch did not match reviewed notes"
        );
        ensure!(posted_messages(address, &other).await? == ["Unrelated"]);
        ensure!(
            !self.editor_element(cx, "comment-edit-0")?
                && fs::read_to_string(dir.join(name))? == expected
        );
        self.click(cx, "comment-close")?;
        // Opening a previously unbound file from a chat carries the exact
        // conversation through the asynchronous tab update, even with a draft.
        self.update(cx, |v, window, cx| {
            v.open_conversation(other.clone(), window, cx)
        })?;
        self.wait(cx, "origin chat", |v| {
            v.selected.as_ref() == Some(&other) && !v.tab_busy
        })
        .await?;
        self.update(cx, |v, window, cx| {
            v.drafts[&other]
                .input
                .update(cx, |input, cx| input.set_value("Keep my draft", window, cx));
            let id = v.tabs[1].document.as_ref().unwrap().id.clone();
            v.open_chat_document(id, window, cx);
        })?;
        self.wait(cx, "opened from conversation", |v| {
            !v.tab_busy && v.active_tab == Some(1)
        })
        .await?;
        self.key(cx, "ctrl-home")?;
        for _ in 0..5 {
            self.key(cx, "shift-right")?;
        }
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.click(cx, "manuscript-comment")?;
        self.paste_editor(cx, "Prose only")?;
        self.click(cx, "comment-save")?;
        self.wait_document_button(cx, "comment-send-0").await?;
        self.click(cx, "comment-delete-0")?;
        ensure!(!self.editor_element(cx, "comment-send-0")?);
        self.click(cx, "comment-close")?;
        self.wait_document_button(cx, "manuscript-comment").await?;
        self.click(cx, "manuscript-comment")?;
        self.paste_editor(cx, "Prose only")?;
        self.click(cx, "comment-save")?;
        self.click(cx, "comment-jump-0")?;
        self.paste_editor(cx, "Updated")?;
        self.wait_document_button(cx, "comment-missing-0").await?;
        self.capture(cx, "comment-missing.png")?;
        self.click(cx, "comment-send-0")?;
        self.wait(cx, "chat origin receipt", |v| {
            v.manuscript_comments
                .values()
                .any(|s| s.shot_notice() == Some("editor-comment-sent"))
        })
        .await?;
        let sent = posted_messages(address, &other).await?;
        ensure!(sent.len() == 2 && sent[1].contains("Prose only") && sent[1].contains("Draft"));
        ensure!(posted_messages(address, &busy).await? == messages);
        ensure!(self.update(cx, |v, _, cx| {
            v.drafts[&other].input.read(cx).value().as_ref() == "Keep my draft"
                && v.tabs[1]
                    .viewer
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .has_unsaved_changes(cx)
        })?);
        ensure!(fs::read_to_string(dir.join(name))? == expected);
        Ok(())
    }
}
