//! Deterministic replies for the positional Linux capture server only. Use the
//! real admission transaction and worker origin, with no provider or job runner.
use super::*;
use fuzukue_server_protocol::{Thread, WorkerReport};

impl FixtureEditorTabs {
    pub fn research_fixture(
        &self,
        thread_id: String,
        action: ResearchAction,
    ) -> Result<(Response, Option<Thread>)> {
        let db = &self.store;
        let response = match action {
            ResearchAction::List { after } => {
                let Some((questions, has_more)) =
                    db.list_questions(&thread_id, after.as_deref().unwrap_or(""))?
                else {
                    return Ok((missing(), None));
                };
                Response::ResearchQuestions {
                    thread_id,
                    questions,
                    has_more,
                }
            }
            ResearchAction::Get { question_id, after } => {
                let Some((question, events, has_more)) = db.get_question(&thread_id, &question_id, after)?
                else {
                    return Ok((missing(), None));
                };
                Response::ResearchQuestion {
                    thread_id,
                    question,
                    events,
                    has_more,
                }
            }
            ResearchAction::Save {
                question_id,
                expected_revision,
                content,
            } => match db.save_question(&thread_id, &question_id, expected_revision, &content)? {
                Action::Accepted(revision) => Response::ResearchQuestionSaved {
                    thread_id,
                    question_id,
                    revision,
                },
                Action::Conflict => error("conflict", "Question changed"),
                Action::Missing => missing(),
            },
            ResearchAction::Post {
                question_id,
                expected_revision,
                client_request_id,
                text,
                attachment_ids,
            } => {
                let cursor = match db.admit_post(
                    &thread_id,
                    &client_request_id,
                    &text,
                    &attachment_ids,
                    Some((&question_id, expected_revision)),
                )? {
                    Admission::Replay(c) => c,
                    Admission::New(c) => {
                        self.research_reply(&thread_id, c)?;
                        c
                    }
                    Admission::Busy => return Ok((error("busy", "Chat is busy"), None)),
                    Admission::Conflict => return Ok((error("conflict", "Question changed"), None)),
                    _ => return Ok((missing(), None)),
                };
                let thread = db.get(&thread_id)?;
                return Ok((Response::Accepted { thread_id, cursor }, thread));
            }
        };
        Ok((response, None))
    }

    fn research_reply(&self, thread: &str, cursor: u64) -> Result<()> {
        let db = &self.store;
        let turn = db.active_turn(thread)?.context("Missing synthetic turn")?;
        let ja = std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja");
        if cursor == 1 {
            let (job_id, _) = db.delegate_with_start(
                thread,
                "fixture",
                &serde_json::json!({"instruction":"Compare the survey years"}),
                1,
                true,
                None,
            )?;
            let job = db
                .active_workers()?
                .into_iter()
                .find(|j| j.id == job_id)
                .context("Missing synthetic worker")?;
            let message = if ja {
                "観測地点を照合し、共通の12地点を抽出"
            } else {
                "Matched 12 stations across both surveys"
            };
            db.checkpoint_worker(
                &job,
                None,
                &[EventBody::Progress {
                    text: message.into(),
                    worker_report: Some(WorkerReport::Milestone {
                        job_id,
                        event_id: "match".into(),
                        message: message.into(),
                        step: Some(1),
                        total: Some(2),
                    }),
                }],
            )?;
            db.checkpoint(
                &turn,
                None,
                None,
                &[EventBody::TurnFinished {
                    outcome: "completed".into(),
                }],
            )?;
        } else if let Some(job) = db.active_workers()?.into_iter().find(|j| j.thread_id == thread) {
            // The first worker returns while the second turn is still active.
            let summary = if ja {
                "北側の開花は前年より平均4日早く、南側ではほぼ変わりません。"
            } else {
                "Flowering began four days earlier in the north and barely changed in the south."
            };
            db.checkpoint_worker(
                &job,
                Some(r#"{"reported_outcome":"succeeded"}"#),
                &[EventBody::Progress {
                    text: summary.into(),
                    worker_report: Some(WorkerReport::Outcome {
                        job_id: job.id.clone(),
                        outcome: "succeeded".into(),
                        summary: summary.into(),
                        reason: None,
                        evidence: vec![],
                    }),
                }],
            )?;
            db.finish_worker_with_resolution(
                &job,
                "completed",
                summary,
                Some(("fixture", "remote-id")),
                None,
                None,
                false,
            )?;
            let reason = if ja {
                "旧版の観測台帳を読み取れませんでした。"
            } else {
                "The previous survey log could not be read."
            };
            db.checkpoint(
                &turn,
                None,
                None,
                &[
                    EventBody::Progress {
                        text: reason.into(),
                        worker_report: None,
                    },
                    EventBody::TurnFinished {
                        outcome: "failed".into(),
                    },
                ],
            )?;
        } else {
            let text = if ja {
                "積雪が残る地点も比較に含めますか？"
            } else {
                "Include the stations with lingering snow?"
            };
            db.checkpoint(
                &turn,
                None,
                Some("snow"),
                &[EventBody::Question {
                    prompt_id: "snow".into(),
                    text: text.into(),
                }],
            )?;
        }
        Ok(())
    }
}
