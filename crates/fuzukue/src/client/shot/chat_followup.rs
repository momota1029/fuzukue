use std::net::SocketAddr;

use anyhow::{ensure, Context as _, Result};
use gpui_kit::{
    base::TextSelection, point, px, AppContext as _, AsyncApp, EntityInputHandler as _,
    Focusable as _, MouseDownEvent, MouseUpEvent, PlatformInput,
};

use super::{posted_messages, sidebar_resize::mouse_drag, Role, Runner};

const SOURCE: &str = "  **観測**  \n\n```rust\n    let total = 3;  \n```\n";

impl Runner {
    pub(super) async fn verify_chat_followup(
        &self,
        address: SocketAddr,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait(cx, "initial tabs", |view| !view.fetching && !view.tab_busy)
            .await?;
        self.update(cx, |view, window, cx| {
            view.load_threads(Some("Field notes".into()), window, cx)
        })?;
        self.wait(cx, "new chat", |view| {
            view.transcript.is_some() && !view.tab_busy
        })
        .await?;
        let id = self.update(cx, |view, _, _| view.selected.clone().unwrap())?;
        let type_text = |cx: &mut AsyncApp, text: &str| {
            self.update(cx, |view, window, cx| {
                let input = &view.drafts[&id].input;
                input.update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
                input.read(cx).focus_handle(cx).focus(window, cx);
            })
        };
        let assert_button = |cx: &mut AsyncApp, stopping: bool| {
            self.assert_visible(cx, "send", !stopping)?;
            self.assert_visible(cx, "stop", stopping)
        };
        assert_button(cx, false)?;
        type_text(cx, SOURCE)?;
        self.click(cx, "send")?;
        self.wait(cx, "streaming reply", |view| {
            view.drafts[&id].post.is_none()
                && view
                    .transcript
                    .as_ref()
                    .is_some_and(|t| t.active && t.lines.iter().any(|l| l.role == Role::Reply))
        })
        .await?;
        assert_button(cx, true)?;
        let clipboard = |cx: &mut AsyncApp| {
            self.update(cx, |_, _, cx| {
                cx.read_from_clipboard().and_then(|item| item.text())
            })
        };
        for (element, expected, capture) in [
            ("conversation-user-0", "  **観測**  ", "chat-user-selection.png"),
            ("conversation-reply-1", "**Reading the notes…**", "chat-reply-selection.png"),
        ] {
            self.wait_visible(cx, element).await?;
            cx.update_window(self.handle, |_, window, cx| -> Result<()> {
                window.draw(cx).clear(cx);
                let bounds = window.shot_element_bounds(element).context("Missing chat message")?;
                let y = bounds.top() + px(8.);
                mouse_drag(
                    window,
                    cx,
                    point(bounds.left() + px(1.), y),
                    point(bounds.right() - px(1.), y),
                    |_, _| Ok(()),
                )?;
                window.draw(cx).clear(cx);
                ensure!(TextSelection::has_selection(window, cx), "No selection in {element}");
                Ok(())
            })??;
            self.key(cx, "ctrl-c")?;
            let actual = clipboard(cx)?.context("Missing clipboard text")?;
            ensure!(actual.trim_end_matches('\n') == expected, "Unexpected Copy in {element}: {actual:?}");
            self.capture(cx, capture)?;
        }
        self.assert_visible(cx, "copy-user-0", false)?;

        type_text(cx, "下書き")?;
        assert_button(cx, false)?;
        type_text(cx, "  \n　")?;
        assert_button(cx, true)?;
        self.key(cx, "ctrl-enter")?;
        ensure!(
            self.update(cx, |view, _, _| {
                let draft = &view.drafts[&id];
                !draft.action_pending && draft.post.is_none()
            })?,
            "A whitespace shortcut submitted or stopped the turn"
        );
        type_text(cx, "")?;
        self.update(cx, |view, window, cx| {
            view.drafts[&id].input.update(cx, |input, cx| {
                input.replace_and_mark_text_in_range(None, "追記", Some(2..2), window, cx)
            });
        })?;
        self.key(cx, "ctrl-enter")?;
        self.update(cx, |view, window, cx| {
            let draft = &view.drafts[&id];
            ensure!(
                draft.post.is_none()
                    && !draft.action_pending
                    && super::composing(&draft.input, window, cx),
                "An IME composition submitted or stopped the turn"
            );
            draft
                .input
                .update(cx, |input, cx| input.unmark_text(window, cx));
            Ok::<_, anyhow::Error>(())
        })??;
        type_text(cx, "")?;
        assert_button(cx, true)?;
        // An attachment alone occupies the Send slot even if it cannot upload.
        let temp = tempfile::tempdir()?;
        let token = self.update(cx, |view, _, cx| {
            view.queue_paths(id.clone(), vec![temp.path().join("missing.txt")], cx);
            view.drafts[&id].attachments.pending[0].token
        })?;
        assert_button(cx, false)?;
        self.click(cx, "send")?;
        self.key(cx, "ctrl-enter")?;
        ensure!(
            self.update(cx, |view, _, _| {
                let draft = &view.drafts[&id];
                draft.post.is_none() && !draft.action_pending
            })?,
            "A blocked attachment submitted or stopped the turn"
        );
        self.click(cx, &format!("detach-{token}"))?;
        assert_button(cx, true)?;

        for (index, text) in ["地点を追加", "Check totals"].into_iter().enumerate() {
            type_text(cx, text)?;
            assert_button(cx, false)?;
            if index == 0 {
                self.key(cx, "ctrl-enter")?;
                self.key(cx, "ctrl-enter")?;
            } else {
                self.click(cx, "send")?;
            }
            self.wait(cx, "queued follow-up", |view| {
                view.drafts[&id].post.is_none()
                    && view.transcript.as_ref().is_some_and(|t| t.active)
                    && view.open_work["chat_followups"][index]["preview"] == text
            })
            .await?;
            ensure!(self.update(cx, |view, _, cx| view.drafts[&id]
                .input
                .read(cx)
                .value()
                .is_empty())?);
            assert_button(cx, true)?;
        }
        // Complete the double click after Send has already changed into Stop.
        cx.update_window(self.handle, |_, window, cx| -> Result<()> {
            let position = window
                .shot_element_bounds("stop")
                .context("Missing Stop")?
                .center();
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    click_count: 2,
                    ..Default::default()
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    click_count: 2,
                    ..Default::default()
                }),
                cx,
            );
            Ok(())
        })??;
        ensure!(
            self.update(cx, |view, _, _| {
                !view.drafts[&id].action_pending
                    && view.open_work["chat_followups"]
                        .as_array()
                        .is_some_and(|items| items.len() == 2)
            })?,
            "A repeated submit duplicated or cancelled a follow-up"
        );
        ensure!(
            posted_messages(address, &id).await? == [SOURCE],
            "Follow-ups interrupted the reply"
        );
        type_text(cx, "Another thought")?;
        self.assert_visible(cx, "chat-followups", true)?;
        assert_button(cx, false)?;
        self.capture(cx, "chat-followups-queued.png")?;
        type_text(cx, "")?;
        assert_button(cx, true)?;
        self.capture(cx, "chat-followups-stop.png")?;
        self.click(cx, "stop")?;
        type_text(cx, "Unsent draft")?;
        self.wait(cx, "ordered delivery after Stop", |view| {
            view.open_work["chat_followups"].is_null()
                && view.transcript.as_ref().is_some_and(|t| {
                    !t.active
                        && t.lines
                            .last()
                            .is_some_and(|l| l.role == Role::Reply && l.text == "Check totals")
                })
        })
        .await?;
        ensure!(posted_messages(address, &id).await? == [SOURCE, "地点を追加", "Check totals"]);
        ensure!(
            self.update(cx, |view, _, cx| view.drafts[&id].input.read(cx).value()
                == "Unsent draft")?
        );
        assert_button(cx, false)?;
        self.capture(cx, "chat-followups-delivered.png")
    }
}
