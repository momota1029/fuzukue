use anyhow::{ensure, Context as _, Result};
use gpui_kit::{
    point, px, AppContext as _, AsyncApp, ClipboardItem, Focusable as _, ListAlignment, ListState,
};

use super::{sidebar_resize::mouse_drag, Runner};
use crate::transcript::{Line, Role, Transcript};

impl Runner {
    pub(super) async fn verify_chat_markdown(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "initial tabs", |view| !view.tab_busy && !view.fetching)
            .await?;
        self.update(cx, |view, window, cx| {
            view.load_threads(Some("Field notes".into()), window, cx);
        })?;
        self.wait(cx, "new chat", |v| v.transcript.is_some() && !v.tab_busy)
            .await?;
        const QUESTION: &str = "Compare **today** with last week.";
        const ANSWER: &str = "**The north ridge** was warmer. See the `summary` for details.";
        self.update(cx, |view, _, cx| {
            let mut chat = Transcript::default();
            for (role, text) in [(Role::User, QUESTION), (Role::Reply, ANSWER)] {
                chat.lines.push(Line {
                    cursor: chat.lines.len() as u64 + 1,
                    role,
                    text: text.into(),
                    result_id: None,
                    attachments: vec![],
                });
            }
            view.transcript = Some(chat);
            view.scroll = ListState::new(2, ListAlignment::Top, px(160.));
            cx.notify();
        })?;
        cx.update_window(self.handle, |_, window, cx| {
            window.draw(cx).clear(cx);
            let user = window
                .shot_element_bounds("conversation-user-0")
                .context("user bubble")?;
            let reply = window
                .shot_element_bounds("conversation-reply-1")
                .context("reply")?;
            mouse_drag(
                window,
                cx,
                point(user.left() + px(1.), user.center().y),
                point(reply.left() + px(75.), reply.center().y),
                |_, _| Ok(()),
            )
        })??;
        self.capture(cx, "chat-markdown-selection.png")?;
        let copy = |cx: &mut AsyncApp| -> Result<String> {
            self.key(cx, "ctrl-c")?;
            self.update(cx, |_, _, cx| {
                cx.read_from_clipboard().and_then(|item| item.text())
            })?
            .context("clipboard")
        };
        let text = copy(cx)?;
        let selected = text
            .strip_prefix(&format!("{QUESTION}\n\n**"))
            .and_then(|s| s.strip_suffix("**"));
        ensure!(
            selected.is_some_and(|s| !s.is_empty() && "The north ridge".starts_with(s)),
            "Incorrect Markdown copied across messages: {text:?}"
        );
        self.click(cx, "conversation-user-0")?;
        self.key(cx, "ctrl-a")?;
        ensure!(copy(cx)? == QUESTION, "User selection was not literal");
        self.focus_editor_window(cx).await?;
        self.verify_markdown_draft(cx)
    }

    fn verify_markdown_draft(&self, cx: &mut AsyncApp) -> Result<()> {
        const BOLD: &str = "Compare **baseline readings** with yesterday.";
        let input = self.update(cx, |view, window, cx| {
            let input = view.drafts[view.selected.as_ref().unwrap()].input.clone();
            gpui_kit::base::TextSelection::clear(window, cx);
            input.read(cx).focus_handle(cx).focus(window, cx);
            cx.write_to_clipboard(ClipboardItem::new_string(BOLD.into()));
            input
        })?;
        for (key, expected) in [("ctrl-v", BOLD), ("ctrl-z", ""), ("ctrl-y", BOLD)] {
            self.key(cx, key)?;
            let raw = self.update(cx, |_, _, cx| input.read(cx).value().to_string())?;
            ensure!(raw == expected, "Draft changed after {key}: {raw:?}");
        }
        let capture =
            |cx: &mut AsyncApp, source: &'static str, caret, file, hidden: &[&str]| -> Result<()> {
                self.update(cx, |_, window, cx| {
                    input.update(cx, |state, cx| {
                        state.set_value(source, window, cx);
                        state.focus(window, cx);
                        state.set_selected_range(caret..caret, cx);
                    })
                })?;
                self.capture(cx, file)?;
                self.update(cx, |_, window, cx| {
                    let state = input.read(cx);
                    ensure!(state.value().as_ref() == source && state.cursor() == caret);
                    let markers = state
                        .concealed_source_markers(window)
                        .into_iter()
                        .map(|range| &source[range])
                        .collect::<Vec<_>>();
                    ensure!(
                        markers == hidden,
                        "Unexpected hidden markers in {file}: {markers:?}"
                    );
                    Ok(())
                })?
            };
        capture(cx, BOLD, BOLD.len(), "chat-input-bold.png", &["**", "**"])?;
        capture(cx, BOLD, 15, "chat-input-bold-edit.png", &[])?;
        const CODE: &str =
            "Check this calculation:\n```rust\nfn mean(total: f64, count: u32) -> f64 {\n    total / f64::from(count)\n}\n```\n";
        capture(
            cx,
            CODE,
            CODE.find("total").unwrap(),
            "chat-input-code.png",
            &["```rust", "```"],
        )?;
        const JA: &str = "# 観測メモ\n- **北側の尾根**は昨日より暖かい。\n- [観測記録](https://example.org)を確認する。\n続きはここから";
        capture(
            cx,
            JA,
            JA.len(),
            "chat-input-japanese.png",
            &["# ", "- ", "**", "**", "- ", "[", "](https://example.org)"],
        )?;
        Ok(())
    }
}
