//! Deterministic replies for the positional Linux capture server only. Use the
//! real admission transaction and worker origin, with no provider or job runner.
use super::*;
use fuzukue_server_protocol::{Thread, WorkerEvidence, WorkerReport};

fn verification_report(paper: bool, ja: bool) -> (&'static str, &'static str) {
    match (paper, ja) {
        (false, true) => ("名前解決の全 18 ケースを確認。", "resolver-suite"),
        (false, false) => ("All 18 resolver cases passed.", "resolver-suite"),
        (true, true) => ("補題 3 の分散の上界を確認。", "lemma-3-bound"),
        (true, false) => ("Verified the variance bound in Lemma 3.", "lemma-3-bound"),
    }
}

impl FixtureEditorTabs {
    pub fn seed_chat_todo(&self, thread: &str) -> Result<()> {
        let (title, spec) = if std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja") {
            ("図の単位を確認", "潮位の図すべてに単位と観測日がある")
        } else {
            ("Check figure units", "Every tide figure shows a unit and observation date")
        };
        let id = self.store.todo_add(thread, title)?;
        self.store.todo_spec(thread, id, spec, false)
    }

    pub fn open_work_fixture(&self, thread_id: String) -> Result<Response> {
        let work = self.store.open_work(&thread_id)?;
        Ok(Response::OpenWork { thread_id, work })
    }

    pub fn overview_fixture(&self, after: u64, through: Option<u64>) -> Result<Response> {
        self.store.research_overview(after, through)
    }

    pub fn research_fixture(
        &self,
        thread_id: String,
        action: ResearchAction,
    ) -> Result<(Response, Option<Thread>)> {
        let db = &self.store;
        // The first request in the second process advances the pending worker.
        // The fixture serializes requests while holding the thread snapshot lock.
        let mut changed = None;
        if std::env::var_os("FUZUKUE_SHOT_BREAK").is_some()
            && matches!(action, ResearchAction::List { .. })
        {
            let mark = Path::new(&std::env::var_os("FUZUKUE_SERVER_FIXTURE_DOCUMENTS")
                .context("Missing capture directory")?).join("break-check");
            if mark.exists() && std::fs::read_to_string(&mark)? == thread_id {
                let job = db.active_workers()?.into_iter().find(|j| j.thread_id == thread_id)
                    .context("Missing pending check")?;
                let message = if std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja") {
                    "内側の変数を選択。別の深さでも検証中"
                } else {
                    "Inner binding selected. Checking other nesting depths."
                };
                db.checkpoint_worker(&job, None, &[EventBody::Progress {
                    text: message.into(),
                    worker_report: Some(WorkerReport::Milestone {
                        job_id: job.id.clone(), event_id: "depth".into(), message: message.into(),
                        step: Some(2), total: Some(3),
                    }),
                }])?;
                std::fs::remove_file(mark)?;
                changed = db.get(&thread_id)?;
            }
        }
        if let Some(root) = std::env::var_os("FUZUKUE_SHOT_NAVIGATION_CONTROL") {
            // In the navigation exercise the two readers finish while the
            // client is in a document. No extra chat post should be needed.
            let checks = Path::new(&root).join("finish-checks");
            if checks.exists() && matches!(action, ResearchAction::Get { .. }) {
                if let Some(job) = db.active_workers()?.into_iter().find(|j| j.thread_id == thread_id) {
                    let spec: Value = serde_json::from_str(&job.spec)?;
                    let paper = spec["instruction"].as_str().context("Missing question")?.contains("mm-CLT");
                    let ja = std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja");
                    let (summary, check) = verification_report(paper, ja);
                    self.finish_research_worker(&job, summary, Some(check))?;
                    changed = db.get(&thread_id)?;
                }
            }
        }
        if let Some(root) = std::env::var_os("FUZUKUE_SHOT_DESK_CONTROL") {
            let finish = Path::new(&root).join("finish-plan");
            if finish.exists() && matches!(action, ResearchAction::Get {..}) {
                for job in db.active_workers()?.into_iter().filter(|j| j.thread_id == thread_id) {
                    let summary = if std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja") {
                        "同じ量水標で測った潮位は、朝の 1 m から夕方の 3 m へと 2 m 上がった。"
                    } else {
                        "At the same gauge the tide rose by 2 m, from 1 m at dawn to 3 m in the evening."
                    };
                    let spec: Value = serde_json::from_str(&job.spec)?;
                    let digest = spec["instruction"].as_str().and_then(|s|s.lines().last()).context("Missing brief digest")?;
                    self.finish_research_worker(&job, summary, Some(digest))?;
                }
                changed = db.get(&thread_id)?;
                std::fs::remove_file(finish)?;
            }
            let morning = Path::new(&root).join("morning");
            if morning.exists() {
                let job = db
                    .active_workers()?
                    .into_iter()
                    .find(|j| j.thread_id == thread_id)
                    .context("Missing overnight worker")?;
                let ja = std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja");
                let proof = std::env::var("FUZUKUE_SHOT_DESK_PATH").as_deref() == Ok("proof");
                let (summary, evidence) = match (proof, ja) {
                    (true, true) => ("h² で割ると 1 + h → 1。式 (10) の剰余はちょうど 2 次。", "R(h)/h²"),
                    (true, false) => ("Dividing by h² gives 1 + h → 1. The remainder in (10) has exact order two.", "R(h)/h²"),
                    (false, true) => ("北側は 4 日、南側は 1 日早く開花。北側の早まりが 3 日大きい。", "N12 / S12"),
                    (false, false) => ("Flowering advanced four days in the north and one in the south. The advance was three days greater in the north.", "N12 / S12"),
                };
                self.finish_research_worker(&job, summary, Some(evidence))?;
                changed = db.get(&thread_id)?;
                std::fs::remove_file(morning)?;
            }
        }
        let response = match action {
            ResearchAction::BreakHistory => db.break_history(&thread_id)?
                .map_or_else(missing, |thread| Response::Thread { thread }),
            ResearchAction::TakeBreak { post } => {
                anyhow::ensure!(post.valid());
                let cursor = match db.admit_message(&thread_id, &post.request(), &post.text(), &[])? {
                    Admission::Replay(cursor) => cursor,
                    Admission::New(cursor) => {
                        let turn = db.active_turn(&thread_id)?.context("Missing break turn")?;
                        let ja = std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja");
                        let follow_up = db.break_history(&thread_id)?.is_some_and(|t|
                            t.events.iter().any(|e| matches!(e.body, EventBody::ReplyDelta { .. })));
                        let reply = match (follow_up, post.context.is_empty(), ja) {
                            (true, _, true) => "あの一例、最初はもっと長かったんだね。名前が二つあれば違いが見えると気づいたところが面白いな。",
                            (true, _, false) => "A whole page down to two bindings! You spotted exactly which detail made the scopes behave differently.",
                            (false, true, true) => "あ、分母をそろえると剰余が見えるんだ。式を眺め直して、比べ方そのものを見つけたのがうれしいねぇ。",
                            (false, true, false) => "Oh, a common denominator makes the remainder visible! I love that you found a new way to compare those terms.",
                            (false, false, true) => "同じ名前を二度使うだけで、内側と外側の違いが見えるねぇ。そこまで小さな例に絞れたの、うれしいな。検証の結果はまだ待っているところだね。",
                            (false, false, false) => "Two uses of the same name, and the difference between inner and outer scope jumps out. I love how small you made that example. The check is still running.",
                        };
                        db.checkpoint(&turn, None, None, &[
                            EventBody::ReplyDelta { text: reply.into(), document_edit: None },
                            EventBody::TurnFinished { outcome: "completed".into() },
                        ])?;
                        cursor
                    }
                    Admission::Busy => return Ok((error("busy", "Chat is busy"), None)),
                    _ => return Ok((error("conflict", "Check the message"), None)),
                };
                let thread = db.get(&thread_id)?;
                return Ok((Response::Accepted { thread_id, cursor }, thread));
            }
            ResearchAction::PlanDestination { role } => Response::PlanDestination {
                destination: fuzukue_server_protocol::research_desk::PlanDestination {
                    workspace: "Shoreline".into(), host: "fixture".into(), project: "guide".into(),
                    role, permission: db.plan_permission(&thread_id)?, limit: 2,
                    selection: ConversationModelSelection {
                        automatic: false, fast: Default::default(), backend: None,
                        model: "fixture-model".into(), effort: None,
                    },
                },
                thread_id,
            },
            ResearchAction::CancelStep { request_id } => {
                let cursor = db.cancel_step(&thread_id, &request_id)?;
                Response::Accepted { thread_id, cursor }
            }
            ResearchAction::DispatchStep { dispatch } => {
                let cursor = match db.dispatch_step(&thread_id, &dispatch)? {
                    Admission::New(cursor) => {
                        let job = db.active_workers()?.into_iter()
                            .find(|job| job.thread_id == thread_id && job.origin == cursor as i64)
                            .context("Missing plan worker")?;
                        let message = if std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja") {
                            "朝夕の潮位を照合中"
                        } else {
                            "Comparing dawn and evening readings"
                        };
                        db.checkpoint_worker(&job, None, &[EventBody::Progress {
                            text: message.into(),
                            worker_report: Some(WorkerReport::Milestone {
                                job_id: job.id.clone(), event_id: "readings".into(), message: message.into(),
                                step: Some(1), total: Some(2),
                            }),
                        }])?;
                        cursor
                    }
                    Admission::Replay(cursor) => cursor,
                    _ => return Ok((error("conflict", "Step changed"), None)),
                };
                changed = db.get(&thread_id)?;
                Response::Accepted { thread_id, cursor }
            }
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
                let Some((question, events, has_more)) =
                    db.get_question(&thread_id, &question_id, after)?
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
                        self.research_reply(&thread_id, c, &text)?;
                        c
                    }
                    Admission::Busy => return Ok((error("busy", "Chat is busy"), None)),
                    Admission::Conflict => {
                        return Ok((error("conflict", "Question changed"), None))
                    }
                    _ => return Ok((missing(), None)),
                };
                let thread = db.get(&thread_id)?;
                return Ok((Response::Accepted { thread_id, cursor }, thread));
            }
        };
        Ok((response, changed))
    }

    fn research_reply(&self, thread: &str, cursor: u64, text: &str) -> Result<()> {
        let db = &self.store;
        let turn = db.active_turn(thread)?.context("Missing synthetic turn")?;
        let ja = std::env::var("FUZUKUE_HARNESS_LANG").as_deref() == Ok("ja");
        let path = std::env::var("FUZUKUE_SHOT_DESK_PATH").ok();
        if path.as_deref() == Some("book") && std::env::var_os("FUZUKUE_SHOT_PLAN").is_some() {
            let reply = if ja {
                r#"[{"title":"索引を作る","output":"索引","criteria":"全項目にページ番号がある","after":[]}]"#
            } else {
                r#"[{"title":"Index","output":"Index entries","criteria":"Each entry has a page number","after":[]}]"#
            };
            db.checkpoint(&turn, None, None, &[
                EventBody::ReplyDelta { text: reply.into(), document_edit: None },
                EventBody::TurnFinished { outcome: "completed".into() },
            ])?;
            return Ok(());
        }
        let proof = path.as_deref() == Some("proof");
        // The parallel Linux fixture is entirely synthetic. A second post
        // finishes only the original worker in this conversation, then starts
        // the independent follow-up. No checkout or document is involved.
        let parallel = std::env::var("FUZUKUE_SHOT_RESEARCH").as_deref() == Ok("parallel");
        let paper = text.contains("mm-CLT");
        if parallel && cursor != 1 {
            let job = db.active_workers()?.into_iter().find(|j| j.thread_id == thread)
                .context("Missing original verification worker")?;
            let (summary, check) = verification_report(paper, ja);
            self.finish_research_worker(&job, summary, Some(check))?;
        }
        if cursor == 1 || parallel {
            let (job_id, _) = db.delegate_with_start(
                thread,
                "fixture",
                &serde_json::json!({"instruction": if parallel { text } else if proof { "Check the order of (10)" } else { "Compare the survey years" }}),
                1,
                true,
                None,
            )?;
            let job = db
                .active_workers()?
                .into_iter()
                .find(|j| j.id == job_id)
                .context("Missing synthetic worker")?;
            let message = if parallel {
                match (paper, ja) {
                    (false, true) => "入れ子のスコープを検証中",
                    (false, false) => "Checking nested scopes",
                    (true, true) => "剰余項を評価中",
                    (true, false) => "Estimating the remainder",
                }
            } else if proof {
                if ja {
                    "剰余を h² で割って比較中"
                } else {
                    "Comparing the remainder with h²"
                }
            } else if path.is_some() {
                if ja {
                    "本調査の N12 と S12 を比較中"
                } else {
                    "Comparing N12 and S12 in the main survey"
                }
            } else if ja {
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
        } else if path.is_some() {
            // Separate handoff in the same chat. Its result must never appear
            // on the still-running first question.
            let (id, _) = db.delegate_with_start(
                thread,
                "fixture",
                &serde_json::json!({"instruction":"Check index"}),
                2,
                true,
                None,
            )?;
            let job = db
                .active_workers()?
                .into_iter()
                .find(|j| j.id == id)
                .context("Missing index worker")?;
            let summary = if ja {
                "索引の重複は 3 件。"
            } else {
                "Three duplicate index entries."
            };
            self.finish_research_worker(&job, summary, Some("index-3"))?;
            db.checkpoint(
                &turn,
                None,
                None,
                &[EventBody::TurnFinished {
                    outcome: "completed".into(),
                }],
            )?;
        } else if let Some(job) = db
            .active_workers()?
            .into_iter()
            .find(|j| j.thread_id == thread)
        {
            // The first worker returns while the second turn is still active.
            let summary = if ja {
                // Home receives only the first 180 characters, ending inside the diagram.
                "**北側の開花は前年より平均4日早く**、南側ではほぼ変わりません。\n\n\
                 両年の共通地点で比較しました。\n\n### 台帳の照合\n\n\
                 <fuzukue:mechanism title=\"開花日の比較\">\n\
                 <fuzukue:node id=\"old\" label=\"昨年の台帳\"/>\n\
                 <fuzukue:node id=\"new\" label=\"今年の台帳\"/>\n\
                 </fuzukue:mechanism>"
            } else {
                "Flowering began four days earlier in the north and barely changed in the south."
            };
            self.finish_research_worker(&job, summary, None)?;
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

    fn finish_research_worker(
        &self,
        job: &crate::store::WorkerJob,
        summary: &str,
        evidence: Option<&str>,
    ) -> Result<()> {
        let db = &self.store;
        db.checkpoint_worker(
            job,
            Some(r#"{"reported_outcome":"succeeded"}"#),
            &[EventBody::Progress {
                text: summary.into(),
                worker_report: Some(WorkerReport::Outcome {
                    job_id: job.id.clone(),
                    outcome: "succeeded".into(),
                    summary: summary.into(),
                    reason: None,
                    evidence: evidence
                        .into_iter()
                        .map(|id| WorkerEvidence {
                            kind: if job.spec.contains("\"proposal\":") { "brief_sha256" } else { "check" }.into(),
                            id: id.into(),
                        })
                        .collect(),
                }),
            }],
        )?;
        db.finish_worker_with_resolution(
            job,
            "completed",
            summary,
            Some(("fixture", evidence.unwrap_or("remote-id"))),
            None,
            None,
            false,
        )?;
        Ok(())
    }
}
