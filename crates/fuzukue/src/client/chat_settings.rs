use std::net::SocketAddr;

use anyhow::Result;
use fuzukue_server_protocol::{
    negotiation, ConversationBackend, ConversationModelOption, ConversationModelSelection,
    Request, Response, WorkerModel,
};
use gpui_kit::{
    assets::IconName,
    base::{Disableable as _, Selectable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, ActiveTheme as _, Sizable as _,
    },
    div,
    prelude::*,
    Context, Window,
};

use super::{unexpected, wire::Connection, Client};

pub(super) struct ChatModels {
    pub(super) model: Option<String>,
    pub(super) default: String,
    pub(super) current: Option<String>,
    pub(super) choices: Option<Vec<String>>,
    pub(super) claude_image_limit: Option<u64>,
    workers: Vec<WorkerModel>,
    pub(super) settings: Option<ModelSettings>,
}

pub(super) struct ModelSettings {
    pub(super) selection: Option<ConversationModelSelection>,
    pub(super) default: ConversationModelSelection,
    pub(super) next: ConversationModelSelection,
    pub(super) last_used: Option<ConversationModelSelection>,
    pub(super) catalog: Option<Vec<ConversationModelOption>>,
}

impl ChatModels {
    pub(super) fn current(&self) -> &str {
        self.current.as_deref().or(self.model.as_deref()).unwrap_or(&self.default)
    }

    async fn load(address: SocketAddr, thread_id: String, discover: bool) -> Result<Self> {
        let mut connection = Connection::connect(address).await?;
        let settings_supported = connection.supports(negotiation::CONVERSATION_MODEL_SETTINGS) == Some(true);
        let catalog = connection.supports(negotiation::CONVERSATION_MODEL_CHOICES) == Some(true);
        let request = if settings_supported {
            Request::GetConversationModelSettings { thread_id, discover }
        } else if catalog {
            Request::GetConversationModelChoices { thread_id }
        } else {
            Request::GetConversationModel { thread_id }
        };
        let response = connection.exchange(&request).await?;
        let workers = match connection.exchange(&Request::GetChatModels).await {
            Ok(Response::ChatModels { workers, .. }) => workers,
            _ => Vec::new(),
        };
        let (model, default, current, choices, claude_image_limit) = match response {
            Response::ConversationModelChoices { models, model, default, current, claude_image_limit } if catalog => {
                (model, default, current, Some(models), claude_image_limit)
            }
            Response::ConversationModel { model, default } if !catalog => (model, default, None, None, None),
            Response::ConversationModelSettings { selection, default, next, last_used, catalog } if settings_supported => {
                let mut models = Self {
                    model: None, default: String::new(), current: None, choices: None,
                    claude_image_limit: None, workers, settings: None,
                };
                models.update_settings(ModelSettings { selection, default, next, last_used, catalog });
                return Ok(models);
            }
            response => return Err(unexpected(response)),
        };
        Ok(Self { model, default, current, choices, claude_image_limit, workers, settings: None })
    }

    pub(super) fn update_settings(&mut self, mut settings: ModelSettings) {
        self.model = settings.selection.as_ref().map(|item| item.model.clone());
        self.default.clone_from(&settings.default.model);
        self.current = settings.last_used.as_ref().map(|item| item.model.clone());
        self.claude_image_limit = (settings.next.backend
            == Some(ConversationBackend::Claude)).then_some(fuzukue_server_protocol::CLAUDE_IMAGE_LIMIT);
        if settings.catalog.is_none() {
            settings.catalog = self.settings.as_mut().and_then(|previous| previous.catalog.take());
        }
        self.settings = Some(settings);
    }
}

fn backend_label(backend: ConversationBackend) -> &'static str {
    match backend {
        ConversationBackend::Codex => "Codex",
        ConversationBackend::Claude => "Claude",
    }
}

fn model_label(choice: &ConversationModelSelection, default: Option<ConversationBackend>) -> String {
    choice.backend.or(default).map_or_else(|| choice.model.clone(), |backend| {
        format!("{} · {}", backend_label(backend), choice.model)
    })
}

fn effort_label(locale: &fuzukue_i18n::Locale, effort: &str) -> String {
    match effort {
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" => {
            locale.text(&format!("fuzukue-client-model-effort-{effort}")).into()
        }
        _ => effort.to_owned(),
    }
}

impl Client {
    pub(super) fn chat_model_control(&self, cx: &Context<Self>) -> impl IntoElement {
        let label = self.locale.text("fuzukue-client-conversation-model");
        let models = self.chat_models.as_ref().and_then(|result| result.as_ref().ok());
        let next = models.map(|models| match &models.settings {
            Some(settings) => {
                let mut model = model_label(&settings.next, settings.default.backend);
                if let Some(effort) = &settings.next.effort {
                    model.push_str(" · ");
                    model.push_str(&effort_label(&self.locale, effort));
                }
                model
            }
            None => models.model.as_deref().unwrap_or(&models.default).to_owned(),
        });
        let last = models.and_then(|models| {
            if let Some(settings) = &models.settings {
                return settings.last_used.as_ref().map(|choice| model_label(choice, None));
            }
            models.current.clone()
        });
        let used = last.map(|model| {
            let mut args = fuzukue_i18n::FluentArgs::new();
            args.set("model", model);
            self.locale.format("fuzukue-client-last-used-model", &args)
        });
        let label = next.map_or_else(|| label.to_owned(), |model| {
            let mut args = fuzukue_i18n::FluentArgs::new();
            args.set("model", model);
            self.locale.format("fuzukue-client-next-model", &args)
        });
        h_flex().gap_2().flex_wrap()
            .child(Button::new("chat-settings")
                .small().ghost().max_w_full().overflow_hidden()
                .tooltip(label.clone()).label(label).icon(IconName::ChevronDown)
                .selected(self.right_area == Some(super::RightArea::ChatSettings))
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.right_area == Some(super::RightArea::ChatSettings) {
                        this.select_right_area(None, cx);
                    } else {
                        this.open_chat_settings(window, cx);
                    }
                })))
            .children(used.map(|label| div().text_xs().text_color(cx.theme().muted_foreground)
                .child(label)))
    }

    pub(super) fn chat_settings_panel(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let id = self.selected.as_ref()?;
        let theme = cx.theme();
        let draft = &self.drafts[id];
        let disabled = self.chat_models_task.is_some()
            || draft.action_pending
            || draft.post.as_ref().is_some_and(|post| post.sending)
            || self.stream_error.is_some()
            || self.transcript.as_ref().is_none_or(|transcript| transcript.active);
        let models = match &self.chat_models {
            Some(Ok(models)) => {
                let group = v_flex().gap_1();
                let group = if let Some(settings) = &models.settings {
                    group.child(self.model_settings_choices(id, settings, disabled, cx))
                } else {
                    let group = group.child(format!(
                        "{} · {}", self.locale.text("fuzukue-client-front-model"), models.current()
                    ));
                    match &models.choices {
                        Some(choices) if !choices.is_empty() => {
                            let mut args = fuzukue_i18n::FluentArgs::new();
                            args.set("model", models.default.as_str());
                            group
                                .child(self.model_choice(
                                    "chat-model-default".into(),
                                    self.locale.format("fuzukue-client-use-default-model", &args),
                                    id, Request::SetConversationModel { thread_id: id.clone(), model: None },
                                    models.model.is_none(), disabled, cx,
                                ))
                                .children(choices.iter().enumerate().map(|(index, model)| {
                                    self.model_choice(
                                        format!("chat-model-{index}"), model.clone(), id,
                                        Request::SetConversationModel { thread_id: id.clone(), model: Some(model.clone()) },
                                        models.model.as_ref() == Some(model), disabled, cx,
                                    )
                                }))
                        }
                        _ => group.child(self.locale.text("fuzukue-client-models-unavailable")),
                    }
                };
                group.when(!models.workers.is_empty(), |group| {
                    group.child(div().mt_2().font_semibold()
                        .child(self.locale.text("fuzukue-client-worker-model")))
                        .children(models.workers.iter().map(|worker| {
                            div().text_color(theme.muted_foreground)
                                .child(format!("{} · {}", worker.workspace, worker.model))
                        }))
                })
            }
            Some(Err(error)) => v_flex()
                .text_color(theme.danger)
                .child(self.locale.text("fuzukue-client-models-unavailable"))
                .child(error.clone()),
            None => v_flex().child(self.locale.text("fuzukue-client-models-loading")),
        };
        Some(v_flex().id("chat-settings-content")
            .h_full().overflow_y_scroll().p_3().gap_2().text_sm()
            .child(div().font_semibold().child(self.locale.text("fuzukue-client-conversation-model")))
            .children(self.permission_menu(id, cx))
            .child(models)
            .children(draft.error.as_ref().map(|error| {
                div().text_color(theme.danger).child(error.clone())
            })))
    }

    fn model_settings_choices(
        &self, thread: &str, settings: &ModelSettings, disabled: bool, cx: &Context<Self>,
    ) -> impl IntoElement {
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("model", model_label(&settings.default, None));
        let mut list = v_flex().gap_1().child(self.settings_choice(
            "chat-model-default".into(), self.locale.format("fuzukue-client-use-default-model", &args),
            thread, None, settings.selection.is_none(), disabled, cx,
        ));
        if self.chat_models_task.is_some() {
            list = list.child(self.locale.text("fuzukue-client-models-loading"));
        }
        let Some(catalog) = &settings.catalog else { return list };
        if catalog.is_empty() {
            return list.child(self.locale.text("fuzukue-client-models-unavailable"));
        }
        for backend in [ConversationBackend::Codex, ConversationBackend::Claude] {
            let mut options = catalog.iter().filter(|option| option.backend == backend).peekable();
            if options.peek().is_none() {
                continue;
            }
            list = list.child(div().mt_2().font_semibold().child(backend_label(backend)));
            for option in options {
                let selected = settings.selection.as_ref().filter(|choice| {
                    choice.backend.or(settings.default.backend) == Some(backend) && choice.model == option.model
                });
                let id = format!("chat-model-{}-{}", backend.as_str(), option.model);
                let choice = ConversationModelSelection {
                    backend: Some(backend), model: option.model.clone(), effort: None,
                };
                list = list.child(self.settings_choice(
                    id.clone(), option.label.clone(), thread, Some(choice.clone()), selected.is_some(), disabled, cx,
                ));
                if let Some(selected) = selected.filter(|_| !option.efforts.is_empty()) {
                    let mut row = h_flex().gap_1().flex_wrap().child(
                        self.locale.text("fuzukue-client-model-effort")
                    ).child(self.settings_choice(
                        format!("{id}-effort-default"),
                        self.locale.text("fuzukue-client-model-effort-default").into(),
                        thread, Some(choice.clone()), selected.effort.is_none(), disabled, cx,
                    ));
                    for effort in &option.efforts {
                        row = row.child(self.settings_choice(
                            format!("{id}-effort-{effort}"), effort_label(&self.locale, effort), thread,
                            Some(ConversationModelSelection { effort: Some(effort.clone()), ..choice.clone() }),
                            selected.effort.as_ref() == Some(effort), disabled, cx,
                        ));
                    }
                    list = list.child(row);
                }
            }
        }
        list
    }

    fn settings_choice(
        &self, id: String, label: String, thread: &str, selection: Option<ConversationModelSelection>,
        selected: bool, disabled: bool, cx: &Context<Self>,
    ) -> Button {
        self.model_choice(
            id, label, thread,
            Request::SetConversationModelSettings { thread_id: thread.to_owned(), selection },
            selected, disabled, cx,
        )
    }

    fn model_choice(
        &self, id: String, label: String, thread: &str, request: Request,
        selected: bool, disabled: bool, cx: &Context<Self>,
    ) -> Button {
        let thread = thread.to_owned();
        Button::new(id).small().ghost().justify_start().selected(selected).disabled(disabled)
            .label(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                if !selected && this.selected.as_ref() == Some(&thread) {
                    this.action(thread.clone(), request.clone(), None, window, cx);
                }
            }))
    }

    pub(super) fn load_chat_models(&mut self, discover: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.chat_models_task = None;
        if let Some(thread) = self.selected.clone() {
            let address = self.address;
            self.chat_models_task = Some(cx.spawn_in(window, async move |view, cx| {
                let mut result = ChatModels::load(address, thread.clone(), discover).await;
                let _ = view.update_in(cx, |this, _, cx| {
                    if this.selected.as_ref() == Some(&thread) {
                        if let (Ok(next), Some(Ok(previous))) = (&mut result, &mut this.chat_models) {
                            if let Some(settings) = next.settings.as_mut().filter(|settings| settings.catalog.is_none()) {
                                settings.catalog = previous.settings.as_mut().and_then(|settings| settings.catalog.take());
                            }
                        }
                        this.chat_models = Some(result.map_err(|error| error.to_string()));
                        this.chat_models_task = None;
                        cx.notify();
                    }
                });
            }));
        }
    }

    pub(super) fn open_chat_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right_area != Some(super::RightArea::ChatSettings)
            && self.selected.as_ref().is_some_and(|id| !self.drafts[id].action_pending)
        {
            self.load_chat_models(true, window, cx);
        }
        self.select_right_area(Some(super::RightArea::ChatSettings), cx);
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
                    old_server, ChatModels::load(address, "thread".into(), true),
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
