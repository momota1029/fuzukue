//! Second process, same isolated profile and loopback server as the first.
use super::*;
use crate::appearance::{select, Appearance};
use crate::research::transport;
use fuzukue_server_protocol::research_desk::{QuestionContent, ResearchAction as Action};

impl Runner {
    pub(super) async fn verify_resume(
        &self,
        address: SocketAddr,
        title: &str,
        questions: &[&str; 3],
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let sources = std::env::var_os("FUZUKUE_SHOT_SOURCES").is_some();
        self.wait(cx, "reopened chats", |v| {
            v.threads.len() == 2 && v.tabs_available()
        })
        .await?;
        ensure!(self.update(cx, |v, _, _| !v.research.open && !v.research.active)?);
        let (thread, other) = self.update(cx, |v, _, _| {
            let thread = v.threads.iter().find(|t| t.title == title).unwrap();
            (
                thread.id.clone(),
                v.threads
                    .iter()
                    .find(|t| t.id != thread.id)
                    .unwrap()
                    .id
                    .clone(),
            )
        })?;
        if !sources {
            // A synthetic second device admits a different question. This
            // also finishes the first worker before the desk is reopened.
            let save = Action::Save {
                question_id: "later".into(),
                expected_revision: 0,
                content: QuestionContent {
                    text: questions[1].into(),
                    sources: vec![],
                    open_points: vec![],
                    reviewed_through: 0,
                    archived: false,
                },
            };
            ensure!(matches!(
                transport::write(address, &thread, save).await,
                Ok(Response::ResearchQuestionSaved { .. })
            ));
            let post = Action::Post {
                question_id: "later".into(),
                expected_revision: 1,
                client_request_id: "other-device".into(),
                text: questions[1].into(),
                attachment_ids: vec![],
            };
            ensure!(matches!(
                transport::write(address, &thread, post).await,
                Ok(Response::Accepted { .. })
            ));
        }
        self.click(cx, "title-add")?;
        self.click(cx, "open-research")?;
        self.click(cx, "desk-questions")?;
        self.wait(cx, "regular desk first", |v| {
            v.research.active && v.research.ready()
        })
        .await?;
        self.assert_visible(cx, "resume-draft", false)?;
        self.click(cx, "research-resume")?;
        if !self.update(cx, |v, _, _| v.research.question(questions[0]).is_some())? {
            self.click(cx, &format!("resume-thread-{thread}"))?;
        }
        self.wait(cx, "restored question", |v| {
            v.research.ready() && v.research.question(questions[0]).is_some()
        })
        .await?;
        let q = self.update(cx, |v, _, _| {
            v.research.question(questions[0]).unwrap().clone()
        })?;
        let id = &q.question_id;
        ensure!(q.content.reviewed_through == 0 && !q.content.archived);
        if sources {
            let link = format!("source-resume-{id}-0");
            self.click(cx, &link)?;
            self.wait_visible(cx, "source-text-reader").await?;
            self.capture(cx, "resume-passage.png")?;
            let path =
                PathBuf::from(std::env::var("FUZUKUE_SHOT_DOCUMENT_ROOT")?).join("field.tex");
            let text = std::fs::read_to_string(&path)?;
            let quote = sources::PASSAGE;
            let start = text.rfind(quote).unwrap();
            ensure!(self.update(cx, |v, _, cx| {
                let sheet = v.research.sheet.as_ref().unwrap().upgrade().unwrap();
                let input = sheet.read(cx).text().unwrap();
                input.read(cx).selected_range() == (start..start + quote.len())
                    && input.read(cx).scroll_offset().y < px(0.)
            })?);
            self.click(cx, "source-back")?;
            std::fs::remove_file(&path)?;
            self.click(cx, &link)?;
            self.wait(cx, "missing source", |v| v.research.ready())
                .await?;
            self.wait_visible(cx, "source-back").await?;
            self.wait_visible(cx, "research-source-unavailable").await?;
            self.assert_visible(cx, "source-text-reader", false)?;
            self.click(cx, "source-back")?;
            let mut content = q.content.clone();
            content.sources.remove(0);
            ensure!(matches!(
                transport::write(
                    address,
                    &thread,
                    Action::Save {
                        question_id: id.clone(),
                        expected_revision: q.revision,
                        content
                    }
                )
                .await,
                Ok(Response::ResearchQuestionSaved { .. })
            ));
            self.click(cx, "research-refresh")?;
            self.wait(cx, "deleted anchor", |v| {
                v.research
                    .question(questions[0])
                    .is_some_and(|q| q.content.sources.len() == 2)
            })
            .await?;
            self.wait_visible(cx, &format!("resume-unlinked-{id}"))
                .await?;
            ensure!(posted_messages(address, &thread).await?.is_empty());
            return Ok(());
        }
        let (status, _, cursor, results) =
            self.update(cx, |v, _, _| v.research.snapshot(id).unwrap())?;
        ensure!(status == "research-complete" && cursor == 1 && results.len() == 1);
        let (event, result) = &results[0];
        let button = format!("resume-result-{id}-{event}");
        self.wait_visible(cx, &button).await?;
        for (width, suffix) in [(1280., ""), (420., "-narrow")] {
            self.resize_scenario(cx, width, 920.).await?;
            for (theme, name) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
                self.update(cx, |_, w, cx| select(theme, w, cx))?;
                self.capture(cx, &format!("resume{suffix}-{name}.png"))?;
                self.update(cx, |_, w, _| {
                    for key in ["research-resume", &button, &format!("resume-edit-{id}")] {
                        let bounds = w
                            .shot_element_bounds(key)
                            .with_context(|| format!("missing {key}"))?;
                        ensure!(
                            bounds.right() <= w.viewport_size().width
                                && bounds.bottom() <= w.viewport_size().height,
                            "{key} out of view"
                        );
                    }
                    Ok::<_, anyhow::Error>(())
                })??;
            }
        }
        self.resize_scenario(cx, 1280., 980.).await?;
        self.click(cx, &format!("resume-thread-{other}"))?;
        self.wait_visible(cx, "resume-draft").await?;
        ensure!(self.update(cx, |v, _, cx| v.research.inputs().unwrap()[0]
            .read(cx)
            .value()
            .as_ref()
            == "Private draft")?);
        self.click(cx, &format!("resume-thread-{thread}"))?;
        self.wait_visible(cx, &button).await?;
        self.click(cx, &format!("resume-edit-{id}"))?;
        let points = self.update(cx, |v, _, _| v.research.inputs().unwrap()[1].clone())?;
        self.update(cx, |_, w, cx| {
            points.update(cx, |i, cx| i.replace_all("Still open", w, cx))
        })?;
        self.click(cx, "research-save")?;
        self.wait(cx, "open point saved without review", |v| {
            v.research.ready()
                && v.research.question(questions[0]).is_some_and(|q| {
                    q.content.open_points == ["Still open"]
                        && q.content.reviewed_through == 0
                        && !q.content.archived
                })
        })
        .await?;
        self.click(cx, "research-resume")?;
        self.wait_visible(cx, &button).await?;
        self.click(cx, &button)?;
        self.wait(cx, "exact linked result", |v| {
            v.selected.as_ref() == Some(&thread)
                && v.results
                    .get(&(thread.clone(), result.clone()))
                    .is_some_and(|s| s.contains("Fixture result content"))
        })
        .await?;
        ensure!(posted_messages(address, &thread).await? == questions[..2]);
        ensure!(posted_messages(address, &other).await?.is_empty());
        Ok(())
    }
}
