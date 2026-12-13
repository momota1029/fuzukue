use crate::sizes::{CONTROL_HEIGHT, ICON_SIZE, TARGET_GAP, TOUCH_TARGET, touch_button};

use gpui_kit::component::scroll::ScrollableElement as _;
use std::{collections::BTreeMap, net::SocketAddr, time::Duration};

use anyhow::{Result, bail};
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{
    CLAUDE_IMAGE_LIMIT, ConversationBackend, ConversationModelOption, ConversationModelSelection,
    ACTIVE_JOB_LIMIT_RANGE, TORYO_SLOTS_PER_WORKSPACE_RANGE, ChatDefaults, ModelRole, PermissionMode, Request, Response, negotiation,
};
use gpui_kit::{
    Anchor, AnyElement, Context, Entity, WeakEntity, Window,
    assets::IconName,
    base::{Button as BaseButton, Disableable as _, NumberInput, StyledExt as _},
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    div, px,
    prelude::*,
};

use super::{Client, permission_label, unexpected, wire::Connection};

pub(super) struct ChatDefaultsPanel {
    locale: Locale,
    address: SocketAddr,
    settings: Option<ChatDefaults>,
    workspace_slots_supported: bool,
    limit_input: Option<Entity<InputState>>,
    pending: bool,
    error: Option<&'static str>,
}

impl ChatDefaultsPanel {
    pub(super) fn open(client: &Client, cx: &mut Context<Client>) -> Entity<Self> {
        cx.new(|cx| {
            let mut panel = Self {
                locale: client.locale,
                address: client.address,
                settings: None,
                workspace_slots_supported: false,
                limit_input: None,
                pending: false,
                error: None,
            };
            panel.request(Request::GetChatDefaults, cx);
            panel
        })
    }

    fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let result = async {
                let mut connection = Connection::connect(address).await?;
                if connection.supports(negotiation::CHAT_DEFAULTS) != Some(true) {
                    bail!("The server does not support chat defaults");
                }
                let workspace_slots_supported =
                    connection.supports(negotiation::TORYO_WORKSPACE_SLOTS) == Some(true);
                Ok::<_, anyhow::Error>((connection.exchange(&request).await?, workspace_slots_supported))
            }
            .await;
            let _ = view.update(cx, |panel, cx| {
                panel.pending = false;
                if let Ok((Response::ChatDefaults { settings }, workspace_slots_supported)) = result {
                    panel.workspace_slots_supported = workspace_slots_supported;
                    panel.settings = Some(settings);
                } else {
                    panel.error = Some(if panel.settings.is_some() {
                        "fuzukue-client-chat-defaults-save-failed"
                    } else {
                        "fuzukue-client-chat-defaults-unavailable"
                    });
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn workspace_slots_dropdown(&self, current: u32, cx: &Context<Self>) -> AnyElement {
        let label = self.locale.text("fuzukue-client-workspace-slots");
        let view = cx.weak_entity();
        touch_button("workspace-slots")
            .outline()
            .label(current.to_string())
            .icon(IconName::ChevronDown)
            .accessibility_label(label)
            .disabled(self.pending)
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                for slots in TORYO_SLOTS_PER_WORKSPACE_RANGE {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            div()
                                .id(format!("workspace-slots-{slots}"))
                                .min_h(px(44.))
                                .flex()
                                .items_center()
                                .child(slots.to_string())
                        })
                        .checked(slots == current)
                        .on_click(move |_, _, cx| {
                            if slots != current {
                                let _ = view.update(cx, |panel, cx| {
                                    panel.request(
                                        Request::SetChatDefaults {
                                            default_permission_mode: None,
                                            max_active_jobs_per_thread: None,
                                            toryo_slots_per_workspace: Some(slots),
                                        },
                                        cx,
                                    )
                                });
                            }
                        }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn permission_dropdown(&self, current: PermissionMode, cx: &Context<Self>) -> AnyElement {
        let locale = self.locale;
        let view = cx.weak_entity();
        touch_button("default-permission-mode")
            .outline()
            .label(permission_label(&locale, current))
            .icon(IconName::ChevronDown)
            .accessibility_label(locale.text("fuzukue-client-default-permission-mode"))
            .disabled(self.pending)
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                for (index, mode) in PermissionMode::LEVELS.into_iter().enumerate() {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            div()
                                .id(format!("default-permission-mode-{index}"))
                                .min_h(crate::sizes::ROW_HEIGHT).flex().items_center()
                                .child(permission_label(&locale, mode))
                        })
                        .checked(mode == current)
                        .on_click(move |_, _, cx| {
                            if mode != current {
                                let _ = view.update(cx, |panel, cx| {
                                    panel.request(
                                        Request::SetChatDefaults {
                                            default_permission_mode: Some(mode),
                                            max_active_jobs_per_thread: None,
                                            toryo_slots_per_workspace: None,
                                        },
                                        cx,
                                    )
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

impl Render for ChatDefaultsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        let mut panel = v_flex().gap_2().text_sm();
        if let Some(settings) = self.settings {
            let input = self
                .limit_input
                .get_or_insert_with(|| {
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .default_value(settings.max_active_jobs_per_thread.to_string())
                            .step(1.)
                            .min(f64::from(*ACTIVE_JOB_LIMIT_RANGE.start()))
                            .max(f64::from(*ACTIVE_JOB_LIMIT_RANGE.end()))
                    })
                })
                .clone();
            let label = locale.text("fuzukue-client-active-job-limit");
            let decrease = locale.text("fuzukue-client-decrease-active-job-limit");
            let increase = locale.text("fuzukue-client-increase-active-job-limit");
            let hover = cx.theme().secondary_hover;
            panel = panel
                .child(
                    v_flex()
                        .gap_1()
                        .child(locale.text("fuzukue-client-default-permission-mode"))
                        .child(self.permission_dropdown(settings.default_permission_mode, cx)),
                )
                .child(
                    v_flex().gap_1().child(label).child(
                        h_flex()
                            .flex_wrap()
                            .gap(TARGET_GAP)
                            .child(
                                div().id("active-job-limit")
                                    .w(TOUCH_TARGET * 3. + TARGET_GAP * 2.)
                                    .child(
                                        NumberInput::new(&input)
                                            .h(CONTROL_HEIGHT)
                                            .accessibility_label(label)
                                            .disabled(self.pending)
                                            .decrement_button(move |button| {
                                                job_limit_stepper(button, IconName::Minus, decrease, hover)
                                                    .mr(TARGET_GAP)
                                            })
                                            .increment_button(move |button| {
                                                job_limit_stepper(button, IconName::Plus, increase, hover)
                                                    .ml(TARGET_GAP)
                                            })
                                            .input(Input::new(&input).h_full().disabled(self.pending)),
                                    ),
                            )
                            .child(
                                touch_button("save-active-job-limit")
                                    .outline()
                                    .label(locale.text("fuzukue-client-connection-save"))
                                    .disabled(self.pending)
                                    .on_click(cx.listener(move |panel, _, _, cx| {
                                        let value = input.read(cx).value();
                                        match value.trim().parse::<u32>() {
                                            Ok(limit)
                                                if ACTIVE_JOB_LIMIT_RANGE.contains(&limit) =>
                                            {
                                                panel.request(
                                                    Request::SetChatDefaults {
                                                        default_permission_mode: None,
                                                        max_active_jobs_per_thread: Some(limit),
                                                        toryo_slots_per_workspace: None,
                                                    },
                                                    cx,
                                                );
                                            }
                                            _ => {
                                                panel.error =
                                                    Some("fuzukue-client-active-job-limit-invalid");
                                                cx.notify();
                                            }
                                        }
                                    })),
                            ),
                    ),
                )
                .children(self.workspace_slots_supported.then(|| {
                    v_flex()
                        .gap_1()
                        .child(locale.text("fuzukue-client-workspace-slots"))
                        .child(self.workspace_slots_dropdown(settings.toryo_slots_per_workspace, cx))
                        .child(div().text_xs().child(locale.text("fuzukue-client-workspace-slots-help")))
                }));
        }
        panel.children(
            self.error
                .map(|key| div().text_color(cx.theme().danger).child(locale.text(key))),
        )
    }
}

fn job_limit_stepper(
    button: BaseButton,
    icon: IconName,
    label: &'static str,
    hover: gpui_kit::Hsla,
) -> BaseButton {
    button
        .size(TOUCH_TARGET)
        .rounded_md()
        .hover(move |style| style.bg(hover))
        .accessibility_label(label)
        .child(Icon::new(icon).with_size(ICON_SIZE))
}

pub(super) struct RoleModels {
    locale: Locale,
    address: SocketAddr,
    thread: Option<String>,
    client: WeakEntity<Client>,
    pub(super) settings: Option<ModelSettings>,
    pub(super) pending: bool,
    pub(super) discovering: bool,
    error: Option<String>,
}

pub(super) struct ModelSettings {
    pub(super) defaults: BTreeMap<ModelRole, ConversationModelSelection>,
    pub(super) overrides: BTreeMap<ModelRole, ConversationModelSelection>,
    pub(super) catalog: Vec<ConversationModelOption>,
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
            let scope = thread.clone();
            cx.spawn(async move |view, cx| {
                let result = load_models(address, scope, |frame| {
                    view.update(cx, |this, cx| {
                        if let Response::RoleModelCatalog { models, .. } = frame {
                            if let Some(settings) = this.settings.as_mut() {
                                // A save may already have changed the selection.
                                settings.catalog.extend(models);
                                settings.catalog.sort_by_key(|m| m.backend == ConversationBackend::Claude);
                                cx.notify();
                            }
                        } else {
                            this.discovering = matches!(frame, Response::RoleModelSettings { catalog: None, .. });
                            this.receive(Ok(frame), cx);
                        }
                    })?;
                    Ok(())
                }).await;
                let _ = view.update(cx, |this, cx| {
                    this.discovering = false;
                    if result.is_err() {
                        if this.settings.is_none() {
                            this.pending = false;
                        }
                        this.error = Some(this.locale.text("fuzukue-client-models-unavailable").into());
                    }
                    cx.notify();
                });
            })
            .detach();
            Self {
                locale,
                address,
                thread,
                client: owner,
                settings: None,
                pending: true,
                discovering: false,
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
        let editable = self.thread.is_none() || selection.is_some();
        v_flex()
            .gap_1()
            .child(div().font_semibold().child(label))
            .child(self.model_fields(
                &id,
                role,
                selection.unwrap_or(default),
                editable,
                settings,
                cx,
            ))
    }

    fn model_fields(
        &self,
        id: &str,
        role: ModelRole,
        choice: &ConversationModelSelection,
        editable: bool,
        settings: &ModelSettings,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let model = settings
            .catalog
            .iter()
            .find(|option| Some(option.backend) == choice.backend && option.model == choice.model);
        let inherit = self.locale.text("fuzukue-client-model-inherit");
        let mut model_options = Vec::new();
        if self.thread.is_some() {
            model_options.push((inherit.to_string(), !editable, None));
        }
        model_options.extend(settings.catalog.iter().map(|option| {
            let selected =
                editable && Some(option.backend) == choice.backend && option.model == choice.model;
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
                Some(selection),
            )
        }));
        if self.thread.is_some() && !editable && model.is_none() && choice.backend.is_some() {
            model_options.push((
                model_label(choice.backend, &choice.model),
                false,
                Some(choice.clone()),
            ));
        }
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
                    Some(ConversationModelSelection {
                        effort,
                        ..choice.clone()
                    }),
                )
            })
            .collect();
        let model_field = self.locale.text("fuzukue-client-model-field");
        let effort_field = self.locale.text("fuzukue-client-model-effort");
        let label = model_label(
            choice.backend,
            model.map_or(choice.model.as_str(), |option| &option.label),
        );
        let current = if editable {
            label
        } else {
            format!("{inherit} · {label}")
        };

        h_flex()
            .items_end()
            .gap_2()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(self.dropdown(
                        format!("{id}-model"),
                        model_field,
                        current,
                        role,
                        model_options,
                        cx,
                    )),
            )
            .children(editable.then(|| {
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
                    ))
            }))
    }

    fn dropdown(
        &self,
        id: String,
        field: &str,
        current: String,
        role: ModelRole,
        options: Vec<(String, bool, Option<ConversationModelSelection>)>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let view = cx.weak_entity();
        touch_button(id.clone())
            .outline()
            .w_full()
            .justify_start()
            .label(current.clone())
            .icon(IconName::ChevronDown)
            .tooltip(current)
            .accessibility_label(field.to_owned())
            .disabled(self.pending || options.iter().all(|(_, selected, _)| *selected))
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                menu = menu.scrollable(true);
                for (index, (label, checked, selection)) in options.iter().enumerate() {
                    let option_id = format!("{id}-option-{index}");
                    let label = label.clone();
                    let view = view.clone();
                    let selection = selection.clone();
                    let checked = *checked;
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            h_flex().id(option_id.clone()).min_h(crate::sizes::ROW_HEIGHT).child(label.clone())
                        })
                        .checked(checked)
                        .on_click(move |_, _, cx| {
                            if !checked {
                                let _ = view
                                    .update(cx, |this, cx| this.save(role, selection.clone(), cx));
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
            .when((self.settings.is_none() && self.pending) || self.discovering, |panel| {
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

async fn load_models(
    address: SocketAddr,
    thread_id: Option<String>,
    mut receive: impl FnMut(Response) -> Result<()>,
) -> Result<()> {
    // Only retry a stale read before publishing the first frame.
    let mut idle = super::wire::take_models(address);
    let (mut connection, first) = loop {
        let reused = idle.is_some();
        let mut connection = match idle.take() {
            Some(connection) => connection,
            None => Connection::connect(address).await?,
        };
        let request = if connection.supports(negotiation::ROLE_MODEL_STREAM) == Some(true) {
            Request::StreamRoleModelSettings { thread_id: thread_id.clone() }
        } else {
            Request::GetRoleModelSettings { thread_id: thread_id.clone(), discover: true }
        };
        match role_exchange(&mut connection, &request).await {
            Ok(response) => break (connection, response),
            Err(err) if reused && super::wire::transient(&err) => continue,
            Err(err) => return Err(err),
        }
    };
    let partial = matches!(first, Response::RoleModelSettings { catalog: None, .. })
        && connection.supports(negotiation::ROLE_MODEL_STREAM) == Some(true);
    receive(first)?;
    if partial {
        let mut previous = None;
        for _ in 0..2 {
            let page = model_reply(&mut connection).await?;
            match &page {
                Response::RoleModelCatalog { backend, models }
                    if Some(*backend) != previous && models.iter().all(|m| m.backend == *backend) => {
                        previous = Some(*backend);
                    }
                _ => bail!("Invalid model catalog response"),
            }
            receive(page)?;
        }
    }
    super::wire::put_models(address, connection);
    Ok(())
}

async fn role_command(address: SocketAddr, request: &Request) -> Result<Response> {
    let mut connection = Connection::connect(address).await?;
    let reply = role_exchange(&mut connection, request).await?;
    super::wire::put_models(address, connection);
    Ok(reply)
}

async fn role_exchange(connection: &mut Connection, request: &Request) -> Result<Response> {
    if connection.supports(negotiation::ROLE_MODEL_SETTINGS) != Some(true) {
        bail!("The server does not support role model settings");
    }
    connection.send(request).await?;
    model_reply(connection).await
}

async fn model_reply(connection: &mut Connection) -> Result<Response> {
    // Discovery may take up to eight seconds on the server.
    smol::future::race(connection.receive(), async {
        smol::Timer::after(Duration::from_secs(12)).await;
        bail!("The server did not respond to the model settings request in time")
    })
    .await
}

async fn chat_image_limit(address: SocketAddr, thread_id: String) -> Result<Option<u64>> {
    let mut connection = Connection::connect(address).await?;
    let Some(request) = image_limit_request(&connection, thread_id) else {
        return Ok(None);
    };
    image_limit(connection.exchange(&request).await?)
}

pub(super) fn image_limit_request(connection: &Connection, thread_id: String) -> Option<Request> {
    if connection.supports(negotiation::CONVERSATION_MODEL_SETTINGS) == Some(true) {
        Some(Request::GetConversationModelSettings { thread_id, discover: false })
    } else if connection.supports(negotiation::CONVERSATION_MODEL_CHOICES) == Some(true) {
        Some(Request::GetConversationModelChoices { thread_id })
    } else {
        None
    }
}

pub(super) fn image_limit(response: Response) -> Result<Option<u64>> {
    match response {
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
    pub(super) fn chat_settings_panel(&self, height: gpui_kit::Pixels, cx: &Context<Self>) -> Option<impl IntoElement> {
        let id = self.selected.as_ref()?;
        Some(
            v_flex()
                .max_h(height)
                .min_h_0()
                .child(
                    div()
                        .px_3().pt_3()
                        .font_semibold()
                        .child(self.locale.text("chat-settings-title")),
                )
                .child(v_flex()
                .id("chat-settings-content")
                .flex_1().min_h_0()
                .overflow_y_scrollbar().id("chat-settings-content")
                .p_3().gap_3()
                .children(self.permission_menu(id, cx))
                .children(self.chat_role_models.clone())
                .children(
                    self.drafts[id]
                        .error
                        .as_ref()
                        .map(|error| div().text_color(cx.theme().danger).child(error.clone())),
                )),
        )
    }

    pub(super) fn load_chat_image_limit(&mut self, cx: &mut Context<Self>) {
        if let Some(thread) = self.selected.clone() {
            let address = self.address;
            self.install_image_limit(thread.clone(), async move {
                chat_image_limit(address, thread).await.ok().flatten()
            }, cx);
        }
    }

    pub(super) fn install_image_limit(
        &mut self, thread: String, limit: impl std::future::Future<Output = Option<u64>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.chat_image_limit_task = Some(cx.spawn(async move |view, cx| {
            let limit = limit.await;
            let _ = view.update(cx, |this, cx| {
                if this.selected.as_ref() == Some(&thread) {
                    this.chat_image_limit = limit;
                    this.chat_image_limit_task = None;
                    cx.notify();
                }
            });
        }));
    }
}
