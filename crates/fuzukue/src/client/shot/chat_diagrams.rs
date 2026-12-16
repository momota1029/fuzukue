use anyhow::Result;
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{Event, EventBody};
use gpui_kit::AsyncApp;

use super::Runner;

impl Runner {
    pub(super) async fn verify_chat_diagrams(&self, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, "initial thread list", |view| !view.fetching)
            .await?;
        self.update(cx, |view, window, cx| {
            view.locale = Locale::supported("ja").expect("Japanese locale");
            view.load_threads(Some("チャットの図".into()), window, cx);
        })?;
        self.wait(cx, "new conversation", |view| view.transcript.is_some())
            .await?;
        self.chat_diagram_events(
            cx,
            [
                EventBody::UserMessage {
                    text: "入力から結果が出るまでの流れを図で見せて。".into(),
                    attachments: Vec::new(),
                    client_request_id: "chat-diagram-shot".into(),
                    regenerates: None,
                    steering: None,
                },
                reply_delta(
                    "**入力後、集計と検証は並行して進む。**\n\n\
                     <fuzukue:mechanism title=\"処理の流れ\">\n\
                     <fuzukue:node id=\"input\" label=\"入力を受け取る\"/>\n\
                     <fuzukue:node id=\"aggregate\" label=\"集計する\"/>\n\
                     <fuzukue:node id=\"validate\"",
                ),
            ],
        )?;
        let offset = "**入力後、集計と検証は並行して進む。**\n\n".len();
        let raw = format!("reply-1-{offset}-raw");
        let diagram = format!("reply-1-{offset}-diagram");
        self.wait_visible(cx, &raw).await?;
        self.assert_visible(cx, &diagram, false)?;
        self.capture(cx, "chat-diagram-streaming-ja.png")?;

        self.chat_diagram_events(
            cx,
            [
                reply_delta(
                    " label=\"入力を検証する\"/>\n\
                     <fuzukue:node id=\"result\" label=\"結果を返す\"/>\n\
                     <fuzukue:edge from=\"input\" to=\"aggregate\"/>\n\
                     <fuzukue:edge from=\"input\" to=\"validate\"/>\n\
                     <fuzukue:edge from=\"aggregate\" to=\"result\"/>\n\
                     <fuzukue:edge from=\"validate\" to=\"result\"/>\n\
                     </fuzukue:mechanism>\n\n\
                     両方の処理が終わると、結果を返す。",
                ),
                EventBody::TurnFinished {
                    outcome: "completed".into(),
                },
            ],
        )?;
        self.wait_visible(cx, &diagram).await?;
        self.assert_visible(cx, &raw, false)?;
        self.capture(cx, "chat-diagram-ja.png")
    }

    fn chat_diagram_events(
        &self,
        cx: &mut AsyncApp,
        events: impl IntoIterator<Item = EventBody>,
    ) -> Result<()> {
        self.update(cx, |view, _, cx| {
            for body in events {
                let cursor = view.transcript.as_ref().expect("open conversation").cursor + 1;
                view.apply_transcript_event(Event { cursor, body });
            }
            cx.notify();
        })
    }
}

fn reply_delta(text: &str) -> EventBody {
    EventBody::ReplyDelta {
        text: text.into(),
        document_edit: None,
    }
}
