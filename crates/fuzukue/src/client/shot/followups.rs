use super::{check_chat_status_layout, Runner};
use anyhow::{ensure, Context as _, Result};
use fuzukue_server_protocol::{Event, EventBody, Request, Steering};
use gpui_kit::{px, size, AsyncApp};
use serde_json::json;

impl Runner {
    fn check_active_tasks(&self, cx: &mut AsyncApp, cursor: u64, count: usize) -> Result<()> {
        self.assert_visible(cx, "stop", true)?;
        self.update(cx, |view, window, _| {
            let transcript = view.transcript.as_ref().context("No active conversation")?;
            let thread = view.selected.as_deref().context("No selected conversation")?;
            ensure!(matches!(transcript.stop_request(thread),
                Some(Request::Cancel { expected_cursor: Some(c), .. }) if c == cursor),
                "Stop would target a different turn");
            check_chat_status_layout(window, true)?;
            let panel = window.shot_element_bounds("turn-tasks").context("No active tasks")?;
            let strip = window.shot_element_bounds("chat-status-row").context("Missing status strip")?;
            ensure!(panel.bottom() <= strip.top(), "Tasks obscure the composer");
            let mut top = panel.top();
            for index in 0..count {
                let row = window.shot_element_bounds(&format!("turn-task-{index}"))
                    .context("Missing task after the turn changed")?;
                ensure!(row.left() >= strip.left() && row.right() <= strip.right()
                    && row.top() >= top && row.bottom() <= panel.bottom() && row.bottom() > row.top(),
                    "Task {index} is clipped or overlaps another row");
                top = row.bottom();
            }
            ensure!(window.shot_element_bounds(&format!("turn-task-{count}")).is_none(),
                "Unexpected extra task");
            Ok(())
        })?
    }

    pub(super) async fn verify_followups(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "initial tabs", |v| !v.fetching && !v.tab_busy).await?;
        self.update(cx, |view, window, cx| {
            view.load_threads(Some("文献の確認".into()), window, cx);
        })?;
        self.wait(cx, "chat", |v| v.transcript.is_some() && !v.tab_busy).await?;
        self.update(cx, |view, window, cx| {
            // Drive the real transcript and composer from isolated server snapshots.
            view.watch = None;
            view.work_watch = None;
            view.apply_transcript_event(Event {
                cursor: 1,
                body: EventBody::UserMessage {
                    client_request_id: "fixture".into(),
                    text: "文献の索引を照合して、通読テストも進めて。".into(),
                    attachments: vec![], regenerates: None, steering: None,
                },
            });
            view.set_open_work(json!({"desk":{"cursor":1},"jobs":[]}));
            let id = view.selected.as_ref().unwrap();
            ensure!(view.followup_cursor().is_none() && view.can_send(&view.drafts[id]));
            view.set_open_work(json!({
                "server_now_ms":20000, "context_used_percent":42,
                "todos":[{"id":1,"text":"文献の索引","state":"doing"},{"id":2,"text":"通読テスト","state":"doing"}],
                "jobs":[{"id":"job-1","task_title":"文献の索引","state":"running","open":true,"todo_ids":[1],"activity":{"kind":"search"}},
                        {"id":"job-2","task_title":"通読テスト","state":"approval","open":true,"todo_ids":[2]}],
                "desk":{"cursor":1,"started_at_ms":8000,"followups":[],"request_id":"fixture",
                        "tasks":{"plan":[{"step":"索引と本文の照合","status":"inProgress"},
                                         {"step":"未掲載の文献を一覧化","status":"pending"}]}}
            }));
            let draft = &view.drafts[view.selected.as_ref().unwrap()];
            ensure!(view.can_send(draft));
            draft.input.update(cx, |i, cx| i.set_value("索引は**第2版**を使って。", window, cx));
            cx.notify();
            Ok::<_, anyhow::Error>(())
        })??;
        self.wait_visible(cx, "chat-approval-status").await?;
        self.assert_visible(cx, "send", true)?;
        self.assert_visible(cx, "stop", false)?;
        self.assert_visible(cx, "turn-task-3", true)?;
        self.update(cx, |_, window, _| check_chat_status_layout(window, true))??;
        self.capture(cx, "desk-activity.png")?;
        self.update(cx, |view, window, cx| {
            let mut work = view.open_work.clone();
            work["desk"]["activity"] = json!({"kind":"tool","name":"workspace_search"});
            work["desk"]["followups"] = json!([
                {"id":"one","revision":1,"text":"索引は**第2版**を使って。"},
                {"id":"two","revision":1,"text":"付録も対象に入れて。"}
            ]);
            let id = view.selected.clone().unwrap();
            view.drafts.get_mut(&id).unwrap().post = Some(crate::Post {
                id: "one".into(),
                text: "索引は**第2版**を使って。".into(),
                attachment_ids: vec![],
                sending: true,
                started: std::time::Instant::now(),
            });
            view.receive_work(&id, work, window, cx);
            ensure!(view.drafts[&id].post.is_none() && view.drafts[&id].input.read(cx).value().is_empty());
            ensure!(view.transcript.as_ref().unwrap().cursor == 1);
            cx.notify();
            Ok::<_, anyhow::Error>(())
        })??;
        self.wait_visible(cx, "followup-cancel-1").await?;
        self.capture(cx, "desk-followups.png")?;
        self.click(cx, "followup-edit-0")?;
        self.wait_visible(cx, "followup-save").await?;
        self.capture(cx, "desk-followup-edit.png")?;
        self.update(cx, |view, window, cx| {
            let edit = view.drafts[view.selected.as_ref().unwrap()].followup_edit.as_ref().unwrap();
            let input = edit.input.read(cx);
            ensure!(input.value().as_ref() == "索引は**第2版**を使って。");
            ensure!(input.concealed_source_markers(window).len() == 2);
            Ok::<_, anyhow::Error>(())
        })??;
        self.click(cx, "followup-discard")?;
        self.update(cx, |view, _, cx| {
            let before = crate::turn_tasks::rows(view.transcript.as_ref().unwrap(), &view.open_work, view.locale);
            view.apply_transcript_event(Event {
                cursor: 2,
                body: EventBody::UserMessage {
                    client_request_id: "correction".into(),
                    text: "索引の重複も調べて。".into(),
                    attachments: vec![], regenerates: None,
                    steering: Some(Steering { turn_cursor: 1, confirmed: true }),
                },
            });
            ensure!(crate::turn_tasks::rows(view.transcript.as_ref().unwrap(), &view.open_work, view.locale) == before,
                "Steering changed the active task list");
            cx.notify();
            Ok::<_, anyhow::Error>(())
        })??;
        self.check_active_tasks(cx, 1, 4)?;
        self.capture(cx, "desk-steering.png")?;
        self.update(cx, |_, window, cx| {
            window.resize(size(px(560.), px(700.)));
            cx.notify();
        })?;
        let started = std::time::Instant::now();
        while self.update(cx, |_, window, _| window.viewport_size().width >= px(700.))? {
            ensure!(started.elapsed().as_secs() < 5, "The narrow window did not open");
            smol::Timer::after(std::time::Duration::from_millis(20)).await;
        }
        self.check_active_tasks(cx, 1, 4)?;
        self.capture(cx, "desk-steering-narrow.png")?;
        self.update(cx, |view, _, cx| {
            view.apply_transcript_event(Event {
                cursor: 3,
                body: EventBody::Approval {
                    prompt_id: "approval".into(), text: "通読テストを実行".into()
                },
            });
            cx.notify();
        })?;
        self.wait_visible(cx, "approve").await?;
        self.assert_visible(cx, "chat-approval-status", true)?;
        self.capture(cx, "desk-approval.png")?;
        self.update(cx, |view, _, cx| {
            view.apply_transcript_event(Event {
                cursor: 4,
                body: EventBody::TurnFinished { outcome: "completed".into() },
            });
            cx.notify();
        })?;
        self.assert_visible(cx, "turn-tasks", false)?;
        self.assert_visible(cx, "pending-followups", false)?;
        self.assert_visible(cx, "chat-approval-status", false)?;
        self.assert_visible(cx, "stop", false)?;
        self.capture(cx, "desk-complete-narrow.png")?;
        self.update(cx, |view, _, cx| {
            view.apply_transcript_event(Event {
                cursor: 5,
                body: EventBody::UserMessage {
                    client_request_id: "next".into(),
                    text: "結果を要約して。".into(),
                    attachments: vec![], regenerates: None, steering: None,
                },
            });
            view.set_open_work(json!({"context_used_percent":43, "desk":{"cursor":5, "request_id":"next",
                "tasks":{"activities":[["search",1],["edit",1]]}}}));
            cx.notify();
        })?;
        self.check_active_tasks(cx, 5, 2)?;
        self.capture(cx, "desk-running-narrow.png")?;
        self.update(cx, |view, _, cx| {
            view.open_work["desk"]["cancelling"] = true.into();
            cx.notify();
        })?;
        self.assert_visible(cx, "turn-tasks", false)?;
        self.assert_visible(cx, "chat-status", true)?;
        self.capture(cx, "desk-stopping-narrow.png")?;
        self.update(cx, |view, _, cx| {
            view.apply_transcript_event(Event {
                cursor: 6,
                body: EventBody::TurnFinished { outcome: "cancelled".into() },
            });
            cx.notify();
        })?;
        self.assert_visible(cx, "turn-tasks", false)?;
        self.assert_visible(cx, "chat-status", false)?;
        self.assert_visible(cx, "stop", false)?;
        self.capture(cx, "desk-stopped-narrow.png")?;
        self.update(cx, |view, _, cx| {
            view.set_open_work(json!({"batch_work_actions":true, "jobs":[
                {"id":"a","text":"文献の索引","integration":{"status":"stopped","after":4}},
                {"id":"b","text":"通読テスト","integration":{"status":"stopped","after":5}}
            ]}));
            for (cursor, id, text) in [(7, "a", "文献の索引を再構築する"), (8, "b", "通読テストを実行する")] {
                view.apply_transcript_event(Event {
                    cursor, body: EventBody::WorkerPrompt {
                        job_id: id.into(), prompt_id: id.into(),
                        kind: fuzukue_server_protocol::PromptKind::Approval, text: text.into(),
                        approval_choices: Some(vec![true, false]),
                    },
                });
            }
            cx.notify();
        })?;
        self.wait_visible(cx, "fuzukue-client-review-approvals").await?;
        self.click(cx, "fuzukue-client-review-approvals")?;
        self.click(cx, "batch-check-1")?;
        self.capture(cx, "desk-batch-approval.png")?;
        self.click(cx, "batch-cancel")?;
        self.click(cx, "fuzukue-client-review-retries")?;
        self.assert_visible(cx, "batch-accept", true)?;
        self.capture(cx, "desk-batch-integration.png")?;
        Ok(())
    }
}
