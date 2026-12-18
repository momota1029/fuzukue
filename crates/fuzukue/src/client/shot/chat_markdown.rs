use anyhow::{ensure, Context as _, Result};
use gpui_kit::{
    base::TextSelection, point, px, AppContext as _, AsyncApp, ClipboardItem, Focusable as _,
};

use super::{click_at, rows_match, sidebar_resize::mouse_drag, Runner};
use crate::appearance::{select, Appearance};
use crate::transcript::Role;

impl Runner {
    pub(super) async fn verify_chat_markdown(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "initial tabs", |view| !view.tab_busy && !view.fetching)
            .await?;
        self.update(cx, |view, window, cx| {
            view.load_threads(Some("Field notes".into()), window, cx);
        })?;
        self.wait(cx, "new chat", |v| v.transcript.is_some() && !v.tab_busy)
            .await?;
        self.verify_sent_markdown(cx).await?;
        const QUESTION: &str = "Compare **today** with last week.";
        const ANSWER: &str = "**The north ridge** was warmer. See the `summary` for details.";
        self.chat_exchange(cx, QUESTION, ANSWER, true)?;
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
        ensure!(
            copy(cx)? == QUESTION,
            "User selection lost the original Markdown"
        );
        self.focus_editor_window(cx).await?;
        self.verify_markdown_draft(cx).await
    }

    async fn verify_sent_markdown(&self, cx: &mut AsyncApp) -> Result<()> {
        let initial = self.update(cx, |_, window, _| window.viewport_size())?;
        const ANSWER: &str =
            "東京のAPIと**観測記録**を照合するね。\n\n同じ時間帯の値を比較するよ。";
        const CODE: &str = "  東京API  **raw** $x$";
        for (width, restored, day, file) in [
            (1280., false, "火曜", "user-markdown.png"),
            (480., true, "水曜", "user-markdown-narrow.png"),
        ] {
            self.resize_scenario(cx, width, 900.).await?;
            let question = format!(
                "## {day}の観測メモ\n\n東京の**気温データ**を**API**から取得して、午前と午後の平均を出してね。\n前日との差も見たい。\n\n\
                 - 地点は `station_01`\n- [観測記録](https://example.invalid/notes) と ![図1](image.png)\n\n\
                 > 平均値$x$は *baseline* と比較。\n\n\
                 $$\nx = \\frac{{a+b}}{{2}}\n$$\n\n```text\n{CODE}\n```"
            );
            self.chat_exchange(cx, &question, ANSWER, restored)?;
            let fence = question.find("```").unwrap();
            let action = format!("copy-code-user-0-{fence}");
            self.wait_visible(cx, &action).await?;
            self.wait_multiline_reply(cx).await?;
            self.capture(cx, file)?;
            self.click(cx, &action)?;
            let clipboard = |cx: &mut AsyncApp| {
                self.update(cx, |_, _, cx| {
                    cx.read_from_clipboard().and_then(|item| item.text())
                })
            };
            ensure!(
                clipboard(cx)?.as_deref() == Some(CODE),
                "User code copy changed the literal"
            );
            cx.update_window(self.handle, |_, window, cx| {
                window.draw(cx).clear(cx);
                let user = window
                    .shot_element_bounds("conversation-user-0")
                    .context("user bubble")?;
                let reply = window
                    .shot_element_bounds("conversation-reply-1")
                    .context("reply")?;
                ensure!(
                    user.left() > reply.left() && user.right() < reply.right(),
                    "User message did not fit the chat column: {user:?}, {reply:?}"
                );
                click_at(
                    window,
                    cx,
                    point(user.left() + px(8.), user.top() + px(14.)),
                );
                Ok::<_, anyhow::Error>(())
            })??;
            self.key(cx, "ctrl-a")?;
            self.key(cx, "ctrl-c")?;
            ensure!(
                clipboard(cx)?.as_deref() == Some(question.as_str()),
                "User Markdown changed in {file}"
            );
            self.update(cx, |view, window, cx| {
                TextSelection::clear(window, cx);
                ensure!(
                    rows_match(
                        view,
                        view.selected.as_ref().unwrap(),
                        &[(Role::User, &question), (Role::Reply, ANSWER)]
                    ),
                    "Transcript changed in {file}"
                );
                Ok::<_, anyhow::Error>(())
            })??;
        }
        // A short message has no surrounding prose to give these blocks width.
        for (source, target) in [
            ("```rs\nx\n```", "copy-code-user-0-0"),
            ("$$\nx=1\n$$", "display-math-0"),
        ] {
            self.chat_exchange(cx, source, "OK", true)?;
            self.wait_visible(cx, target).await?;
            self.update(cx, |_, window, _| {
                let user = window
                    .shot_element_bounds("conversation-user-0")
                    .context("user bubble")?;
                let block = window.shot_element_bounds(target).context("user block")?;
                ensure!(
                    block.left() >= user.left()
                        && block.right() <= user.right()
                        && block.size.width > px(32.),
                    "{target} did not fit a standalone message: {block:?}, {user:?}"
                );
                Ok::<_, anyhow::Error>(())
            })??;
        }
        self.resize_scenario(cx, initial.width.into(), initial.height.into())
            .await
    }

    async fn verify_markdown_draft(&self, cx: &mut AsyncApp) -> Result<()> {
        const BOLD: &str = "Compare **baseline readings** with yesterday.";
        const MIXED: &str = "日本語とEnglishの第2版を確認。**API**の値は3件、[CSV](https://example.org)で比較する。\n数式$x^2$とコード`値A1件`、明示した ABC の空白も残す。";
        let input = self.update(cx, |view, window, cx| {
            let input = view.drafts[view.selected.as_ref().unwrap()].input.clone();
            gpui_kit::base::TextSelection::clear(window, cx);
            input.read(cx).focus_handle(cx).focus(window, cx);
            cx.write_to_clipboard(ClipboardItem::new_string(MIXED.into()));
            input
        })?;
        for (key, expected) in [("ctrl-v", MIXED), ("ctrl-z", ""), ("ctrl-y", MIXED)] {
            self.key(cx, key)?;
            let raw = self.update(cx, |_, _, cx| input.read(cx).value().to_string())?;
            ensure!(raw == expected, "Draft changed after {key}: {raw:?}");
        }
        let mut heights = Vec::new();
        for (width, file) in [
            (1280., "chat-input-spacing.png"),
            (420., "chat-input-spacing-narrow.png"),
        ] {
            self.resize_scenario(cx, width, 860.).await?;
            // A wrap change can request a second frame for auto-grow.
            cx.update_window(self.handle, |_, window, cx| window.draw(cx).clear(cx))?;
            self.capture(cx, file)?;
            heights.push(self.update(cx, |_, _, cx| {
                let state = input.read(cx);
                ensure!(state.value().as_ref() == MIXED && state.cursor() == MIXED.len());
                Ok::<_, anyhow::Error>(state.text_bounds().context("draft bounds")?.size.height)
            })??);
        }
        ensure!(
            heights[1] > heights[0],
            "Draft did not grow on wrap: {heights:?}"
        );
        // Discard the paste payload so a missed copy cannot pass this check.
        self.update(cx, |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("before copy".into()));
        })?;
        self.key(cx, "ctrl-a")?;
        self.key(cx, "ctrl-c")?;
        let copied = self.update(cx, |_, _, cx| {
            cx.read_from_clipboard().and_then(|item| item.text())
        })?;
        ensure!(
            copied.as_deref() == Some(MIXED),
            "Draft copy changed the Markdown"
        );
        self.resize_scenario(cx, 1280., 860.).await?;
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
        const INLINE: &str = "あとは`あ`とか`abc`、混在`値A1件あabc`を確認。\n長い例は`東京APIの値abc123を日本語とLatinで比較する`よ。";
        const REPLY: &str = "OK";
        self.chat_exchange(cx, INLINE, REPLY, true)?;
        self.wait_visible(cx, "conversation-user-0").await?;
        for (theme, width, caret, file, count) in [
            (Appearance::Light, 1280., INLINE.len(), "chat-inline.png", 8),
            (
                Appearance::Light,
                1280.,
                INLINE.find("A1").unwrap(),
                "chat-inline-edit.png",
                6,
            ),
            (
                Appearance::Dark,
                420.,
                INLINE.len(),
                "chat-inline-narrow-dark.png",
                8,
            ),
        ] {
            self.update(cx, |_, window, cx| select(theme, window, cx))?;
            self.resize_scenario(cx, width, 860.).await?;
            capture(cx, INLINE, caret, file, &vec!["`"; count])?;
            ensure!(
                self.update(cx, |view, _, _| rows_match(
                    view,
                    view.selected.as_ref().unwrap(),
                    &[(Role::User, INLINE), (Role::Reply, REPLY)],
                ))?,
                "Sent Markdown changed in {file}"
            );
        }
        Ok(())
    }
}
