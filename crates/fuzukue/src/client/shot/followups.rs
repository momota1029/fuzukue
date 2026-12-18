use super::{check_chat_status_layout, Runner};
use anyhow::{ensure, Result};
use fuzukue_server_protocol::{Event, EventBody};
use gpui_kit::{px, size, AsyncApp};
use serde_json::json;

impl Runner {
    pub(super) async fn verify_followups(&self, cx: &mut AsyncApp) -> Result<()> {
        const FOLLOWUP: &str = "索引は**第2版**のCSVを使って、APIの項目を3件確認して。";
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
                    attachments: vec![], regenerates: None,
                },
            });
            view.set_open_work(json!({"desk":{"cursor":1},"jobs":[]}));
            let id = view.selected.as_ref().unwrap();
            ensure!(!view.can_send(&view.drafts[id]));
            view.set_open_work(json!({
                "server_now_ms":20000, "context_used_percent":42,
                "todos":[{"id":1,"text":"文献の索引","state":"doing"},{"id":2,"text":"通読テスト","state":"doing"}],
                "jobs":[{"id":"job-1","state":"running","open":true,"todo_ids":[1],"activity":{"kind":"search"}},
                        {"id":"job-2","state":"approval","open":true,"todo_ids":[2]}],
                "desk":{"cursor":1,"started_at_ms":8000,"followups":[]}
            }));
            let draft = &view.drafts[view.selected.as_ref().unwrap()];
            ensure!(view.can_send(draft));
            draft.input.update(cx, |i, cx| i.set_value(FOLLOWUP, window, cx));
            cx.notify();
            Ok::<_, anyhow::Error>(())
        })??;
        self.wait_visible(cx, "chat-approval-status").await?;
        self.assert_visible(cx, "stop-turn", false)?;
        let send_size = self.update(cx, |_, window, _| {
            check_chat_status_layout(window, true)?;
            Ok::<_, anyhow::Error>(window.shot_element_bounds("send").unwrap().size)
        })??;
        self.capture(cx, "desk-activity.png")?;
        self.update(cx, |view, window, cx| {
            let mut work = view.open_work.clone();
            work["desk"]["activity"] = json!({"kind":"tool","name":"workspace_search"});
            work["desk"]["followups"] = json!([
                {"id":"one","revision":1,"text":FOLLOWUP},
                {"id":"two","revision":1,"text":"付録も対象に入れて。"}
            ]);
            let id = view.selected.clone().unwrap();
            view.drafts.get_mut(&id).unwrap().post = Some(crate::Post {
                id: "one".into(),
                text: FOLLOWUP.into(),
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
        self.update(cx, |_, window, _| {
            ensure!(window.shot_element_bounds("send").unwrap().size == send_size);
            Ok::<_, anyhow::Error>(())
        })??;
        self.capture(cx, "desk-followups.png")?;
        self.click(cx, "followup-edit-0")?;
        self.wait_visible(cx, "followup-save").await?;
        self.capture(cx, "desk-followup-edit.png")?;
        self.resize_scenario(cx, 420., 860.).await?;
        self.capture(cx, "desk-followup-edit-narrow.png")?;
        self.update(cx, |view, window, cx| {
            let edit = view.drafts[view.selected.as_ref().unwrap()].followup_edit.as_ref().unwrap();
            let input = edit.input.read(cx);
            ensure!(window.shot_element_bounds("chat-approval-status")
                .is_some_and(|badge| badge.size.width >= px(54.)), "Narrow approval label collapsed");
            ensure!(input.value().as_ref() == FOLLOWUP);
            ensure!(input.concealed_source_markers(window).len() == 2);
            Ok::<_, anyhow::Error>(())
        })??;
        self.click(cx, "followup-discard")?;
        self.update(cx, |view, window, cx| {
            view.apply_transcript_event(Event {
                cursor: 2,
                body: EventBody::Approval {
                    prompt_id: "approval".into(), text: "通読テストを実行".into()
                },
            });
            window.resize(size(px(560.), px(700.)));
            cx.notify();
        })?;
        smol::Timer::after(std::time::Duration::from_millis(300)).await;
        self.wait_visible(cx, "approve").await?;
        self.assert_visible(cx, "chat-approval-status", true)?;
        self.capture(cx, "desk-approval.png")?;
        self.update(cx, |view, _, cx| {
            view.apply_transcript_event(Event {
                cursor: 3,
                body: EventBody::TurnFinished { outcome: "completed".into() },
            });
            cx.notify();
        })?;
        self.assert_visible(cx, "pending-followups", false)?;
        self.assert_visible(cx, "chat-approval-status", false)?;
        Ok(())
    }
}
