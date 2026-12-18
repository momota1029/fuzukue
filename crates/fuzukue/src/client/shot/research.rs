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
        if std::env::var("FUZUKUE_SHOT_RESEARCH").as_deref() == Ok("parallel") {
            return self.verify_parallel_research(address, ja, cx).await;
        }
        let questions = if ja {
            [
                "開花日が早まったのは、山の北側と南側のどちらだろう？　\
                 観測した標高や調査日の違いを考慮して、過去の台帳と今年の記録を同じ地点ごとに比較できるかな？",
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
        let local = if ja {
            "開花の記録は両年で同じ地点を含む？"
        } else {
            "Which stations appear in both years?"
        };
        self.click(cx, "desk-new-note")?;
        let input = self.update(cx, |v, _, _| v.research.note_input().unwrap())?;
        self.update(cx, |_, w, cx| {
            input.update(cx, |i, cx| i.replace_all(local, w, cx))
        })?;
        self.wait(cx, "initial overview", |v| {
            v.research.overview_ready() && !v.fetching
        })
        .await?;
        ensure!(self.update(cx, |v, w, cx| v.threads.is_empty()
            && input.read(cx).focus_handle(cx).is_focused(w))?);
        self.click(cx, "note-keep")?;
        self.wait_visible(cx, "note-0").await?;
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
        // Leave room for the full multiline report above its review button.
        self.resize_scenario(cx, 1280., 1550.).await?;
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
        self.resize_scenario(cx, 1280., 1150.).await?;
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
        self.click(cx, "title-add")?;
        self.click(cx, "open-research")?;
        self.click(cx, "note-0")?;
        self.wait(cx, "local question restored", |v| {
            !v.fetching && v.research.overview_ready()
        })
        .await?;
        let input = self.update(cx, |v, _, _| v.research.note_input().unwrap())?;
        ensure!(self.update(cx, |_, _, cx| input.read(cx).value().to_string() == local)?);
        self.click(cx, "note-create")?;
        self.wait(cx, "chosen new destination", |v| {
            v.research.note_target().is_some() && v.tabs_available()
        })
        .await?;
        let created = self.update(cx, |v, _, _| v.research.note_target().unwrap().to_owned())?;
        ensure!(created != thread && created != other);
        self.capture(cx, "desk-local.png")?;
        self.click(cx, "note-assign")?;
        self.wait(cx, "transferred draft", |v| {
            v.research.ready() && v.research.inputs().is_some()
        })
        .await?;
        self.click(cx, "research-save")?;
        self.wait(cx, "scoped question", |v| {
            v.research.ready() && v.research.question(local).is_some()
        })
        .await?;
        let key = self.update(cx, |v, _, _| {
            v.research.question(local).unwrap().question_id.clone()
        })?;
        self.click(cx, &format!("research-preview-{key}"))?;
        ensure!(posted_messages(address, &created).await?.is_empty());
        self.capture(cx, "desk-local-preview.png")?;
        self.click(cx, "research-send")?;
        self.wait(cx, "one explicit post", |v| {
            v.research.ready() && v.research.snapshot(&key).is_some()
        })
        .await?;
        self.click(cx, "desk-back")?;
        self.wait(cx, "cross-chat progress and outcome", |v| {
            let rows = v.research.overview_rows();
            v.research.overview_ready()
                && rows.len() == 4
                && rows
                    .iter()
                    .any(|r| r.thread_id == created && r.activity.running == 1)
                && rows
                    .iter()
                    .any(|r| r.thread_id == thread && r.activity.results == 1)
                && rows
                    .iter()
                    .any(|r| r.thread_id == thread && r.activity.waiting == 1)
        })
        .await?;
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, window, cx| select(theme, window, cx))?;
                self.capture(cx, &format!("desk-overview{suffix}-{name}.png"))?;
                self.update(cx, |_, window, _| {
                    let bounds = |id: &str| {
                        window
                            .shot_element_bounds(id)
                            .with_context(|| format!("Missing {id}"))
                    };
                    let mut bottom = bounds("overview-chat")?.bottom();
                    for i in 0..4 {
                        let row = bounds(&format!("overview-row-{i}"))?;
                        let open = bounds(&format!("overview-open-{i}"))?;
                        let menu = bounds(&format!("overview-move-{i}"))?;
                        ensure!(row.top() >= bottom);
                        ensure!(row.top() <= open.top() && open.bottom() <= row.bottom());
                        ensure!(open.right() <= menu.left() && menu.right() <= row.right());
                        bottom = row.bottom();
                    }
                    ensure!(bottom <= bounds("overview-refresh")?.top());
                    Ok::<_, anyhow::Error>(())
                })??;
            }
        }
        self.click(cx, "overview-active")?;
        self.wait_visible(cx, "overview-open-1").await?;
        self.assert_visible(cx, "overview-open-2", false)?;
        self.click(cx, "overview-results")?;
        self.wait_visible(cx, "overview-result-0").await?;
        self.click(cx, "overview-move-0")?;
        self.wait_visible(cx, "desk-loose").await?;
        self.key(cx, "escape")?;
        self.click(cx, "overview-open-0")?;
        self.wait(cx, "original question and full report", |v| {
            v.research.ready()
                && v.research
                    .question(questions[0])
                    .is_some_and(|q| q.question_id == ids[0])
                && v.research.snapshot(&ids[0]).as_ref() == Some(&first)
        })
        .await?;
        self.click(cx, "desk-back")?;
        self.wait_visible(cx, "overview-result-0").await?;
        self.click(cx, "overview-result-0")?;
        self.wait(cx, "overview result in original chat", |v| {
            v.selected.as_ref() == Some(&thread) && v.transcript.is_some()
        })
        .await?;
        ensure!(posted_messages(address, &thread).await? == questions);
        ensure!(posted_messages(address, &other).await?.is_empty());
        ensure!(posted_messages(address, &created).await? == [local]);
        Ok(())
    }
}

impl Runner {
    // Only the private document directory created by scripts/shot.sh.
    async fn verification_source(
        &self,
        address: SocketAddr,
        project: &str,
        paper: bool,
        grouped: bool,
        cx: &mut AsyncApp,
    ) -> Result<String> {
        use super::{wire, Request, Response};
        use crate::{document_content::DocumentFile, research::Resource};
        use fuzukue_server_protocol::DocumentLocator;
        use std::io::Write as _;

        let root = std::path::PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        let (file, selection) = if grouped {
            // Use the exact Files entry the user pinned, including the original root.
            self.group_source(cx, &root, paper)?
        } else {
            let (ext, passage) = if paper {
                ("tex", r"Lemma 3. $V_n \leq 2/n$.")
            } else {
                ("md", "Resolve the nearest binding in nested scopes.")
            };
            let name = format!("{project}.{ext}");
            std::fs::File::create_new(root.join(&name))?.write_all(passage.as_bytes())?;
            let file = DocumentFile::resolve(
                address,
                DocumentLocator {
                    toryo_id: "fixture-toryo".into(),
                    root_id: "documents".into(),
                    relative_path: name,
                },
            )
            .await?;
            (file, 0..passage.len())
        };
        let source = file.id.clone();
        ensure!(matches!(
            wire::command(
                address,
                &Request::RecordDocumentPreview {
                    document_id: source.clone()
                }
            )
            .await?,
            Response::DocumentPreviewRecorded
        ));
        self.click(cx, "source-add")?;
        self.wait_visible(cx, "source-file-0").await?;
        self.click(cx, "source-file-0")?;
        self.wait_visible(cx, "source-text-reader").await?;
        self.update(cx, |v, _, cx| {
            let sheet = v.research.sheet.as_ref().unwrap().upgrade().unwrap();
            let editor = sheet.read(cx).text().unwrap();
            editor.update(cx, |input, cx| {
                input.set_selected_range_with_direction(selection, true, cx)
            });
        })?;
        self.click(cx, "source-text")?;
        self.wait_visible(cx, "source-remove-0").await?;
        self.update(cx, |v, w, cx| {
            v.set_desk_pin(Resource::File { file }, true, w, cx)
        })?;
        Ok(source)
    }

    // Two invented workflows on the loopback fixture only.
    async fn verify_parallel_research(
        &self,
        address: SocketAddr,
        ja: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let prefix = if ja {
            "検証結果の再確認"
        } else {
            "Verification review"
        };
        let projects = ["Yulang", "mm-CLT"];
        let navigation = std::env::var_os("FUZUKUE_SHOT_NAVIGATION").is_some();
        if navigation && std::env::var("FUZUKUE_SHOT_GROUPS").as_deref() == Ok("return") {
            return self.rediscover_work(address, cx).await;
        }
        let questions = if ja {
            [
                [
                    "Yulang の名前解決テストは通る？",
                    "Yulang の内側の変数が優先される？",
                ],
                [
                    "mm-CLT の補題 3 の上界は正しい？",
                    "mm-CLT の剰余項は消える？",
                ],
            ]
        } else {
            [
                [
                    "Does Yulang pass the resolver tests?",
                    "Does Yulang prefer the inner binding?",
                ],
                [
                    "Does the mm-CLT bound in Lemma 3 hold?",
                    "Does the mm-CLT remainder vanish?",
                ],
            ]
        };
        self.click(cx, "title-add")?;
        self.click(cx, "open-research")?;
        let groups = std::env::var("FUZUKUE_SHOT_GROUPS").ok();
        if let Some(stage) = groups.as_deref() {
            self.wait_visible(cx, "desk-heading").await?;
            if stage == "return" {
                return self.return_to_groups(address, cx).await;
            }
            self.start_groups(cx).await?;
        }
        self.click(cx, "desk-questions")?;
        self.wait(cx, "empty board", |v| !v.fetching && v.tabs_available())
            .await?;
        let mut chats = Vec::new();
        for project in projects {
            let title = format!("{prefix} · {project}");
            self.update(cx, |v, w, cx| {
                v.load_threads_for(Some(title.clone()), true, w, cx)
            })?;
            self.wait(cx, "created synthetic destination", |v| {
                !v.fetching && v.research.ready() && v.threads.iter().any(|t| t.title == title)
            })
            .await?;
            chats.push(self.update(cx, |v, _, _| {
                v.threads
                    .iter()
                    .find(|t| t.title == title)
                    .unwrap()
                    .id
                    .clone()
            })?);
        }
        ensure!(chats[0] != chats[1]);
        let mut originals = Vec::new();
        let mut sources = Vec::new();
        // Interleave the requests. Both initial workers must still be running
        // when the first follow-up arrives.
        for round in 0..2 {
            for (i, chat) in chats.iter().enumerate() {
                self.update(cx, |v, w, cx| v.research_thread(chat.clone(), w, cx))?;
                self.wait(cx, "selected board", |v| v.research.ready())
                    .await?;
                let text = questions[i][round];
                self.click(cx, "research-new")?;
                let input = self.update(cx, |v, _, _| v.research.inputs().unwrap()[0].clone())?;
                self.update(cx, |_, w, cx| {
                    input.update(cx, |state, cx| state.replace_all(text, w, cx))
                })?;
                if round == 0 {
                    sources.push(
                        self.verification_source(
                            address,
                            projects[i],
                            i == 1,
                            groups.is_some(),
                            cx,
                        )
                        .await?,
                    );
                }
                self.click(cx, "research-save")?;
                self.wait(cx, "saved verification question", |v| {
                    v.research.ready() && v.research.question(text).is_some()
                })
                .await?;
                let id = self.update(cx, |v, _, _| {
                    v.research.question(text).unwrap().question_id.clone()
                })?;
                self.click(cx, &format!("research-preview-{id}"))?;
                ensure!(posted_messages(address, chat).await? == questions[i][..round]);
                self.click(cx, "research-send")?;
                self.wait(cx, "independent worker", |v| {
                    v.research.ready()
                        && v.research
                            .snapshot(&id)
                            .is_some_and(|s| s.0 == "research-working")
                })
                .await?;
                if round == 0 {
                    originals.push(id);
                }
            }
            if groups.is_some() && round == 0 {
                self.click(cx, "desk-back")?;
                self.wait(cx, "two active questions before follow-ups", |v| {
                    v.research.overview_ready() && v.research.overview_rows().len() == 2
                })
                .await?;
                self.pin_working_questions(cx, &chats).await?;
                if navigation {
                    return self.verify_navigation(address, &chats, cx).await;
                }
                self.click(cx, "desk-questions")?;
            }
        }
        if std::env::var_os("FUZUKUE_SHOT_BREAK").is_some() {
            return self.verify_break(address, &chats, [&questions[0][1], &questions[1][1]], ja, cx).await;
        }
        self.click(cx, "desk-back")?;
        self.wait(cx, "two concurrent checks and two results", |v| {
            let rows = v.research.overview_rows();
            v.research.overview_ready()
                && rows.len() == 4
                && chats.iter().enumerate().all(|(i, chat)| {
                    rows.iter().any(|r| {
                        &r.thread_id == chat && r.activity.running == 1 && r.text == questions[i][1]
                    }) && rows.iter().any(|r| {
                        &r.thread_id == chat
                            && r.question_id == originals[i]
                            && r.sources.as_slice() == std::slice::from_ref(&sources[i])
                            && r.activity.results == 1
                            && r.activity.evidence == 1
                    })
                })
        })
        .await?;
        if groups.is_some() {
            return self.arrange_groups(cx, &chats).await;
        }
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, w, cx| select(theme, w, cx))?;
                self.capture(cx, &format!("parallel{suffix}-{name}.png"))?;
            }
        }
        self.resize_scenario(cx, 1280., 1060.).await?;
        self.click(cx, "overview-active")?;
        self.wait_visible(cx, "overview-open-1").await?;
        self.assert_visible(cx, "overview-result-0", false)?;
        self.click(cx, "overview-results")?;
        self.wait_visible(cx, "overview-evidence-1").await?;
        self.assert_visible(cx, "overview-open-2", false)?;
        for (i, chat) in chats.iter().enumerate() {
            let id = &originals[i];
            let (index, artifact, summary) = self.update(cx, |v, _, _| {
                let (index, row) = v
                    .research
                    .overview_rows()
                    .iter()
                    .filter(|r| r.activity.results > 0)
                    .enumerate()
                    .find(|(_, r)| &r.thread_id == chat && &r.question_id == id)
                    .unwrap();
                (
                    index,
                    row.activity.last_result.as_ref().unwrap().1.clone(),
                    row.activity.outcome.clone(),
                )
            })?;
            ensure!(summary.contains(["18", "3"][i]));
            self.click(cx, &format!("overview-evidence-{index}"))?;
            self.wait(cx, "original worker evidence", |v| {
                v.research.ready()
                    && v.research
                        .shown_evidence(chat, id)
                        .is_some_and(|(_, check)| check == ["resolver-suite", "lemma-3-bound"][i])
            })
            .await?;
            let cursor =
                self.update(cx, |v, _, _| v.research.shown_evidence(chat, id).unwrap().0)?;
            let button = format!("verify-evidence-{chat}-{id}-{cursor}-0");
            self.wait_visible(cx, &button).await?;
            self.capture(cx, &format!("parallel-report-{i}.png"))?;
            self.click(cx, &button)?;
            self.click(cx, "desk-back")?;
            self.wait(cx, "back to results", |v| {
                v.research.overview_ready() && v.tabs_available()
            })
            .await?;
            self.click(cx, &format!("overview-result-{index}"))?;
            self.wait(cx, "correct result and handoff", |v| {
                v.selected.as_ref() == Some(chat)
                    && v.research.jump.is_none()
                    && v.transcript.is_some()
                    && v.results
                        .get(&(chat.clone(), artifact.clone()))
                        .is_some_and(|content| content.contains(&summary))
            })
            .await?;
            self.wait_visible(cx, "work-result").await?;
            self.wait_visible(cx, "work-result-chat").await?;
            self.capture(cx, &format!("parallel-result-{i}.png"))?;
            self.click(cx, "research-tab")?;
            self.wait(cx, "overview restored", |v| {
                v.research.active && v.research.overview_ready() && v.tabs_available()
            })
            .await?;
        }
        for (i, chat) in chats.iter().enumerate() {
            ensure!(posted_messages(address, chat).await? == questions[i]);
        }
        Ok(())
    }
}
