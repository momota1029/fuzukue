use std::net::SocketAddr;

use anyhow::Result;
use fuzukue_server_protocol::{negotiation, Request, Response, WorkerModel};
use gpui_kit::{
    base::{Disableable as _, Selectable as _},
    component::{
        button::{Button, ButtonVariants as _},
        v_flex, ActiveTheme as _, Sizable as _,
    },
    div,
    prelude::*,
    px, Context, Window,
};

use super::{unexpected, wire::Connection, Client};

pub(super) struct ChatModels {
    pub(super) model: Option<String>,
    pub(super) default: String,
    pub(super) choices: Option<Vec<String>>,
    pub(super) claude_image_limit: Option<u64>,
    workers: Vec<WorkerModel>,
}

impl ChatModels {
    pub(super) fn current(&self) -> &str {
        self.model.as_deref().unwrap_or(&self.default)
    }

    async fn load(address: SocketAddr, thread_id: String) -> Result<Self> {
        let mut connection = Connection::connect(address).await?;
        let catalog = connection.supports(negotiation::CONVERSATION_MODEL_CHOICES) == Some(true);
        let request = if catalog {
            Request::GetConversationModelChoices { thread_id }
        } else {
            Request::GetConversationModel { thread_id }
        };
        let (model, default, choices, claude_image_limit) = match connection.exchange(&request).await? {
            Response::ConversationModelChoices { models, model, default, claude_image_limit } if catalog => {
                (model, default, Some(models), claude_image_limit)
            }
            Response::ConversationModel { model, default } if !catalog => (model, default, None, None),
            response => return Err(unexpected(response)),
        };
        let workers = match connection.exchange(&Request::GetChatModels).await {
            Ok(Response::ChatModels { workers, .. }) => workers,
            _ => Vec::new(),
        };
        Ok(Self { model, default, choices, claude_image_limit, workers })
    }
}

impl Client {
    pub(super) fn chat_settings_panel(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let id = self.selected.as_ref()?;
        if !self.chat_settings_open {
            return None;
        }
        let theme = cx.theme();
        let draft = &self.drafts[id];
        let disabled = self.chat_models_task.is_some()
            || draft.action_pending
            || draft.post.as_ref().is_some_and(|post| post.sending)
            || self.stream_error.is_some()
            || self.transcript.as_ref().is_none_or(|transcript| transcript.active);
        let models = match &self.chat_models {
            Some(Ok(models)) => {
                let group = v_flex().gap_1().child(format!(
                    "{} · {}", self.locale.text("fuzukue-client-front-model"), models.current()
                ));
                let group = match &models.choices {
                    Some(choices) if !choices.is_empty() => {
                        let mut args = fuzukue_i18n::FluentArgs::new();
                        args.set("model", models.default.as_str());
                        group
                            .child(self.model_choice(
                                "chat-model-default".into(),
                                self.locale.format("fuzukue-client-use-default-model", &args),
                                id, None, models.model.is_none(), disabled, cx,
                            ))
                            .children(choices.iter().enumerate().map(|(index, model)| {
                                self.model_choice(
                                    format!("chat-model-{index}"), model.clone(),
                                    id, Some(model.clone()), models.model.as_ref() == Some(model),
                                    disabled, cx,
                                )
                            }))
                    }
                    _ => group.child(self.locale.text("fuzukue-client-models-unavailable")),
                };
                group.children(models.workers.iter().map(|worker| {
                    div().child(format!("{} · {}", worker.workspace, worker.model))
                }))
            }
            Some(Err(error)) => v_flex()
                .text_color(theme.danger)
                .child(self.locale.text("fuzukue-client-models-unavailable"))
                .child(error.clone()),
            None => v_flex().child(self.locale.text("fuzukue-client-models-loading")),
        };
        Some(v_flex().id("chat-settings-content")
            .absolute().right(px(48.)).top(px(50.)).w(px(300.)).max_w_full()
            .occlude().p_3().gap_2().rounded_lg().shadow_md()
            .border_1().border_color(theme.border).bg(theme.background).text_sm()
            .child(self.locale.text("chat-settings-title"))
            .children(self.permission_menu(id, cx))
            .child(models)
            .children(draft.error.as_ref().map(|error| {
                div().text_color(theme.danger).child(error.clone())
            })))
    }

    fn model_choice(
        &self, id: String, label: String, thread: &str, model: Option<String>,
        selected: bool, disabled: bool, cx: &Context<Self>,
    ) -> Button {
        let thread = thread.to_owned();
        Button::new(id).small().ghost().selected(selected).disabled(disabled || selected)
            .label(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.selected.as_ref() == Some(&thread) {
                    this.action(thread.clone(), Request::SetConversationModel {
                        thread_id: thread.clone(), model: model.clone(),
                    }, None, window, cx);
                }
            }))
    }

    pub(super) fn load_chat_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chat_models_task = None;
        if let Some(thread) = self.selected.clone() {
            let address = self.address;
            self.chat_models_task = Some(cx.spawn_in(window, async move |view, cx| {
                let result = ChatModels::load(address, thread.clone()).await;
                let _ = view.update_in(cx, |this, _, cx| {
                    if this.selected.as_ref() == Some(&thread) {
                        this.chat_models = Some(result.map_err(|error| error.to_string()));
                        this.chat_models_task = None;
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn open_chat_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chat_settings_open && self.chat_models_task.is_none()
            && self.selected.as_ref().is_some_and(|id| !self.drafts[id].action_pending)
        {
            self.load_chat_models(window, cx);
        }
        self.chat_settings_open = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::ensure;
    use serde_json::{json, Value};
    use smol::{
        io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader},
        net::TcpListener,
        Timer,
    };
    use std::time::Duration;

    #[test]
    fn older_server_keeps_saved_model_visible_without_requesting_choices() {
        smol::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let address = listener.local_addr()?;
            let old_server = async {
                let (socket, _) = listener.accept().await?;
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                for (op, response) in [
                    ("hello", json!({"type": "error", "code": "invalid_request", "message": "Old server"})),
                    ("get_conversation_model", json!({"type": "conversation_model", "model": "saved", "default": "front"})),
                    ("get_chat_models", json!({"type": "chat_models", "front": "front", "workers": []})),
                ] {
                    line.clear();
                    socket.read_line(&mut line).await?;
                    let request: Value = serde_json::from_str(&line)?;
                    ensure!(request["op"] == op, "Unexpected operation: {request}");
                    socket.get_mut().write_all(format!("{response}\n").as_bytes()).await?;
                }
                Ok::<_, anyhow::Error>(())
            };
            let result = smol::future::race(async {
                let (server, client) = smol::future::zip(
                    old_server, ChatModels::load(address, "thread".into()),
                ).await;
                server?;
                client
            }, async {
                Timer::after(Duration::from_secs(5)).await;
                anyhow::bail!("Timed out communicating with the old server")
            }).await?;
            assert_eq!(result.current(), "saved");
            assert_eq!(result.default, "front");
            assert!(result.choices.is_none());
            assert!(result.claude_image_limit.is_none());
            Ok::<_, anyhow::Error>(())
        }).unwrap();
    }
}
