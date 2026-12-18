//! Script the desk's intent decisions for the positional capture server.
//! Use the normal user turn, TODO, job and completion transactions.
use super::*;
use anyhow::ensure;
use fuzukue_server_protocol::{Thread, WorkerEvidence, WorkerReport};
use serde_json::json;

#[derive(serde::Deserialize)]
struct Chat {
    turns: [[String; 2]; 7],
    milestone: String,
    later: String,
    waiting: String,
    task: String,
    spec: String,
    summary: String,
    report: String,
}

fn dialogue(language: &str) -> Result<Chat> {
    let mut data: std::collections::HashMap<String, Chat> = serde_json::from_str(include_str!(
        "../../../../tests/shots/fixtures/development-chat.json"
    ))?;
    data.remove(language)
        .context("Missing development dialogue")
}

fn reply(db: &Store, turn: &Turn, text: &str) -> Result<()> {
    db.checkpoint(
        turn,
        None,
        None,
        &[
            EventBody::ReplyDelta {
                text: text.into(),
                document_edit: None,
            },
            EventBody::TurnFinished {
                outcome: "completed".into(),
            },
        ],
    )
}

impl FixtureEditorTabs {
    pub fn development_post(
        &self,
        language: &str,
        thread: &str,
        request: &str,
        text: &str,
    ) -> Result<(Response, Thread)> {
        let sample = dialogue(language)?;
        let db = &self.store;
        let cursor = match db.admit_message(thread, request, text, &[])? {
            Admission::Replay(cursor) => cursor,
            Admission::New(cursor) => {
                let turn = db
                    .active_turn(thread)?
                    .context("Missing development turn")?;
                let i = db
                    .get(thread)?
                    .context("Missing conversation")?
                    .events
                    .iter()
                    .filter(|e| matches!(e.body, EventBody::UserMessage { .. }))
                    .count()
                    - 1;
                let [expected, answer] = sample.turns.get(i).context("Unexpected extra message")?;
                ensure!(text == expected, "Unexpected conversation turn {i}");
                match i {
                    0 => {
                        db.todo_add(thread, &sample.later)?;
                        let waiting = db.todo_add(thread, &sample.waiting)?;
                        db.todo_spec(thread, waiting, "Await wording", true)?;
                    }
                    2 => {
                        db.todo_add(thread, &sample.task)?;
                    }
                    3 => {
                        // Only the lookup fix is authorized. The earlier docs
                        // item is mechanically ready but explicitly deferred.
                        let items = db.todo_list(thread, false)?;
                        let target = items
                            .iter()
                            .find(|t| t.text == sample.task)
                            .context("Missing bug")?;
                        db.todo_spec(thread, target.id, &sample.spec, false)?;
                        let mut context = json!({"request_source":"user"});
                        jobs::prompt_context::add_open_todos(&mut context, db, thread)?;
                        ensure!(context["unstarted_todo_ids"] == json!([items[0].id, target.id]));
                        ensure!(context["open_todos"][2]["spec"] == sample.spec);
                        db.delegate_with_start(
                            thread,
                            "fixture",
                            &json!({
                                "instruction":"Fix shadowing and run inner_wins",
                                "closes":[target.id]
                            }),
                            1,
                            true,
                            None,
                        )?;
                        let worker = db
                            .active_workers()?
                            .into_iter()
                            .find(|j| j.thread_id == thread)
                            .context("Missing lookup job")?;
                        db.checkpoint_worker(
                            &worker,
                            Some(r#"{"started":true}"#),
                            &[
                                EventBody::WorkerStatus {
                                    job_id: worker.id.clone(),
                                    workspace: "fixture".into(),
                                    status: "running".into(),
                                    title: Some(sample.task.clone()),
                                    model: None,
                                },
                                EventBody::Progress {
                                    text: "Internal log omitted".into(),
                                    worker_report: Some(WorkerReport::Milestone {
                                        job_id: worker.id.clone(),
                                        event_id: "checking".into(),
                                        message: sample.milestone.clone(),
                                        step: Some(1),
                                        total: Some(2),
                                    }),
                                },
                            ],
                        )?;
                    }
                    6 => {
                        // A new, explicit request authorizes just the original
                        // deferred example. No resume command or new thread.
                        let items = db.todo_list(thread, false)?;
                        ensure!(items.len() == 2 && items[1].waiting);
                        let example = items
                            .iter()
                            .find(|t| t.text == sample.later)
                            .context("Missing deferred example")?;
                        db.delegate_with_start(
                            thread,
                            "fixture",
                            &json!({
                                "instruction":sample.later,
                                "closes":[example.id]
                            }),
                            1,
                            true,
                            None,
                        )?;
                    }
                    // Brainstorming, a break during work, and continuing
                    // the conversation after completion are discussion only.
                    1 | 4 | 5 => {}
                    _ => unreachable!(),
                }
                reply(db, &turn, answer)?;
                ensure!(
                    db.worker_status(thread, None)?.len()
                        == usize::from(i >= 3) + usize::from(i == 6)
                );
                cursor
            }
            _ => anyhow::bail!("Development post not admitted"),
        };
        Ok((
            Response::Accepted {
                thread_id: thread.into(),
                cursor,
            },
            db.get(thread)?.context("Missing chat")?,
        ))
    }

    pub fn development_finish(&self, language: &str, thread: &str) -> Result<Thread> {
        let sample = dialogue(language)?;
        let db = &self.store;
        let job = db
            .active_workers()?
            .into_iter()
            .find(|j| j.thread_id == thread)
            .context("No running development job")?;
        let items = db.todo_list(thread, false)?;
        ensure!(items.len() == 3 && items[2].state == "doing" && items[2].spec == sample.spec);
        let evidence = [
            ("file", "src/resolve.rs"),
            ("test", "inner_wins"),
            ("test_log", "resolver.log"),
        ]
        .map(|(kind, id)| WorkerEvidence {
            kind: kind.into(),
            id: id.into(),
        });
        db.checkpoint_worker(
            &job,
            Some(r#"{"reported_outcome":"succeeded"}"#),
            &[EventBody::Progress {
                text: sample.summary.clone(),
                worker_report: Some(WorkerReport::Outcome {
                    job_id: job.id.clone(),
                    outcome: "succeeded".into(),
                    summary: sample.summary.clone(),
                    reason: None,
                    evidence: evidence.to_vec(),
                }),
            }],
        )?;
        let report = format!(
            "{}\nsrc/resolve.rs · inner_wins passed · resolver.log",
            sample.summary
        );
        db.finish_worker_with_resolution(
            &job,
            "completed",
            &report,
            None,
            None,
            Some(&crate::store::WorkerOutcome {
                kind: toryo_core::AgentOutcome::Changed,
                snapshot: None,
            }),
            false,
        )?;
        ensure!(db.admit_external_events()?);
        let turn = db
            .active_turn(thread)?
            .context("Missing worker notification")?;
        let event: Value = serde_json::from_str(&turn.text)?;
        ensure!(event["job_id"] == job.id && event["completed_todo_ids"] == json!([items[2].id]));
        ensure!(event["text"] == report);
        let mut context = json!({"request_source":"worker_event", "worker_event": event});
        jobs::prompt_context::add_open_todos(&mut context, db, thread)?;
        ensure!(context["unstarted_todo_ids"] == json!([items[0].id]));
        // The break still holds. Report the checked change and stop.
        reply(db, &turn, &sample.report)?;
        ensure!(db.active_workers()?.is_empty());
        ensure!(db.worker_status(thread, None)?.len() == 1);
        db.get(thread)?.context("Missing chat after completion")
    }
}

#[test]
fn development_chat_only_closes_the_authorized_item() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("chat");
    let tabs = FixtureEditorTabs::open(&path)?;
    let sample = dialogue("en")?;
    let id = tabs.store.create("Development")?.id;
    let other = tabs.store.create("Coffee break")?.id;
    let mut bug = None;
    for (i, [text, _]) in sample.turns.iter().enumerate() {
        if i == 5 {
            tabs.development_finish("en", &id)?;
        }
        // A replayed send must never add an item or start a second job.
        for _ in 0..2 {
            tabs.development_post("en", &id, &format!("message-{i}"), text)?;
        }
        let list = tabs.store.todo_list(&id, false)?;
        assert_eq!(list.len(), [2, 2, 3, 3, 3, 2, 2][i]);
        assert!(list[1].waiting);
        assert_eq!(list[0].state, if i == 6 { "doing" } else { "todo" });
        assert_eq!(
            tabs.store.active_workers()?.len(),
            usize::from(matches!(i, 3 | 4 | 6))
        );
        if i == 2 {
            bug = Some(list[2].id);
        }
        if matches!(i, 3 | 4) {
            assert_eq!(Some(list[2].id), bug);
            assert_eq!(list[2].state, "doing");
        }
    }
    drop(tabs);
    let tabs = FixtureEditorTabs::open(&path)?;
    let all = tabs.store.todo_list(&id, true)?;
    assert_eq!(all.len(), 3);
    let fixed = all.iter().find(|t| Some(t.id) == bug).unwrap();
    assert_eq!(fixed.state, "done");
    assert!(fixed
        .evidence
        .as_ref()
        .unwrap()
        .contains("inner_wins passed"));
    assert_eq!(tabs.store.worker_status(&id, None)?.len(), 2);
    assert_eq!(tabs.store.active_workers()?.len(), 1);
    assert!(tabs.store.todo_list(&other, true)?.is_empty());
    assert!(tabs.store.worker_status(&other, None)?.is_empty());
    Ok(())
}
