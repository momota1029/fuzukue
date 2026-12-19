//! Ordinary chat through the loopback server. No plan, assignment or visit to the Lounge.
use super::*;
use gpui_kit::component::WindowExt as _;
use smol::{
    io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
    net::TcpStream,
};

#[derive(serde::Deserialize)]
struct Dialogue {
    title: String,
    turns: [[String; 2]; 7],
    milestone: String,
    task: String,
    spec: String,
    summary: String,
    report: String,
}

// Only the positional test server accepts this timing control. The report
// must reach the UI through the live chat subscription, not this connection.
async fn finish(address: SocketAddr, thread: &str) -> Result<()> {
    let mut connection = BufReader::new(TcpStream::connect(address).await?);
    let mut request = serde_json::to_vec(&serde_json::json!({
        "op": "fixture_finish_development", "thread_id": thread
    }))?;
    request.push(b'\n');
    connection.get_mut().write_all(&request).await?;
    let mut line = String::new();
    connection.read_line(&mut line).await?;
    ensure!(
        matches!(serde_json::from_str(&line)?, Response::Thread { thread: t } if t.id == thread)
    );
    Ok(())
}

impl Runner {
    async fn chat_pair(&self, cx: &mut AsyncApp, stage: &str) -> Result<()> {
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            self.update(cx, |v, _, cx| {
                v.scroll.scroll_to_end();
                cx.notify();
            })?;
            self.capture(cx, &format!("chat-{stage}{suffix}.png"))?;
            if stage == "discussion" {
                use crate::appearance::{select, Appearance};
                for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                    self.update(cx, |_, w, cx| select(theme, w, cx))?;
                    self.capture(cx, &format!("chat-break{suffix}-{name}.png"))?;
                    self.update(cx, |_, w, _| -> Result<()> {
                        let bounds = |id: &str| {
                            w.shot_element_bounds(id)
                                .with_context(|| format!("Missing {id}"))
                        };
                        let peek = bounds("chat-progress-peek")?;
                        let send = bounds("send")?;
                        ensure!(peek.top() > px(230.) && peek.bottom() <= send.top());
                        for id in [
                            "chat-break",
                            "chat-peek-quote",
                            "chat-peek-details",
                            "chat-peek-change",
                            "send",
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
                        Ok(())
                    })??;
                }
                self.update(cx, |_, w, cx| select(Appearance::Light, w, cx))?;
            }
        }
        Ok(())
    }

    pub(super) async fn verify_development_chat(
        &self,
        address: SocketAddr,
        language: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let mut data: std::collections::HashMap<String, Dialogue> = serde_json::from_str(
            include_str!("../../../../../tests/shots/fixtures/development-chat.json"),
        )?;
        let sample = data
            .remove(language)
            .context("Missing development dialogue")?;
        self.wait(cx, "initial tabs", |v| v.tabs_available())
            .await?;
        self.resize_scenario(cx, 1280., 960.).await?;
        self.focus_editor_window(cx).await?;
        self.update(cx, |v, w, cx| {
            v.load_threads(Some(sample.title.clone()), w, cx)
        })?;
        self.wait(cx, "ordinary conversation", |v| {
            v.transcript.is_some() && v.tabs_available() && v.watch.is_some()
        })
        .await?;
        let thread = self.update(cx, |v, _, _| v.selected.clone().unwrap())?;
        let input = self.update(cx, |v, _, _| v.drafts[&thread].input.clone())?;
        // Preview and dismiss before any work exists. It must not post,
        // open the Lounge, replace the editor or change a pre-existing draft.
        self.wait(cx, "empty work snapshot", |v| v.open_work.is_object())
            .await?;
        self.update(cx, |_, w, cx| {
            input.update(cx, |field, cx| {
                field.replace_all(sample.turns[0][0].clone(), w, cx)
            });
        })?;
        self.click(cx, "chat-break")?;
        self.wait_visible(cx, "chat-progress-peek").await?;
        self.assert_visible(cx, "chat-peek-quote", false)?;
        self.click(cx, "chat-break")?;
        ensure!(self.update(cx, |v, _, cx| v.drafts[&thread].input == input
            && input.read(cx).value().as_ref() == sample.turns[0][0].as_str()
            && v.work_jobs().is_empty()
            && v.todo_counts() == (0, 0))?);
        ensure!(posted_messages(address, &thread).await?.is_empty());
        let mut task_id = None;
        for (i, [message, answer]) in sample.turns.iter().enumerate() {
            if i == 5 {
                // Leave the caret in the middle of an unsent message, then
                // read an earlier reply while the worker finishes.
                let (thought, _) = message.split_once("\n> ").context("missing quote")?;
                self.update(cx, |_, w, cx| {
                    input.update(cx, |field, cx| {
                        field.replace_all(thought.to_string(), w, cx);
                        field.focus(w, cx);
                    })
                })?;
                // The first win went through normal Send with the peek closed.
                // Opening it is read-only, and only Quote inserts this snapshot.
                self.assert_visible(cx, "chat-progress-peek", false)?;
                self.click(cx, "chat-break")?;
                self.wait_visible(cx, "chat-peek-quote").await?;
                ensure!(
                    self.update(cx, |v, _, cx| input.read(cx).value().as_ref() == thought
                        && !v.research.active
                        && v.work_jobs().len() == 1)?
                );
                self.click(cx, "chat-peek-quote")?;
                ensure!(
                    self.update(cx, |_, _, cx| input.read(cx).value().as_ref()
                        == message.as_str())?,
                    "Only the visible worker update should enter the existing draft"
                );
                self.key(cx, "ctrl-z")?;
                ensure!(
                    self.update(cx, |_, _, cx| input.read(cx).value().as_ref() == thought)?,
                    "Undo must remove only the quote"
                );
                self.click(cx, "chat-peek-quote")?;
                self.key(cx, "ctrl-end")?;
                self.key(cx, "left")?;
                self.chat_pair(cx, "discussion").await?;
                self.update(cx, |v, _, cx| {
                    v.scroll.scroll_to(gpui_kit::ListOffset {
                        item_ix: 1,
                        offset_in_item: px(0.),
                    });
                    cx.notify();
                })?;
                self.wait_visible(cx, "conversation-row-1").await?;
                let (caret, anchor) = self.update(cx, |v, _, cx| {
                    (
                        input.read(cx).selected_range(),
                        v.scroll.logical_scroll_top(),
                    )
                })?;
                ensure!(anchor.item_ix == 1 && caret.start > 0 && caret.end < message.len());
                finish(address, &thread).await?;
                self.wait(cx, "report and desk reply", |v| {
                    v.todo_counts() == (0, 2)
                        && v.transcript.as_ref().is_some_and(|t| {
                            !t.active && t.lines.last().is_some_and(|l| l.text == sample.report)
                        })
                })
                .await?;
                self.wait_visible(cx, "conversation-row-1").await?;
                let index = self.update(cx, |v, w, cx| -> Result<usize> {
                    let t = v.transcript.as_ref().unwrap();
                    let draft = &v.drafts[&thread];
                    let field = input.read(cx);
                    ensure!(
                        v.selected.as_ref() == Some(&thread)
                            && v.tabs.len() == 1
                            && !v.research.active
                    );
                    ensure!(draft.input == input && draft.post.is_none() && v.can_send(draft));
                    ensure!(
                        field.value().as_ref() == message.as_str()
                            && field.selected_range() == caret
                    );
                    ensure!(field.focus_handle(cx).is_focused(w) && !w.has_active_dialog(cx));
                    ensure!(
                        v.scroll.logical_scroll_top() == anchor,
                        "completion moved the reader"
                    );
                    ensure!(t.report_evidence.len() == 1);
                    let (&index, refs) = t.report_evidence.iter().next().unwrap();
                    ensure!(t.lines[index].text.contains(&sample.summary));
                    ensure!(
                        refs.labels[0].contains("src/resolve.rs")
                            && refs.labels[1].contains("inner_wins")
                    );
                    ensure!(refs.labels[2].contains("resolver.log"));
                    Ok(index)
                })??;
                ensure!(posted_messages(address, &thread).await?.len() == 5);
                // Only scroll down and expand evidence after checking the
                // reader, composer and subscription stayed in place.
                self.update(cx, |v, _, cx| {
                    v.scroll.scroll_to_end();
                    cx.notify();
                })?;
                self.click(cx, "chat-peek-details")?;
                let toggle = format!("chat-evidence-toggle-{index}");
                self.wait_visible(cx, &toggle).await?;
                self.click(cx, &toggle)?;
                self.chat_pair(cx, "result").await?;
                ensure!(self.update(cx, |v, _, _| v
                    .transcript
                    .as_ref()
                    .unwrap()
                    .report_evidence[&index]
                    .expanded)?);
            } else {
                self.update(cx, |_, w, cx| {
                    input.update(cx, |field, cx| {
                        field.replace_all(message.clone(), w, cx);
                        field.focus(w, cx);
                    })
                })?;
            }
            self.click(cx, "send")?;
            let counts = [(0, 2), (0, 2), (0, 3), (1, 3), (1, 3), (0, 2), (1, 2)][i];
            self.wait(cx, &format!("development turn {i}"), |v| {
                v.todo_counts() == counts
                    && v.drafts[&thread].post.is_none()
                    && v.transcript.as_ref().is_some_and(|t| {
                        !t.active
                            && t.lines
                                .last()
                                .is_some_and(|l| l.role == Role::Reply && l.text == *answer)
                    })
            })
            .await?;
            self.update(cx, |v, _, _| -> Result<()> {
                ensure!(!v.research.active && v.selected.as_ref() == Some(&thread));
                let todos = v.open_work["todos"]
                    .as_array()
                    .context("missing chat TODOs")?;
                let task = todos.iter().find(|t| t["text"] == sample.task);
                match i {
                    2 => task_id = Some(task.context("missing task")?["id"].clone()),
                    3 | 4 => {
                        let t = task.context("missing linked task")?;
                        ensure!(Some(&t["id"]) == task_id.as_ref() && t["spec"] == sample.spec);
                        ensure!(t["state"] == "doing" && v.work_jobs().len() == 1);
                        if i == 4 {
                            ensure!(v
                                .transcript
                                .as_ref()
                                .unwrap()
                                .job_progress
                                .values()
                                .any(|job| job.milestone.as_ref() == Some(&sample.milestone)));
                        }
                    }
                    6 => {
                        ensure!(task.is_none() && v.work_jobs().len() == 1);
                        ensure!(
                            todos[0]["state"] == "doing" && v.drafts[&thread].progress.is_some()
                        );
                    }
                    _ => ensure!(task.is_none()),
                }
                Ok(())
            })??;
            if i == 3 {
                self.chat_pair(cx, "ready").await?;
            } else if i == 5 {
                self.chat_pair(cx, "continued").await?;
            }
        }
        ensure!(
            posted_messages(address, &thread).await? == sample.turns.map(|[message, _]| message)
        );
        self.chat_pair(cx, "resumed").await
    }
}
