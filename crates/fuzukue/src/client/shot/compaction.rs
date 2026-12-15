use super::{check_chat_status_layout, Runner};
use anyhow::{ensure, Result};
use fuzukue_server_protocol::{Event, EventBody};
use gpui_kit::{px, AsyncApp};
use serde_json::json;

impl Runner {
    pub(super) async fn verify_compaction(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "initial chats", |view| !view.fetching).await?;
        self.update(cx, |view, window, cx| {
            view.load_threads(Some("観測ノート".into()), window, cx);
        })?;
        self.wait(cx, "new chat", |view| view.transcript.is_some()).await?;
        let draft = "次の観測日は土曜日にしよう。";
        let thread = self.update(cx, |view, window, cx| {
            let thread = view.selected.clone().unwrap();
            view.work_watch = None;
            for (index, body) in [
                EventBody::UserMessage {
                    client_request_id: "context-fixture".into(), text: "観測の準備はどこまで進んだ？".into(),
                    attachments: vec![], regenerates: None, steering: None,
                },
                EventBody::ReplyDelta { text: "機材の点検が終わったよ。次は観測地点の確認だね。".into(), document_edit: None },
                EventBody::TurnFinished { outcome: "completed".into() },
            ].into_iter().enumerate() {
                view.apply_transcript_event(Event { cursor: index as u64 + 1, body });
            }
            view.set_open_work(json!({
                "context_used_percent":85, "context_compaction":{"state":"ready","revision":"fixture"},
                "todos":[{"id":1,"text":"観測地点を確認する","state":"todo"}]
            }));
            view.drafts[&thread].input.update(cx, |input, cx| input.set_value(draft, window, cx));
            cx.notify();
            thread
        })?;
        self.wait_visible(cx, "chat-status-context").await?;
        self.update(cx, |_, window, _| check_chat_status_layout(window, false))??;
        self.tap(cx, "chat-status-context")?;
        self.wait_visible(cx, "context-compact").await?;
        ensure!(self.update(cx, |view, _, _| view.drafts[&thread].compaction.is_none())?);
        self.capture(cx, "context-menu.png")?;
        self.key(cx, "escape")?;
        self.assert_visible(cx, "context-details", false)?;
        self.update(cx, |_, window, _| window.resize(gpui_kit::size(px(560.), px(690.))))?;
        smol::Timer::after(std::time::Duration::from_millis(300)).await;
        self.click(cx, "chat-status-context")?;
        self.wait_visible(cx, "context-compact").await?;
        self.update(cx, |_, window, _| check_chat_status_layout(window, false))??;
        self.click(cx, "context-compact")?;
        self.wait(cx, "explicit compaction selection", |view| view.drafts[&thread].compaction.is_some()).await?;
        self.wait(cx, "compaction reply", |view| view.pending_compactions == 0).await?;
        // Fixture mode has no provider. Exercise each shared snapshot while
        // leaving the panel open, including the transition to unknown usage.
        for (state, file) in [
            ("running", "context-running.png"),
            ("failed", "context-failed.png"),
            ("awaiting_usage", "context-awaiting.png"),
        ] {
            self.update(cx, |view, window, cx| {
                use fuzukue_server_protocol::enrollment::dev::control::Hold;
                view.open_work["context_compaction"] = json!({"state":state, "revision":"next"});
                // The draft still protects the window once compaction finishes.
                let expected = if state == "running" { Hold::Work } else { Hold::Draft };
                ensure!(view.dev_hold(window, cx) == expected);
                if state == "awaiting_usage" {
                    view.open_work["context_used_percent"] = json!(null);
                }
                let current = &view.drafts[&thread];
                ensure!(view.can_send(current) == (state != "running"));
                ensure!(current.input.read(cx).value() == draft && view.transcript.as_ref().unwrap().cursor == 3);
                ensure!(view.open_work["todos"][0]["id"] == 1);
                cx.notify();
                Ok::<_, anyhow::Error>(())
            })??;
            self.wait_visible(cx, "context-compact-status").await?;
            self.capture(cx, file)?;
        }
        Ok(())
    }
}
