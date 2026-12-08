use std::{collections::BTreeMap, net::SocketAddr, time::Duration};

use anyhow::{Result, bail};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{
    CLAUDE_IMAGE_LIMIT, ConversationBackend, ConversationModelOption, ConversationModelSelection,
    ModelRole, Request, Response, negotiation,
};
use gpui_kit::{
    Anchor, AnyElement, Context, Entity, WeakEntity, Window,
    assets::IconName,
    base::{Disableable as _, Selectable as _, StyledExt as _},
    component::{
        ActiveTheme as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::*,
};

use super::{Client, RightArea, unexpected, wire::Connection};

pub(super) struct RoleModels {
    locale: Locale,
    address: SocketAddr,
    thread: Option<String>,
    client: WeakEntity<Client>,
    pub(super) settings: Option<ModelSettings>,
    pub(super) pending: bool,
    error: Option<String>,
}

pub(super) struct ModelSettings {
    pub(super) defaults: BTreeMap<ModelRole, ConversationModelSelection>,
    pub(super) overrides: BTreeMap<ModelRole, ConversationModelSelection>,
    catalog: Vec<ConversationModelOption>,
}

impl RoleModels {
    pub(super) fn open(
        client: &Client,
        thread: Option<String>,
        cx: &mut Context<Client>,
    ) -> Entity<Self> {
        let address = client.address;
        let locale = client.locale;
        let owner = cx.weak_entity();
        cx.new(|cx: &mut Context<Self>| {
            let request = Request::GetRoleModelSettings {
                thread_id: thread.clone(),
                discover: true,
            };
            cx.spawn(async move |view, cx| {
                let result = role_command(address, &request).await;
                let _ = view.update(cx, |this, cx| this.receive(result, cx));
            })
            .detach();
            Self {
                locale,
                address,
                thread,
                client: owner,
                settings: None,
                pending: true,
                error: None,
            }
        })
    }

    fn receive(&mut self, result: Result<Response>, cx: &mut Context<Self>) {
        self.pending = false;
        self.error = None;
        match result {
            Ok(Response::RoleModelSettings {
                defaults,
                overrides,
                catalog,
            }) if ModelRole::ALL
                .iter()
                .all(|role| defaults.contains_key(role)) =>
            {
                let catalog = catalog
                    .or_else(|| self.settings.take().map(|settings| settings.catalog))
                    .unwrap_or_default();
                self.settings = Some(ModelSettings {
                    defaults,
                    overrides,
                    catalog,
                });
            }
            result => {
                let key = match result {
                    Ok(Response::Error { code, .. }) if code == "conversation_model" => {
                        "fuzukue-client-model-selection-failed"
                    }
                    _ if self.settings.is_some() => "fuzukue-client-model-selection-failed",
                    _ => "fuzukue-client-models-unavailable",
                };
                self.error = Some(self.locale.text(key).into());
            }
        }
        cx.notify();
    }

    fn save(
        &mut self,
        role: ModelRole,
        selection: Option<ConversationModelSelection>,
        cx: &mut Context<Self>,
    ) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        let address = self.address;
        let thread = self.thread.clone();
        let client = self.client.clone();
        cx.spawn(async move |view, cx| {
            let request = Request::SetRoleModel {
                thread_id: thread.clone(),
                role,
                selection,
            };
            let result = role_command(address, &request).await;
            if let Ok(Response::RoleModelSettings { defaults, .. }) = &result {
                let _ = client.update(cx, |client, cx| {
                    if let Some(panel) = client
                        .chat_role_models
                        .as_ref()
                        .filter(|_| thread.is_none())
                    {
                        panel.update(cx, |panel, cx| {
                            if let Some(settings) = panel.settings.as_mut() {
                                settings.defaults.clone_from(defaults);
                                cx.notify();
                            }
                        });
                    }
                    if role == ModelRole::Front
                        && thread
                            .as_ref()
                            .is_none_or(|thread| client.selected.as_ref() == Some(thread))
                    {
                        client.load_chat_image_limit(cx);
                    }
                });
            }
            let _ = view.update(cx, |this, cx| this.receive(result, cx));
        })
        .detach();
        cx.notify();
    }

    fn role_row(
        &self,
        role: ModelRole,
        settings: &ModelSettings,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let locale = &self.locale;
        let prefix = if self.thread.is_some() {
            "chat"
        } else {
            "global"
        };
        let id = format!("{prefix}-model-{}", role.as_str());
        let label = locale.text(match role {
            ModelRole::Front => "fuzukue-client-model-role-front",
            ModelRole::Light => "fuzukue-client-model-role-light",
            ModelRole::Heavy => "fuzukue-client-model-role-heavy",
            ModelRole::Consult => "fuzukue-client-model-role-consult",
            ModelRole::Bulk => "fuzukue-client-model-role-bulk",
        });
        let default = &settings.defaults[&role];
        let selection = settings.overrides.get(&role);
        let mut heading = h_flex()
            .justify_between()
            .gap_2()
            .child(div().font_semibold().child(label));
        if self.thread.is_some() {
            let choice = default.clone();
            heading =
                heading.child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new(format!("{id}-inherit"))
                                .small()
                                .ghost()
                                .label(locale.text("fuzukue-client-model-inherit"))
                                .selected(selection.is_none())
                                .disabled(self.pending)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.settings.as_ref().is_some_and(|settings| {
                                        settings.overrides.contains_key(&role)
                                    }) {
                                        this.save(role, None, cx);
                                    }
                                })),
                        )
                        .child(
                            Button::new(format!("{id}-override"))
                                .small()
                                .ghost()
                                .label(locale.text("fuzukue-client-model-override"))
                                .selected(selection.is_some())
                                .disabled(self.pending)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.settings.as_ref().is_some_and(|settings| {
                                        !settings.overrides.contains_key(&role)
                                    }) {
                                        this.save(role, Some(choice.clone()), cx);
                                    }
                                })),
                        ),
                );
        }

        let editable = if self.thread.is_some() {
            selection
        } else {
            Some(default)
        };
        v_flex()
            .gap_1()
            .child(heading)
            .children(editable.map(|choice| self.model_fields(&id, role, choice, settings, cx)))
    }

    fn model_fields(
        &self,
        id: &str,
        role: ModelRole,
        choice: &ConversationModelSelection,
        settings: &ModelSettings,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let model = settings
            .catalog
            .iter()
            .find(|option| Some(option.backend) == choice.backend && option.model == choice.model);
        let model_options = settings
            .catalog
            .iter()
            .map(|option| {
                let selected =
                    Some(option.backend) == choice.backend && option.model == choice.model;
                let selection = ConversationModelSelection {
                    backend: Some(option.backend),
                    model: option.model.clone(),
                    effort: choice
                        .effort
                        .clone()
                        .filter(|effort| option.efforts.contains(effort)),
                };
                (
                    model_label(selection.backend, &option.label),
                    selected,
                    selection,
                )
            })
            .collect();
        let effort_options = std::iter::once(None)
            .chain(
                model
                    .into_iter()
                    .flat_map(|option| option.efforts.iter().cloned().map(Some)),
            )
            .map(|effort| {
                (
                    effort_label(&self.locale, effort.as_deref()),
                    choice.effort == effort,
                    ConversationModelSelection {
                        effort,
                        ..choice.clone()
                    },
                )
            })
            .collect();
        let model_field = self.locale.text("fuzukue-client-model-field");
        let effort_field = self.locale.text("fuzukue-client-model-effort");
        let current = model_label(
            choice.backend,
            model.map_or(choice.model.as_str(), |option| &option.label),
        );

        h_flex()
            .items_end()
            .gap_2()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_xs().child(model_field))
                    .child(self.dropdown(
                        format!("{id}-model"),
                        model_field,
                        current,
                        role,
                        model_options,
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_xs().child(effort_field))
                    .child(self.dropdown(
                        format!("{id}-effort"),
                        effort_field,
                        effort_label(&self.locale, choice.effort.as_deref()),
                        role,
                        effort_options,
                        cx,
                    )),
            )
    }

    fn dropdown(
        &self,
        id: String,
        field: &str,
        current: String,
        role: ModelRole,
        options: Vec<(String, bool, ConversationModelSelection)>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let view = cx.weak_entity();
        Button::new(id.clone())
            .outline()
            .small()
            .w_full()
            .justify_start()
            .label(current.clone())
            .icon(IconName::ChevronDown)
            .tooltip(current)
            .accessibility_label(field.to_owned())
            .disabled(self.pending || options.iter().all(|(_, selected, _)| *selected))
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                for (index, (label, checked, selection)) in options.iter().enumerate() {
                    let option_id = format!("{id}-option-{index}");
                    let label = label.clone();
                    let view = view.clone();
                    let selection = selection.clone();
                    let checked = *checked;
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            div().id(option_id.clone()).child(label.clone())
                        })
                        .checked(checked)
                        .on_click(move |_, _, cx| {
                            if !checked {
                                let _ = view.update(cx, |this, cx| {
                                    this.save(role, Some(selection.clone()), cx)
                                });
                            }
                        }),
                    );
                }
                menu
            })
            .into_any_element()
    }
}

impl Render for RoleModels {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .text_sm()
            .children(
                self.settings.as_ref().into_iter().flat_map(|settings| {
                    ModelRole::ALL.map(|role| self.role_row(role, settings, cx))
                }),
            )
            .when(self.settings.is_none() && self.pending, |panel| {
                panel.child(self.locale.text("fuzukue-client-models-loading"))
            })
            .children(
                self.error
                    .as_ref()
                    .map(|error| div().text_color(cx.theme().danger).child(error.clone())),
            )
    }
}

fn model_label(backend: Option<ConversationBackend>, label: &str) -> String {
    match backend {
        Some(ConversationBackend::Claude) => format!("Claude · {label}"),
        Some(ConversationBackend::Codex) => format!("Codex · {label}"),
        None => label.to_owned(),
    }
}

fn effort_label(locale: &Locale, effort: Option<&str>) -> String {
    let key = match effort {
        None => "fuzukue-client-model-effort-default",
        Some("none") => "fuzukue-client-model-effort-none",
        Some("minimal") => "fuzukue-client-model-effort-minimal",
        Some("low") => "fuzukue-client-model-effort-low",
        Some("medium") => "fuzukue-client-model-effort-medium",
        Some("high") => "fuzukue-client-model-effort-high",
        Some("xhigh") => "fuzukue-client-model-effort-xhigh",
        Some("max") => "fuzukue-client-model-effort-max",
        Some(effort) => return effort.to_owned(),
    };
    locale.text(key).into()
}

async fn role_command(address: SocketAddr, request: &Request) -> Result<Response> {
    let mut connection = Connection::connect(address).await?;
    if connection.supports(negotiation::ROLE_MODEL_SETTINGS) != Some(true) {
        bail!("The server does not support role model settings");
    }
    connection.send(request).await?;
    // Discovery may take up to eight seconds on the server.
    smol::future::race(connection.receive(), async {
        smol::Timer::after(Duration::from_secs(12)).await;
        bail!("The server did not respond to the model settings request in time")
    })
    .await
}

async fn chat_image_limit(address: SocketAddr, thread_id: String) -> Result<Option<u64>> {
    let mut connection = Connection::connect(address).await?;
    let request = if connection.supports(negotiation::CONVERSATION_MODEL_SETTINGS) == Some(true) {
        Request::GetConversationModelSettings {
            thread_id,
            discover: false,
        }
    } else if connection.supports(negotiation::CONVERSATION_MODEL_CHOICES) == Some(true) {
        Request::GetConversationModelChoices { thread_id }
    } else {
        return Ok(None);
    };
    match connection.exchange(&request).await? {
        Response::ConversationModelSettings { next, .. } => {
            Ok((next.backend == Some(ConversationBackend::Claude)).then_some(CLAUDE_IMAGE_LIMIT))
        }
        Response::ConversationModelChoices {
            claude_image_limit, ..
        } => Ok(claude_image_limit),
        response => Err(unexpected(response)),
    }
}

impl Client {
    pub(super) fn chat_settings_panel(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let id = self.selected.as_ref()?;
        Some(
            v_flex()
                .id("chat-settings-content")
                .h_full()
                .overflow_y_scroll()
                .p_3()
                .gap_3()
                .child(
                    div()
                        .font_semibold()
                        .child(self.locale.text("chat-settings-title")),
                )
                .children(self.permission_menu(id, cx))
                .children(self.chat_role_models.clone())
                .children(
                    self.drafts[id]
                        .error
                        .as_ref()
                        .map(|error| div().text_color(cx.theme().danger).child(error.clone())),
                ),
        )
    }

    pub(super) fn load_chat_image_limit(&mut self, cx: &mut Context<Self>) {
        self.chat_image_limit_task = self.selected.clone().map(|thread| {
            let address = self.address;
            cx.spawn(async move |view, cx| {
                let limit = chat_image_limit(address, thread.clone()).await;
                let _ = view.update(cx, |this, cx| {
                    if this.selected.as_ref() == Some(&thread) {
                        this.chat_image_limit = limit.ok().flatten();
                        this.chat_image_limit_task = None;
                        cx.notify();
                    }
                });
            })
        });
    }

    pub(super) fn reset_chat_role_models(&mut self, cx: &mut Context<Self>) {
        self.chat_role_models = self
            .selected
            .clone()
            .map(|thread| RoleModels::open(self, Some(thread), cx));
    }

    pub(super) fn toggle_chat_settings(&mut self, cx: &mut Context<Self>) {
        if self.right_area == Some(RightArea::ChatSettings) {
            self.select_right_area(None, cx);
            self.chat_role_models = None;
        } else if self.selected.is_some() {
            self.reset_chat_role_models(cx);
            self.select_right_area(Some(RightArea::ChatSettings), cx);
        }
    }
}
