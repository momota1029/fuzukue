use super::{posted_messages, Runner};
use crate::appearance::{select, Appearance};
use anyhow::{ensure, Context as _, Result};
use gpui_kit::{AsyncApp, Focusable as _};
use std::net::SocketAddr;

impl Runner {
    pub(super) async fn verify_research(
        &self,
        address: SocketAddr,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait(cx, "initial tabs", |v| v.tabs_available())
            .await?;
        self.resize_scenario(cx, 1280., 980.).await?;
        let ja = self.update(cx, |v, _, _| v.locale.tag() == "ja")?;
        let questions = if ja {
            [
                "開花日が早まったのは、山の北側と南側のどちらだろう？",
                "旧版の台帳にも同じ観測地点が載っているか？",
                "標高をそろえても、雪解けと開花の関係は残る？",
            ]
        } else {
            [
                "Which slope saw earlier flowering, north or south?",
                "Does the previous log list the same stations?",
                "At equal elevations, does snowmelt still predict flowering?",
            ]
        };
        let title = if ja {
            "山地の開花記録"
        } else {
            "Alpine flowering records"
        };
        if std::env::var_os("FUZUKUE_SHOT_RESUME_RESTART").is_some() {
            return self.verify_resume(address, title, &questions, cx).await;
        }
        let resume = std::env::var_os("FUZUKUE_SHOT_RESUME").is_some();
        // A first launch with neither a chat nor a document can start here.
        self.click(cx, "title-add")?;
        self.click(cx, "open-research")?;
        self.click(cx, "desk-questions")?;
        self.wait(cx, "empty desk", |v| {
            v.research.active && v.tabs_available()
        })
        .await?;
        self.click(cx, "research-create")?;
        self.wait(cx, "desk-created chat", |v| {
            v.research.ready() && v.tabs_available()
        })
        .await?;
        let other = self.update(cx, |v, _, _| v.threads[0].id.clone())?;
        if resume {
            self.click(cx, "research-new")?;
            let input = self.update(cx, |v, _, _| v.research.inputs().unwrap()[0].clone())?;
            self.update(cx, |_, w, cx| {
                input.update(cx, |i, cx| i.replace_all("Private draft", w, cx))
            })?;
        }
        self.click(cx, "research-close")?;
        self.update(cx, |v, window, cx| {
            v.load_threads(Some(title.into()), window, cx)
        })?;
        self.wait(cx, "synthetic chat", |v| {
            v.transcript.is_some() && v.tabs_available()
        })
        .await?;
        let thread = self.update(cx, |v, _, _| v.selected.clone().unwrap())?;
        self.click(cx, "title-add")?;
        self.click(cx, "open-research")?;
        self.click(cx, "desk-questions")?;
        self.wait(cx, "research desk", |v| {
            v.research.active && v.research.ready()
        })
        .await?;
        self.capture(cx, "research-empty.png")?;
        if std::env::var_os("FUZUKUE_SHOT_SOURCES").is_some() {
            return self
                .verify_sources(address, &thread, questions[0], cx)
                .await;
        }
        let mut ids = Vec::new();
        for (index, question) in questions.iter().enumerate() {
            self.click(cx, "research-new")?;
            let inputs = self
                .update(cx, |v, _, _| v.research.inputs())
                .context("Draft editor")?
                .context("Missing editor")?;
            self.update(cx, |_, window, cx| {
                inputs[0].update(cx, |input, cx| input.replace_all(*question, window, cx));
                inputs[1].update(cx, |input, cx| {
                    input.replace_all(
                        if ja {
                            "標本数を確認"
                        } else {
                            "Check sample size"
                        },
                        window,
                        cx,
                    )
                });
            })?;
            if index == 0 {
                self.click(cx, "research-refresh")?;
                self.wait(cx, "draft preserved", |v| v.research.ready())
                    .await?;
                ensure!(self.update(cx, |_, w, cx| inputs[0]
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(w))?);
                self.capture(cx, "research-compose.png")?;
            }
            self.click(cx, "research-save")?;
            self.wait(cx, "question saved", |v| {
                v.research.ready() && v.research.question(question).is_some()
            })
            .await?;
            let id = self.update(cx, |v, _, _| {
                v.research.question(question).unwrap().question_id.clone()
            })?;
            if index == 0 {
                self.click(cx, &format!("research-edit-{id}"))?;
                let fields = self
                    .update(cx, |v, _, _| v.research.inputs())
                    .context("Edit")?
                    .context("Missing inputs")?;
                self.update(cx, |_, w, cx| {
                    fields[1].update(cx, |state, cx| {
                        state.replace_all(
                            if ja {
                                "標本数と欠測日を確認"
                            } else {
                                "Check sample size and missing dates"
                            },
                            w,
                            cx,
                        )
                    })
                })?;
                self.click(cx, "research-save")?;
                self.wait(cx, "edited open points", |v| {
                    v.research.ready()
                        && v.research
                            .question(question)
                            .is_some_and(|q| q.revision == 2)
                })
                .await?;
            }
            self.click(cx, &format!("research-preview-{id}"))?;
            ensure!(posted_messages(address, &thread).await? == questions[..index]);
            if index == 0 {
                self.capture(cx, "research-confirm.png")?;
            }
            self.click(cx, "research-send")?;
            self.wait(cx, "linked handoff", |v| {
                v.research.ready() && v.research.snapshot(&id).is_some()
            })
            .await?;
            ensure!(posted_messages(address, &thread).await? == questions[..=index]);
            ids.push(id);
            if index == 0 {
                ensure!(
                    self.update(cx, |v, _, _| v.research.snapshot(&ids[0]).unwrap().0
                        == "research-working")?
                );
                self.capture(cx, "research-worker.png")?;
                if resume {
                    return Ok(());
                }
            }
        }
        let (first, failed, waiting) = self.update(cx, |v, _, _| {
            (
                v.research.snapshot(&ids[0]).unwrap(),
                v.research.snapshot(&ids[1]).unwrap(),
                v.research.snapshot(&ids[2]).unwrap(),
            )
        })?;
        ensure!(
            first.0 == "research-complete"
                && first.2 == 1
                && first.3.len() == 1
                && first.1.contains(if ja { "4日" } else { "four days" })
        );
        ensure!(failed.0 == "research-failed" && failed.3.is_empty() && failed.2 > 1);
        ensure!(waiting.0 == "research-waiting" && waiting.2 > failed.2 && waiting.3.is_empty());
        self.click(cx, &format!("research-details-{}", ids[2]))?;
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 920.).await?;
            for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, window, cx| select(theme, window, cx))?;
                self.capture(cx, &format!("research{suffix}-{name}.png"))?;
                self.update(cx, |_, window, _| {
                    let bounds = |id: &str| {
                        window
                            .shot_element_bounds(id)
                            .with_context(|| format!("Missing {id}"))
                    };
                    ensure!(bounds("research-heading")?.right() < bounds("research-new")?.left());
                    ensure!(bounds("research-refresh")?.right() <= window.viewport_size().width);
                    ensure!(
                        bounds("research-destination")?.right()
                            <= bounds("research-refresh")?.left()
                    );
                    Ok::<_, anyhow::Error>(())
                })??;
            }
        }
        self.resize_scenario(cx, 1280., 1150.).await?;
        let id = &ids[0];
        self.click(cx, &format!("research-details-{id}"))?;
        self.click(cx, &format!("research-review-{id}"))?;
        self.wait(cx, "review without archive", |v| {
            v.research.ready()
                && v.research.question(questions[0]).is_some_and(|q| {
                    q.content.reviewed_through == q.latest_cursor && !q.content.archived
                })
        })
        .await?;
        let (event, result) = &first.3[0];
        self.click(cx, &format!("research-result-{id}-{event}"))?;
        self.wait(cx, "right result", |v| {
            v.selected.as_ref() == Some(&thread)
                && v.transcript.is_some()
                && v.results
                    .get(&(thread.clone(), result.clone()))
                    .is_some_and(|v| v.contains("Fixture result content"))
        })
        .await?;
        self.wait_visible(cx, "work-result").await?;
        self.capture(cx, "research-result.png")?;
        self.click(cx, "research-tab")?;
        self.wait(cx, "return to desk", |v| {
            v.research.active && v.research.ready()
        })
        .await?;
        let failed_id = &ids[1];
        self.click(cx, &format!("research-details-{failed_id}"))?;
        self.click(cx, &format!("research-store-{failed_id}"))?;
        self.wait(cx, "archive without review", |v| {
            v.research.ready()
                && v.research
                    .question(questions[1])
                    .is_some_and(|q| q.content.archived && q.content.reviewed_through == 0)
        })
        .await?;
        self.click(cx, "research-archive")?;
        self.click(cx, &format!("research-details-{failed_id}"))?;
        self.click(cx, &format!("research-store-{failed_id}"))?;
        self.wait(cx, "restore without retry", |v| {
            v.research.ready()
                && v.research
                    .question(questions[1])
                    .is_some_and(|q| !q.content.archived && q.content.reviewed_through == 0)
        })
        .await?;
        ensure!(posted_messages(address, &thread).await? == questions);
        ensure!(posted_messages(address, &other).await?.is_empty());
        self.click(cx, "research-current")?;
        self.click(cx, &format!("research-details-{failed_id}"))?;
        self.click(cx, &format!("research-chat-{failed_id}-{}", failed.2))?;
        self.wait(cx, "chat opens at the correlated message", |v| {
            v.selected.as_ref() == Some(&thread)
                && v.research.jump.is_none()
                && v.transcript.as_ref().is_some_and(|t| {
                    t.lines
                        .iter()
                        .any(|line| line.cursor == failed.2 && line.text == questions[1])
                })
        })
        .await?;
        self.click(cx, "research-close")?;
        self.assert_visible(cx, "research-tab", false)?;
        Ok(())
    }
}
