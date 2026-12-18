//! Multiple real launches, one temporary profile. Only the second question comes
//! from the synthetic peer. The proof sends from the manuscript, the survey
//! from the desk. Both paths recover a lost receipt and return the next day.
use super::*;
use crate::{
    appearance::{select, Appearance},
    document_content::DocumentFile,
    research::transport,
};
use fuzukue_server_protocol::{
    research_desk::{QuestionContent, ResearchAction as Action, ResearchQuestion},
    DocumentLocator,
};
use std::fs;
use sudare_gpui::SourceRange;

#[derive(serde::Deserialize)]
struct Sample<'a> {
    title: &'a str,
    proof: String,
    order: &'a str,
    sign: &'a str,
    revision: &'a str,
    survey: String,
    slope: &'a str,
    elevation: &'a str,
    advance: &'a str,
    index: &'a str,
}

struct Day<'a> {
    path: &'a str,
    proof: bool,
    sample: Sample<'static>,
    file: PathBuf,
    quote: &'static str,
    question: &'static str,
    point: &'static str,
}

impl<'a> Day<'a> {
    fn new(path: &'a str, locale: &str) -> Result<Self> {
        ensure!(matches!(path, "proof" | "explore"));
        let proof = path == "proof";
        let root = PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?);
        let mut samples: std::collections::HashMap<&str, Sample<'_>> = serde_json::from_str(
            include_str!("../../../../../tests/shots/fixtures/research-day.json"),
        )?;
        let sample = samples
            .remove(locale)
            .context("Missing research day locale")?;
        Ok(Self {
            path,
            proof,
            question: if proof { sample.order } else { sample.slope },
            point: if proof { sample.sign } else { sample.elevation },
            sample,
            file: root.join(if proof { "proof.tex" } else { "survey.txt" }),
            quote: if proof {
                r"\[R(h) = h^2 + h^3 \qquad (10)\]"
            } else {
                "N12   −4 d     S12   −1 d"
            },
        })
    }

    fn message(&self) -> String {
        if self.proof {
            format!("{}\n\n```tex\n{}\n```", self.question, self.quote)
        } else {
            self.question.into()
        }
    }

    async fn fixture(&self, address: SocketAddr) -> Result<DocumentFile> {
        fs::write(
            &self.file,
            if self.proof {
                &self.sample.proof
            } else {
                &self.sample.survey
            },
        )?;
        DocumentFile::resolve(
            address,
            DocumentLocator {
                toryo_id: "fixture-toryo".into(),
                root_id: "documents".into(),
                relative_path: self.file.file_name().unwrap().to_str().unwrap().into(),
            },
        )
        .await
    }

    fn range(&self) -> Result<std::ops::Range<usize>> {
        let start = fs::read_to_string(&self.file)?
            .rfind(self.quote)
            .context("Missing passage")?;
        Ok(start..start + self.quote.len())
    }

    async fn index_work(&self, address: SocketAddr, thread: &str) -> Result<()> {
        let save = Action::Save {
            question_id: "index".into(),
            expected_revision: 0,
            content: QuestionContent {
                text: self.sample.index.into(),
                sources: vec![],
                open_points: vec![],
                reviewed_through: 0,
                archived: false,
            },
        };
        ensure!(matches!(
            transport::write(address, thread, save).await,
            Ok(Response::ResearchQuestionSaved { revision: 1, .. })
        ));
        let post = Action::Post {
            question_id: "index".into(),
            expected_revision: 1,
            client_request_id: "peer-index".into(),
            text: self.sample.index.into(),
            attachment_ids: vec![],
        };
        ensure!(matches!(
            transport::write(address, thread, post).await,
            Ok(Response::Accepted { .. })
        ));
        Ok(())
    }
}

impl Runner {
    // Send and the reference underneath it can occupy the same coordinates.
    // Move away before awaiting the receipt or a delayed tooltip can obscure
    // the disconnected card, even after the window changes width.
    fn leave_desk_controls(&self, cx: &mut AsyncApp) -> Result<()> {
        cx.update_window(self.handle, |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_event(
                PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: gpui_kit::point(px(2.), px(2.)),
                    ..Default::default()
                }),
                cx,
            );
        })?;
        Ok(())
    }

    async fn day_shots(
        &self,
        cx: &mut AsyncApp,
        day: &Day<'_>,
        stage: &str,
        action: &str,
    ) -> Result<()> {
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 960.).await?;
            // The original message now includes the exact TeX block. On a
            // narrow screen the result can be below the first viewport.
            if matches!(stage, "index" | "morning") {
                let area = self.update(cx, |v, _, _| {
                    format!("research-{}-resume-false-", v.threads[0].id)
                })?;
                self.scroll_area_to(cx, &area, &[action])?;
            }
            self.leave_desk_controls(cx)?;
            for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, w, cx| select(theme, w, cx))?;
                self.capture(cx, &format!("{}-{stage}{suffix}-{name}.png", day.path))?;
                self.update(cx, |_, w, _| {
                    if !day.proof && matches!(stage, "entry" | "return") {
                        let privacy = w
                            .shot_element_bounds("source-privacy")
                            .context("Missing disclosure")?;
                        ensure!(privacy.right() <= w.viewport_size().width);
                        if width == 420. {
                            ensure!(
                                privacy.size.height > px(22.),
                                "Source disclosure did not wrap"
                            );
                        }
                    }
                    let b = w
                        .shot_element_bounds(action)
                        .with_context(|| format!("Missing {action} at {stage}"))?;
                    ensure!(
                        b.left() >= px(0.)
                            && b.top() >= px(0.)
                            && b.right() <= w.viewport_size().width
                            && b.bottom() <= w.viewport_size().height,
                        "{stage}: {action} outside viewport at {b:?}"
                    );
                    Ok::<_, anyhow::Error>(())
                })??;
            }
        }
        self.resize_scenario(cx, 1280., 960.).await
    }

    pub(super) async fn verify_research_day(
        &self,
        address: SocketAddr,
        path: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let day = Day::new(path, self.update(cx, |v, _, _| v.locale.tag())?)?;
        self.wait(cx, "initial tabs", |v| v.tabs_available() && !v.fetching)
            .await?;
        self.resize_scenario(cx, 1280., 960.).await?;
        self.focus_editor_window(cx).await?;
        if std::env::var_os("FUZUKUE_SHOT_DESK_MORNING").is_some() {
            return self.research_morning(address, &day, cx).await;
        }
        let reconnect = std::env::var_os("FUZUKUE_SHOT_DESK_RECONNECT").is_some();
        if !reconnect {
            ensure!(self.update(cx, |v, _, _| v.tabs.is_empty() && v.threads.is_empty())?);
        }
        if day.proof && !reconnect {
            let file = day.fixture(address).await?;
            let title = day.sample.title;
            self.update(cx, |v, w, cx| v.load_threads(Some(title.into()), w, cx))?;
            self.wait(cx, "proof chat", |v| {
                v.transcript.is_some() && v.tabs_available()
            })
            .await?;
            self.update(cx, |v, w, cx| v.open_chat_document(file.id, w, cx))?;
            self.wait_visible(cx, "document-tex-preview").await?;
            let manuscript = self.update(cx, |v, _, cx| {
                v.active_document()
                    .unwrap()
                    .unwrap()
                    .read(cx)
                    .shot_manuscript()
                    .unwrap()
            })?;
            let range = day.range()?;
            ensure!(self.update(cx, |_, w, cx| manuscript.update(cx, |m, cx| {
                m.reveal_selection(SourceRange::new(range.start, range.end), w, cx)
            }))?);
            self.wait_visible(cx, "manuscript-comment").await?;
            self.click(cx, "manuscript-comment")?;
            self.paste_editor(cx, day.question)?;
            self.day_shots(cx, &day, "entry", "question-ask").await?;
            self.click(cx, "question-ask")?;
            self.day_shots(cx, &day, "preview", "question-send").await?;
            let thread = self.update(cx, |v, _, _| v.threads[0].id.clone())?;
            ensure!(posted_messages(address, &thread).await?.is_empty());
            let message = day.message();
            ensure!(self.update(cx, |v, _, _| v
                .manuscript_comments
                .values()
                .any(|s| s.shot_preview() == Some((message.as_str(), true))))?);
            self.click(cx, "question-send")?;
            self.leave_desk_controls(cx)?;
            self.wait(cx, "editor post receipt lost after admission", |v| {
                v.manuscript_comments.values().any(|s| {
                    !s.sending
                        && s.shot_link().is_some_and(|(dest, id, ok, text)| {
                            ok && dest == thread
                                && text == day.quote
                                && v.research.disconnected_with_post(&id)
                        })
                })
            })
            .await?;
            ensure!(posted_messages(address, &thread).await? == [message]);
            ensure!(
                self.update(cx, |v, w, cx| {
                    let m = manuscript.read(cx);
                    !v.research.active
                        && m.focus_handle(cx).is_focused(w)
                        && m.selection().range().slice(m.source()) == Some(day.quote)
                })?,
                "Send lost the selection or moved focus away from the proof"
            );
            self.day_shots(cx, &day, "offline", "question-refresh")
                .await?;
            return Ok(());
        }
        if day.proof {
            self.wait(cx, "restored proof chat", |v| {
                v.threads.len() == 1 && v.tabs_available()
            })
            .await?;
            let thread = self.update(cx, |v, w, cx| {
                if let Some(index) = v.tabs.iter().position(|t| {
                    t.document
                        .as_ref()
                        .is_some_and(|d| d.locator.relative_path == "proof.tex")
                }) {
                    v.focus_tab(index, w, cx);
                }
                v.threads[0].id.clone()
            })?;
            self.wait_visible(cx, "manuscript-questions").await?;
            self.click(cx, "manuscript-questions")?;
            self.wait(cx, "frozen post survived restart", |v| {
                v.manuscript_comments.values().any(|s| {
                    s.shot_link().is_some_and(|(_, id, ok, _)| {
                        ok && v.research.disconnected_with_post(&id)
                            && v.research.linked(&thread, &id).pending.is_some_and(|p| {
                                p.manuscript && p.text == day.message() && p.accepted.is_none()
                            })
                    })
                })
            })
            .await?;
            ensure!(posted_messages(address, &thread).await? == [day.message()]);
            fs::remove_file(
                PathBuf::from(std::env::var("FUZUKUE_SHOT_DESK_CONTROL")?).join("offline"),
            )?;
            self.click(cx, "question-refresh")?;
            self.wait(cx, "recover original post from the margin", |v| {
                v.tabs_available()
                    && v.manuscript_comments.values().any(|s| {
                        s.shot_link().is_some_and(|(_, id, _, _)| {
                            let linked = v.research.linked(&thread, &id);
                            linked.pending.is_none() && linked.status == "research-working"
                        })
                    })
            })
            .await?;
            self.assert_visible(cx, "question-ask", false)?;
            self.click(cx, "question-open")?;
            self.wait(cx, "linked desk", |v| {
                v.research.active && v.research.ready()
            })
            .await?;
            let id = self.update(cx, |v, _, _| {
                v.research
                    .question(day.question)
                    .unwrap()
                    .question_id
                    .clone()
            })?;
            self.click(cx, &format!("research-edit-{id}"))?;
        } else {
            // A recent field log is available, with no manuscript tab or chat.
            let file = day.fixture(address).await?;
            ensure!(matches!(
                wire::command(
                    address,
                    &Request::RecordDocumentPreview {
                        document_id: file.id
                    }
                )
                .await?,
                Response::DocumentPreviewRecorded
            ));
            self.click(cx, "title-add")?;
            self.click(cx, "open-research")?;
            self.wait(cx, "empty desk loaded", |v| {
                v.research.active && v.tabs_available()
            })
            .await?;
            self.click(cx, "research-create")?;
            self.wait(cx, "first desk conversation", |v| {
                v.research.ready() && v.tabs_available()
            })
            .await?;
            self.click(cx, "research-new")?;
            self.paste_editor(cx, day.question)?;
        }
        let fields = self
            .update(cx, |v, _, _| v.research.inputs())?
            .context("Missing question draft")?;
        self.update(cx, |_, w, cx| {
            fields[1].update(cx, |input, cx| input.replace_all(day.point, w, cx))
        })?;
        if !day.proof {
            self.day_shots(cx, &day, "entry", "source-add").await?;
            self.link_log(&day, cx).await?;
            ensure!(self.update(cx, |_, w, cx| fields[0]
                .read(cx)
                .focus_handle(cx)
                .is_focused(w))?);
        }
        self.click(cx, "research-save")?;
        self.wait(cx, "question and private point saved", |v| {
            v.research.ready()
                && v.research
                    .question(day.question)
                    .is_some_and(|q| q.content.open_points == [day.point])
        })
        .await?;
        let (thread, q) = self.update(cx, |v, _, _| {
            (
                v.threads[0].id.clone(),
                v.research.question(day.question).unwrap().clone(),
            )
        })?;
        let id = &q.question_id;
        ensure!(
            q.content.sources.len() == 1
                && q.content.sources[0].scope() == thread
                && q.content.sources[0].utf8_selection(&fs::read(&day.file)?) == Some(day.quote)
        );
        if day.proof {
            ensure!(self.update(cx, |v, _, _| v.research.snapshot(id).is_some())?);
            self.click(cx, "research-resume")?;
        } else {
            self.click(cx, &format!("research-preview-{id}"))?;
            self.day_shots(cx, &day, "preview", "research-send").await?;
            ensure!(posted_messages(address, &thread).await?.is_empty());
            let offline =
                PathBuf::from(std::env::var("FUZUKUE_SHOT_DESK_CONTROL")?).join("offline");
            self.click(cx, "research-send")?;
            self.leave_desk_controls(cx)?;
            self.wait(cx, "lost post receipt and blocked refresh", |v| {
                v.research.disconnected_with_post(id)
            })
            .await?;
            ensure!(posted_messages(address, &thread).await? == [day.question]);
            self.day_shots(cx, &day, "offline", "research-refresh")
                .await?;
            self.click(cx, "research-resume")?;
            self.wait(cx, "offline Resume", |v| {
                v.research.disconnected_with_post(id)
            })
            .await?;
            self.assert_visible(cx, &format!("resume-details-{id}"), false)?;
            fs::remove_file(offline)?;
            self.click(cx, "research-refresh")?;
            self.wait(cx, "receipt reconciled without retry", |v| {
                v.research.ready() && v.research.snapshot(id).is_some()
            })
            .await?;
        }
        day.index_work(address, &thread).await?;
        self.click(cx, "research-refresh")?;
        self.wait(cx, "separate index result", |v| {
            v.research.ready() && v.research.snapshot("index").is_some()
        })
        .await?;
        let (main, index) = self.update(cx, |v, _, _| {
            (
                v.research.snapshot(id).unwrap(),
                v.research.snapshot("index").unwrap(),
            )
        })?;
        ensure!(
            main.0 == "research-working"
                && main.2 == 1
                && main.3.is_empty()
                && index.0 == "research-complete"
                && index.2 > main.2
                && index.3.len() == 1
        );
        let source = format!("source-resume-{id}-0");
        self.day_shots(cx, &day, "working", &source).await?;
        let other_result = format!("resume-result-index-{}", index.3[0].0);
        self.day_shots(cx, &day, "index", &other_result).await?;
        self.scroll_area_to(cx, &format!("research-{thread}-resume-false-"), &[&source])?;
        self.inspect_day_source(&day, &source, true, cx).await?;
        ensure!(
            posted_messages(address, &thread).await? == [day.message(), day.sample.index.into()]
        );
        Ok(())
    }

    async fn link_log(&self, day: &Day<'_>, cx: &mut AsyncApp) -> Result<()> {
        self.click(cx, "source-add")?;
        self.wait_visible(cx, "source-file-0").await?;
        self.click(cx, "source-file-0")?;
        self.wait_visible(cx, "source-text-reader").await?;
        let range = day.range()?;
        self.update(cx, |v, _, cx| {
            let sheet = v.research.sheet.as_ref().unwrap().upgrade().unwrap();
            let input = sheet.read(cx).text().unwrap();
            input.update(cx, |i, cx| {
                i.set_selected_range_with_direction(range, true, cx)
            });
        })?;
        self.click(cx, "source-text")?;
        self.wait_visible(cx, "source-remove-0").await
    }

    async fn inspect_day_source(
        &self,
        day: &Day<'_>,
        button: &str,
        shots: bool,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.click(cx, button)?;
        self.wait_visible(cx, "source-text-reader").await?;
        let range = day.range()?;
        ensure!(
            self.update(cx, |v, _, cx| {
                let sheet = v.research.sheet.as_ref().unwrap().upgrade().unwrap();
                let text = sheet.read(cx).text().unwrap();
                text.read(cx).selected_range() == range
                    && text.read(cx).selected_value().as_ref() == day.quote
            })?,
            "Wrong occurrence or edition"
        );
        if shots {
            self.day_shots(cx, day, "source", "source-back").await?;
        }
        self.click(cx, "source-back")?;
        self.wait_visible(cx, button).await
    }

    async fn research_morning(
        &self,
        address: SocketAddr,
        day: &Day<'_>,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.wait(cx, "reopened chat", |v| {
            v.threads.len() == 1 && v.tabs_available()
        })
        .await?;
        ensure!(self.update(cx, |v, _, _| !v.research.open && !v.research.active)?);
        self.click(cx, "title-add")?;
        self.click(cx, "open-research")?;
        self.wait(cx, "desk reloaded", |v| v.research.ready())
            .await?;
        self.click(cx, "research-resume")?;
        self.wait(cx, "overnight report", |v| {
            v.research.ready() && v.research.question(day.question).is_some()
        })
        .await?;
        let (thread, q) = self.update(cx, |v, _, _| {
            (
                v.threads[0].id.clone(),
                v.research.question(day.question).unwrap().clone(),
            )
        })?;
        let id = &q.question_id;
        let (main, index) = self.update(cx, |v, _, _| {
            (
                v.research.snapshot(id).unwrap(),
                v.research.snapshot("index").unwrap(),
            )
        })?;
        ensure!(
            q.content.open_points == [day.point]
                && q.content.reviewed_through == 0
                && !q.content.archived
        );
        ensure!(
            main.0 == "research-complete"
                && main.2 == 1
                && main.3.len() == 1
                && main.1.contains(if day.proof {
                    "1 + h"
                } else {
                    day.sample.advance
                })
                && index.3.len() == 1
                && main.3[0].1 != index.3[0].1
        );
        let (event, result) = &main.3[0];
        let button = format!("resume-result-{id}-{event}");
        self.assert_visible(cx, &format!("resume-last-{id}-0"), true)?;
        self.day_shots(cx, day, "morning", &button).await?;
        let source = format!("source-resume-{id}-0");
        let area = format!("research-{thread}-resume-false-");
        self.scroll_area_to(cx, &area, &[&source])?;
        self.inspect_day_source(day, &source, false, cx).await?;
        self.scroll_area_to(cx, &area, &[&button])?;
        self.click(cx, &button)?;
        self.wait(cx, "exact linked artifact and original post", |v| {
            v.selected.as_ref() == Some(&thread)
                && v.research.jump.is_none()
                && v.results
                    .get(&(thread.clone(), result.clone()))
                    .is_some_and(|s| s.contains(&main.1))
                && v.transcript.as_ref().is_some_and(|t| {
                    t.lines.iter().any(|l| {
                        l.cursor == 1 && l.text == day.message() && l.attachments.is_empty()
                    })
                })
        })
        .await?;
        self.click(cx, "research-tab")?;
        self.wait(cx, "resume after result", |v| {
            v.research.active && v.research.ready() && v.tabs_available()
        })
        .await?;
        self.wait_visible(cx, &source).await?;
        if day.proof {
            self.return_to_proof(day, &q, cx).await?;
        } else {
            // Leave the selected bytes unchanged. A change elsewhere is enough.
            let saved = fs::read_to_string(&day.file)?;
            fs::write(&day.file, format!("Edition 2\r\n{saved}"))?;
            self.changed_day_source(day, &source, cx).await?;
            self.click(cx, &format!("resume-edit-{id}"))?;
            self.click(cx, "source-remove-0")?;
            self.link_log(day, cx).await?;
            self.click(cx, "research-save")?;
            self.wait(cx, "explicit replacement only", |v| {
                v.research.ready()
                    && v.research.question(day.question).is_some_and(|updated| {
                        updated.revision == q.revision + 1
                            && updated.content.sources != q.content.sources
                    })
            })
            .await?;
            self.inspect_day_source(day, &format!("source-desk-{id}-0"), false, cx)
                .await?;
            self.click(cx, &format!("research-edit-{id}"))?;
            let draft = self.update(cx, |v, _, _| v.research.inputs().unwrap()[0].clone())?;
            self.click(cx, "research-resume")?;
            self.click(cx, "resume-draft")?;
            ensure!(
                self.update(cx, |v, w, cx| v.tabs.iter().all(|t| t.document.is_none())
                    && draft.read(cx).focus_handle(cx).is_focused(w)
                    && draft.read(cx).value().as_ref() == day.question)?,
                "Continue draft did not restore typing focus"
            );
            self.day_shots(cx, day, "return", "research-save").await?;
        }
        let response = transport::write(
            address,
            &thread,
            Action::Get {
                question_id: id.clone(),
                after: 0,
            },
        )
        .await;
        let Ok(Response::ResearchQuestion {
            question, events, ..
        }) = response
        else {
            bail!("Missing question")
        };
        ensure!(
            question.content.reviewed_through == 0
                && !question.content.archived
                && question.content.open_points == [day.point]
                && question.latest_cursor == q.latest_cursor
                && events.iter().all(|e| e.handoff_cursor == 1)
                && (!day.proof || question.content.sources == q.content.sources)
        );
        ensure!(
            posted_messages(address, &thread).await? == [day.message(), day.sample.index.into()]
        );
        Ok(())
    }

    async fn changed_day_source(
        &self,
        day: &Day<'_>,
        button: &str,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        self.click(cx, button)?;
        self.wait_visible(cx, "research-source-changed").await?;
        self.assert_visible(cx, "source-text-reader", false)?;
        self.day_shots(cx, day, "changed", "source-back").await?;
        self.click(cx, "source-back")
    }

    async fn return_to_proof(
        &self,
        day: &Day<'_>,
        q: &ResearchQuestion,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let id = &q.question_id;
        // A restored tab can still have an unloaded TeX projection.
        let button = self.update(cx, |_, w, _| {
            let passage = format!("research-passage-{id}");
            if w.shot_element_bounds(&passage).is_some() {
                passage
            } else {
                format!("resume-manuscript-{id}")
            }
        })?;
        self.click(cx, &button)?;
        if let Err(err) = self.wait_visible(cx, "question-jump").await {
            self.capture(cx, "proof-jump-error.png")?;
            return Err(err.context(format!("Return via {button}")));
        }
        self.wait_visible(cx, "question-result").await?;
        let manuscript = self.update(cx, |v, _, cx| {
            v.active_document()
                .unwrap()
                .unwrap()
                .read(cx)
                .shot_manuscript()
                .unwrap()
        })?;
        ensure!(
            self.update(cx, |_, w, cx| {
                let m = manuscript.read(cx);
                m.focus_handle(cx).is_focused(w)
                    && m.selection().range().slice(m.source()) == Some(day.quote)
            })?,
            "Return did not select (10) with typing focus"
        );
        self.day_shots(cx, day, "return", "question-open").await?;
        self.assert_visible(cx, "manuscript-comment", false)?;
        self.click(cx, "comment-close")?;
        self.key(cx, "ctrl-end")?;
        let addition = day.sample.revision;
        self.paste_editor(cx, &format!("\n{addition}\n"))?;
        self.key(cx, "ctrl-s")?;
        self.wait(cx, "saved proof revision", |v| {
            v.tabs_available()
                && fs::read_to_string(&day.file)
                    .is_ok_and(|s| s.contains(addition) && s.contains(day.quote))
        })
        .await?;
        let saved = fs::read_to_string(&day.file)?;
        let (body, _) = saved
            .split_once(r"\end{document}")
            .context("Missing TeX ending")?;
        ensure!(body.contains(addition), "Sentence saved outside the proof");
        // Returning a second time takes the already open tab path. A new
        // edition, even with (10) intact, must open the inspector without
        // guessing a new selection.
        let before = self.update(cx, |_, _, cx| manuscript.read(cx).selection())?;
        self.click(cx, "research-tab")?;
        self.wait(cx, "desk after writing", |v| {
            v.research.active && v.research.ready() && v.tabs_available()
        })
        .await?;
        self.click(cx, &format!("research-passage-{id}"))?;
        self.wait_visible(cx, "question-stale").await?;
        self.assert_visible(cx, "question-jump", false)?;
        let source = format!("source-manuscript-{id}-0");
        self.wait_visible(cx, &source).await?;
        self.changed_day_source(day, &source, cx).await?;
        ensure!(
            self.update(cx, |_, w, cx| {
                let m = manuscript.read(cx);
                m.selection() == before
                    && m.source().contains(addition)
                    && m.focus_handle(cx).is_focused(w)
            })?,
            "Stale visit moved the manuscript caret"
        );
        Ok(())
    }
}
