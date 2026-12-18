use super::*;
use crate::appearance::{select, Appearance};

impl Runner {
    async fn capture_break(&self, cx: &mut AsyncApp, stage: &str) -> Result<()> {
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 900.).await?;
            for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, w, cx| select(theme, w, cx))?;
                self.capture(cx, &format!("break-{stage}{suffix}-{name}.png"))?;
                self.update(cx, |v, w, _| -> Result<()> {
                    let bounds = |id: &str| {
                        w.shot_element_bounds(id)
                            .with_context(|| format!("Missing {id}"))
                    };
                    for id in [
                        "break-progress",
                        "break-history",
                        "break-chat",
                        "break-send",
                        "break-change",
                    ] {
                        let b = bounds(id)?;
                        ensure!(
                            b.left() >= px(0.)
                                && b.right() <= w.viewport_size().width
                                && b.bottom() <= w.viewport_size().height
                                && b.size.height > px(0.),
                            "{id} {b:?}"
                        );
                    }
                    let history = bounds("break-history")?;
                    let cursor = v.research.break_reply_cursor().context("Missing reply")?;
                    let reply = bounds(&format!("break-line-{cursor}"))?;
                    ensure!(history.size.height >= px(120.));
                    ensure!(
                        reply.bottom().min(history.bottom()) - reply.top().max(history.top())
                            >= px(64.),
                        "Latest reply {reply:?} hidden in {history:?}"
                    );
                    ensure!(bounds("break-progress")?.size.height >= px(48.));
                    Ok(())
                })??;
            }
        }
        self.resize_scenario(cx, 1280., 980.).await
    }

    pub(super) async fn verify_break(
        &self,
        address: SocketAddr,
        chats: &[String],
        questions: [&str; 2],
        ja: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.focus_editor_window(cx).await?;
        let [dev, paper] = chats else {
            bail!("Expected two synthetic chats")
        };
        self.update(cx, |v, w, cx| v.research_thread(dev.clone(), w, cx))?;
        self.wait(cx, "Yulang running", |v| {
            v.research.ready() && v.research.question(questions[0]).is_some()
        })
        .await?;
        let (id, cursor) = self.update(cx, |v, _, _| {
            let id = v
                .research
                .question(questions[0])
                .unwrap()
                .question_id
                .clone();
            let cursor = v.research.snapshot(&id).unwrap().2;
            (id, cursor)
        })?;
        self.click(cx, &format!("break-{id}-{cursor}"))?;
        self.wait(cx, "milestone opens break", |v| {
            v.research.break_snapshot().is_some()
        })
        .await?;
        self.click(cx, "break-include")?;
        let [message, excerpt] = self.update(cx, |v, _, _| v.research.break_inputs())?;
        let data: std::collections::HashMap<&str, [&str; 4]> = serde_json::from_str(include_str!(
            "../../../../../tests/shots/fixtures/take-break.json"
        ))?;
        let [sent, pending, follow, thought] = data[if ja { "ja" } else { "en" }];
        let edited = self.update(cx, |_, w, cx| {
            let mut edited = excerpt.read(cx).value().to_string();
            edited.push_str(pending);
            excerpt.update(cx, |input, cx| input.replace_all(edited.clone(), w, cx));
            message.update(cx, |input, cx| {
                input.replace_all(sent, w, cx);
                input.focus(w, cx);
            });
            edited
        })?;
        ensure!(edited.contains("Yulang") && edited.contains("1/2") && !edited.contains("mm-CLT"));
        let control =
            PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?).join("break-check");
        std::fs::write(&control, dev)?;
        let checked = self.update(cx, |v, w, cx| {
            let last = v.research.break_snapshot().unwrap().2;
            v.watch_break(w, cx);
            last
        })?;
        self.wait(cx, "passive refresh", |v| {
            v.research.break_snapshot().is_some_and(|s| s.2 > checked)
                && v.research
                    .break_milestone(&id, cursor)
                    .is_some_and(|m| m.starts_with("2/3"))
        })
        .await?;
        ensure!(self.update(cx, |_, w, cx| message
            .read(cx)
            .focus_handle(cx)
            .is_focused(w)
            && excerpt.read(cx).value().to_string() == edited)?);
        self.click(cx, "break-send")?;
        self.wait(cx, "disconnect before admission", |v| {
            v.research.break_snapshot().is_some_and(|s| s.1.is_some())
        })
        .await?;
        ensure!(posted_messages(address, dev).await?.len() == 2);
        self.click(cx, "break-send")?;
        self.wait(cx, "lost receipt reconciles from reply", |v| {
            v.research
                .break_snapshot()
                .is_some_and(|s| s.0 == 1 && s.1.is_none())
        })
        .await?;
        let posts = posted_messages(address, dev).await?;
        ensure!(
            posts.len() == 3
                && fuzukue_server_protocol::research_desk::BreakPost::split(&posts[2])
                    == (sent, edited.as_str())
        );
        self.click(cx, "break-include")?;
        self.update(cx, |_, w, cx| {
            message.update(cx, |i, cx| i.replace_all(follow, w, cx))
        })?;
        self.capture_break(cx, "yulang").await?;
        self.click(cx, "break-back")?;
        self.wait_visible(cx, &format!("break-{id}-{cursor}"))
            .await?;
        self.click(cx, "desk-back")?;
        self.click(cx, "desk-break")?;
        self.update(cx, |v, w, cx| v.choose_break_chat(paper.clone(), w, cx))?;
        self.wait(cx, "isolated paper chat", |v| {
            v.research.break_snapshot().is_some_and(|s| s.0 == 0)
        })
        .await?;
        let [insight, context] = self.update(cx, |v, _, _| v.research.break_inputs())?;
        ensure!(
            self.update(cx, |_, _, cx| insight.read(cx).value().is_empty()
                && context.read(cx).value().is_empty())?
        );
        self.update(cx, |_, w, cx| {
            insight.update(cx, |i, cx| i.replace_all(thought, w, cx))
        })?;
        self.click(cx, "break-send")?;
        self.wait(cx, "self-reported insight", |v| {
            v.research.break_snapshot().is_some_and(|s| s.0 == 1)
        })
        .await?;
        let posts = posted_messages(address, paper).await?;
        ensure!(posts.len() == 3 && posts[2] == thought);
        self.capture_break(cx, "insight").await?;
        self.update(cx, |v, w, cx| v.choose_break_chat(dev.clone(), w, cx))?;
        self.wait(cx, "return to break", |v| {
            v.research.break_snapshot().is_some_and(|s| s.0 == 1)
        })
        .await?;
        ensure!(self.update(cx, |v, _, cx| {
            let [a, b] = v.research.break_inputs();
            a.read(cx).value().to_string() == follow
                && b.read(cx).value().to_string().contains("Yulang")
        })?);
        self.click(cx, "break-remove")?;
        self.click(cx, "break-send")?;
        self.wait(cx, "continued chat", |v| {
            v.research.break_snapshot().is_some_and(|s| s.0 == 2)
        })
        .await?;
        let posts = posted_messages(address, dev).await?;
        ensure!(posts.len() == 4 && posts[3] == follow);
        Ok(())
    }
}
