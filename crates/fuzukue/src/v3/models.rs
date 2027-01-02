//! Edit a local draft of the server-wide model policy. Only Save writes it.
//! A stale revision never replaces newer settings or erases the draft.
use crate::appearance::rgb;
use fuzukue_v3::routing::{Crew, Family, Improve, Pace, Routing};
use fuzukue_v3::{wire::Endpoint, FastMode, ModelOption, ModelRule, Models, Reply, Request};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex, Icon, Sizable as _,
    },
    div,
    prelude::*,
    px, relative, App, Context, Entity, ScrollHandle, Window,
};
use std::rc::Rc;

const GREEN: u32 = 0x126759;
const MUTED: u32 = 0x657876;
const LINE: u32 = 0xdfe6e3;
const ERROR: u32 = 0xa2372b;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Scope,
    Condition,
    Model,
    Effort,
}

pub(super) fn effort_label(effort: &str) -> String {
    // Keep every key visible to locale extraction and validation.
    match effort {
        "" => tr!("fuzukue-client-model-effort-default"),
        "none" => tr!("fuzukue-client-model-effort-none"),
        "minimal" => tr!("fuzukue-client-model-effort-minimal"),
        "low" => tr!("fuzukue-client-model-effort-low"),
        "medium" => tr!("fuzukue-client-model-effort-medium"),
        "high" => tr!("fuzukue-client-model-effort-high"),
        "xhigh" => tr!("fuzukue-client-model-effort-xhigh"),
        "max" => tr!("fuzukue-client-model-effort-max"),
        other => other,
    }
    .to_owned()
}

pub(super) fn supports_fast(catalog: &[ModelOption], id: &str) -> bool {
    catalog.iter().any(|m| m.model == id && m.supports_fast)
}

pub(super) fn fast_button(id: String, enabled: bool) -> Button {
    Button::new(id)
        .label("Fast")
        .toggled(enabled)
        .tooltip(tr!("v3-model-fast-help"))
        .accessibility_label(if enabled {
            tr!("v3-model-fast-off")
        } else {
            tr!("v3-model-fast-on")
        })
        .when(enabled, |b| b.primary())
}

pub(super) fn model_label(model: &str, effort: &str, fast: bool) -> String {
    let mut name = model.to_owned();
    if !effort.is_empty() {
        name.push_str(&format!(" · {}", effort_label(effort)));
    }
    if fast {
        name.push_str(" · Fast");
    }
    name
}

fn presets() -> Vec<(String, String)> {
    [
        "v3-task-light",
        "v3-task-heavy",
        "v3-task-consult",
        "v3-task-bulk",
        "v3-task-writing",
        "v3-task-revising",
        "v3-task-proofreading",
        "v3-task-summarizing",
        "v3-task-research",
    ]
    .into_iter()
    .map(|key| {
        // Save readable conditions so older clients can display the same policy.
        (
            fuzukue_i18n::Locale::JAPANESE.text(key).to_owned(),
            crate::i18n::current().text(key).to_owned(),
        )
    })
    .collect()
}

struct Row {
    app: String,
    condition: Entity<InputState>,
    model: Entity<InputState>,
    effort: String,
    fast: bool,
}

enum Status {
    Ready,
    Loading,
    Saving,
    Saved,
    Conflict,
    Failed(String),
}

pub(super) struct Panel {
    endpoint: Endpoint,
    demo: bool,
    apps: Rc<Vec<(String, String)>>,
    revision: Option<String>,
    stored: Models,
    routing: Option<Routing>,
    stored_policy: Option<Routing>,
    default: Entity<InputState>,
    rows: Vec<Row>,
    default_effort: String,
    default_fast: bool,
    fast_mode: Option<FastMode>,
    stored_mode: Option<FastMode>,
    pub(super) catalog: Vec<ModelOption>,
    legacy: bool,
    advanced: bool,
    querying: bool,
    scroll: ScrollHandle,
    status: Status,
}

impl Panel {
    pub(super) fn new(
        endpoint: Endpoint,
        demo: bool,
        mut apps: Vec<(String, String)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        apps.insert(0, (String::new(), tr!("v3-global").to_owned()));
        let mut panel = Self {
            endpoint,
            demo,
            apps: Rc::new(apps),
            revision: None,
            stored: Models::default(),
            routing: None,
            stored_policy: None,
            default: Self::field("", tr!("v3-cli-default"), w, cx),
            rows: vec![],
            catalog: vec![],
            default_effort: String::new(),
            default_fast: false,
            fast_mode: None,
            stored_mode: None,
            legacy: false,
            advanced: false,
            querying: false,
            scroll: ScrollHandle::new(),
            status: Status::Ready,
        };
        panel.request(Request::Models, w, cx);
        panel
    }

    fn field(
        value: &str,
        placeholder: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(placeholder)
                .validate(|text, _| !text.contains("sk-or-"))
                .default_value(value.to_owned())
        });
        cx.subscribe(&input, |panel, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                // Effort and speed belong to one model, including in the
                // advanced text editor and the catalog-unavailable fallback.
                if input.entity_id() == panel.default.entity_id() {
                    panel.default_effort.clear();
                    panel.default_fast = false;
                } else if let Some(row) = panel
                    .rows
                    .iter_mut()
                    .find(|r| r.model.entity_id() == input.entity_id())
                {
                    row.effort.clear();
                    row.fast = false;
                }
                cx.notify()
            }
        })
        .detach();
        input
    }

    fn row(rule: &ModelRule, w: &mut Window, cx: &mut Context<Self>) -> Row {
        Row {
            app: rule.app.clone(),
            condition: Self::field(&rule.condition, tr!("v3-condition-example"), w, cx),
            model: Self::field(&rule.model, tr!("v3-model-name"), w, cx),
            effort: rule.effort.clone(),
            fast: rule.fast,
        }
    }

    fn draft(&self, cx: &App) -> Models {
        Models {
            default: self.default.read(cx).value().to_string(),
            effort: self.default_effort.clone(),
            fast: self.default_fast,
            rules: self
                .rows
                .iter()
                .map(|r| ModelRule {
                    app: r.app.clone(),
                    condition: r.condition.read(cx).value().to_string(),
                    model: r.model.read(cx).value().to_string(),
                    effort: r.effort.clone(),
                    fast: r.fast,
                })
                .collect(),
        }
    }

    pub(super) fn unsaved(&self, cx: &App) -> bool {
        self.busy()
            || self.routing != self.stored_policy
            || self.stored != self.draft(cx)
            || self.fast_mode != self.stored_mode
    }

    fn routing_choices(&self, p: &Routing, disabled: bool, cx: &Context<Self>) -> impl IntoElement {
        let disabled = disabled || self.revision.is_none();
        let mut block = v_flex().flex_none().gap_2();
        macro_rules! choices {
            ($name:expr,$field:ident,$items:expr) => {{
                let mut row = h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(div().w(px(94.)).font_semibold().child($name));
                for (value, label) in $items {
                    let active = p.$field == value;
                    row = row.child(
                        Button::new(format!("model-policy-{}-{value:?}", stringify!($field)))
                            .small()
                            .label(label)
                            .disabled(disabled)
                            .toggled(active)
                            .when(active, |b| b.primary())
                            .on_click(cx.listener(move |view, _, w, cx| {
                                if !view.busy() && !w.has_marked_text(cx) && view.revision.is_some()
                                {
                                    if let Some(r) = &mut view.routing {
                                        r.$field = value.clone();
                                        if r.family != Family::Auto {
                                            r.crew = Crew::Auto;
                                            r.improve = Improve::Off;
                                        }
                                        cx.notify();
                                    }
                                }
                            })),
                    );
                }
                block = block.child(row);
            }};
        }
        choices!(
            tr!("ai-family"),
            family,
            [
                (Family::Auto, tr!("ai-latest")),
                (Family::Astra, "Astra"),
                (Family::Sol, "Sol"),
                (Family::Luna, "Luna"),
                (Family::Terra, "Terra"),
                (Family::Fixed, tr!("ai-fixed"))
            ]
        );
        if p.family != Family::Fixed {
            if p.family == Family::Auto {
                choices!(
                    tr!("ai-crew"),
                    crew,
                    [
                        (Crew::Auto, tr!("v3-speed-auto")),
                        (Crew::Solo, tr!("ai-solo")),
                        (Crew::Lead, tr!("ai-led")),
                        (Crew::Direct, tr!("ai-direct"))
                    ]
                );
                choices!(
                    tr!("ai-improve"),
                    improve,
                    [
                        (Improve::Off, tr!("ai-off")),
                        (Improve::Observe, tr!("ai-observe")),
                        (Improve::Repair, tr!("ai-repair")),
                        (Improve::Active, tr!("ai-active")),
                        (Improve::Astra, tr!("ai-astra"))
                    ]
                );
            }
            if self.advanced {
                let mut efforts = vec![(String::new(), tr!("v3-speed-auto").to_owned())];
                for e in fuzukue_v3::routing::LEVELS
                    .into_iter()
                    .chain(["ultra", "persistent"])
                {
                    if p.effort == e
                        || self
                            .catalog
                            .iter()
                            .any(|m| m.efforts.iter().any(|v| v == e))
                    {
                        efforts.push((e.to_string(), effort_label(e)));
                    }
                }
                choices!(tr!("v3-model-effort"), effort, efforts);
                choices!(
                    tr!("ai-pace"),
                    pace,
                    [
                        (Pace::Balanced, tr!("v3-speed-auto")),
                        (Pace::Interactive, tr!("ai-priority")),
                        (Pace::Save, tr!("ai-save"))
                    ]
                );
                let mut row = h_flex().flex_wrap().gap_2();
                for (i, (active, label)) in [
                    (p.quota, tr!("ai-quota")),
                    (p.adaptive, tr!("ai-adapt")),
                    (p.ultrafast, tr!("ai-ultra")),
                ]
                .into_iter()
                .enumerate()
                {
                    row = row.child(
                        Button::new(format!("ai-option-{i}"))
                            .small()
                            .label(format!("{} {label}", if active { "✓" } else { "○" }))
                            .disabled(
                                disabled
                                    || (i == 2
                                        && !active
                                        && !self.catalog.iter().any(|m| m.ultrafast)),
                            )
                            .when(active, |b| b.primary())
                            .on_click(cx.listener(move |view, _, w, cx| {
                                if !view.busy() && !w.has_marked_text(cx) && view.revision.is_some()
                                {
                                    if let Some(r) = &mut view.routing {
                                        match i {
                                            0 => r.quota = !r.quota,
                                            1 => r.adaptive = !r.adaptive,
                                            _ => r.ultrafast = !r.ultrafast,
                                        }
                                        cx.notify();
                                    }
                                }
                            })),
                    );
                }
                block = block.child(row);
            }
            block = block.child(
                div()
                    .text_color(rgb(MUTED))
                    .text_size(px(13.))
                    .whitespace_normal()
                    .child(tr!("ai-help")),
            );
        }
        block
    }
    fn busy(&self) -> bool {
        matches!(self.status, Status::Loading | Status::Saving)
    }

    fn request(&mut self, request: Request, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || w.has_marked_text(cx) {
            return;
        }
        let save = matches!(
            request,
            Request::SetModels { .. } | Request::SetModelPreferences { .. }
        );
        self.status = if save {
            Status::Saving
        } else {
            Status::Loading
        };
        let endpoint = self.endpoint.clone();
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let (reply, legacy) = smol::unblock(move || {
                if !save {
                    // Only fall back on a read. Never replay a write.
                    if let Ok(reply @ Reply::Models { .. }) =
                        endpoint.connection().call(Request::ModelPreferences)
                    {
                        return (Ok(reply), false);
                    }
                }
                (endpoint.connection().call(request), true)
            })
            .await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.status = match reply {
                    Ok(Reply::Models {
                        revision,
                        models,
                        fast_mode,
                        routing,
                    }) => {
                        this.stored_policy = routing.clone();
                        this.routing = routing;
                        this.stored_mode = fast_mode;
                        this.fast_mode = fast_mode;
                        if !save {
                            this.legacy = legacy;
                            this.default_effort.clone_from(&models.effort);
                            this.default_fast = models.fast;
                            this.default =
                                Self::field(&models.default, tr!("v3-cli-default"), w, cx);
                            this.rows = models.rules.iter().map(|r| Self::row(r, w, cx)).collect();
                            this.scroll = ScrollHandle::new();
                            if !legacy && !this.demo && !this.querying {
                                this.load_catalog(cx);
                            }
                        }
                        this.revision = Some(revision);
                        this.stored = models;
                        if save {
                            Status::Saved
                        } else {
                            Status::Ready
                        }
                    }
                    Ok(Reply::Conflict) => {
                        this.revision = None;
                        Status::Conflict
                    }
                    Ok(_) => Status::Failed(tr!("v3-models-unsupported").into()),
                    Err(error) => Status::Failed(tr!("v3-connection-error", error = error)),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(base) = self.revision.clone() else {
            return;
        };
        let models = self.draft(cx);
        if (self.routing != self.stored_policy
            || models != self.stored
            || self.fast_mode != self.stored_mode)
            && models.validate_codex().is_ok()
        {
            self.request(
                if self.legacy {
                    Request::SetModels { base, models }
                } else {
                    Request::SetModelPreferences {
                        base,
                        models,
                        fast_mode: self.fast_mode,
                        routing: self.routing.clone(),
                    }
                },
                w,
                cx,
            );
        }
    }

    fn add(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || self.revision.is_none() || self.rows.len() >= 32 || w.has_marked_text(cx)
        {
            return;
        }
        let row = Self::row(
            &ModelRule {
                app: String::new(),
                condition: String::new(),
                model: String::new(),
                effort: String::new(),
                fast: false,
            },
            w,
            cx,
        );
        if self.advanced {
            row.condition.update(cx, |e, cx| e.focus(w, cx));
        }
        self.rows.push(row);
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    // Settings can open before the first server list arrives. Preserve the
    // draft while switching the initial offline form to live model choices.
    pub(super) fn set_demo(&mut self, demo: bool, cx: &mut Context<Self>) {
        if self.demo == demo {
            return;
        }
        self.demo = demo;
        if !demo && self.revision.is_some() && !self.legacy && !self.querying {
            self.load_catalog(cx);
        }
        cx.notify();
    }

    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        self.querying = true;
        let endpoint = self.endpoint.clone();
        cx.spawn(async move |panel, cx| {
            let reply =
                smol::unblock(move || endpoint.connection().call(Request::ModelCatalog)).await;
            let _ = panel.update(cx, |this, cx| {
                this.querying = false;
                this.catalog = match reply {
                    Ok(Reply::ModelCatalog { options }) => options,
                    _ => vec![],
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn select(
        &self,
        field: Field,
        row: Option<usize>,
        current: &str,
        disabled: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let model = row.map(|i| &self.rows[i].model).unwrap_or(&self.default);
        let mut choices: Vec<(String, String)> = match field {
            Field::Scope => (*self.apps).clone(),
            Field::Condition => presets(),
            Field::Model => self
                .catalog
                .iter()
                .map(|item| {
                    let label = if item.label.trim().is_empty()
                        || item.label.contains(char::REPLACEMENT_CHARACTER)
                    {
                        &item.model
                    } else {
                        &item.label
                    };
                    (item.model.clone(), label.clone())
                })
                .collect(),
            Field::Effort => self
                .catalog
                .iter()
                .find(|m| m.model == model.read(cx).value().as_str())
                .map(|m| {
                    m.efforts
                        .iter()
                        .map(|e| (e.clone(), effort_label(e)))
                        .collect()
                })
                .unwrap_or_default(),
        };
        if field == Field::Effort || (field == Field::Model && row.is_none()) {
            choices.insert(
                0,
                (
                    String::new(),
                    tr!("fuzukue-client-model-effort-default").into(),
                ),
            );
        }
        let label = choices
            .iter()
            .find(|(key, _)| key == current)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| {
                if current.is_empty() {
                    tr!("v3-model-choose").to_owned()
                } else {
                    current.to_owned()
                }
            });
        let key = current.to_owned();
        let id = model.entity_id();
        let view = cx.weak_entity();
        Button::new(format!("models-{field:?}-{row:?}"))
            .w_full()
            .disabled(
                disabled
                    || self.revision.is_none()
                    || choices.is_empty()
                    || (field == Field::Effort && choices.len() == 1 && key.is_empty()),
            )
            .tooltip(label.clone())
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .child(div().min_w_0().flex_1().truncate().child(label))
                    .child(
                        Icon::default()
                            .data(include_bytes!("../../assets/icons/chevron-down.svg"))
                            .with_size(px(14.)),
                    ),
            )
            .dropdown_menu(move |mut menu, _, _| {
                for (value, label) in &choices {
                    let view = view.clone();
                    let value = value.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(key == value)
                            .on_click(move |_, w, cx| {
                                let _ = view.update(cx, |panel, cx| {
                                    if panel.busy()
                                        || panel.revision.is_none()
                                        || w.has_marked_text(cx)
                                    {
                                        return;
                                    }
                                    let (input, effort, fast) = if panel.default.entity_id() == id {
                                        (
                                            &panel.default,
                                            &mut panel.default_effort,
                                            &mut panel.default_fast,
                                        )
                                    } else if let Some(r) =
                                        panel.rows.iter_mut().find(|r| r.model.entity_id() == id)
                                    {
                                        match field {
                                            Field::Scope => r.app.clone_from(&value),
                                            Field::Condition => r.condition.update(cx, |e, cx| {
                                                e.set_value(value.clone(), w, cx)
                                            }),
                                            _ => (),
                                        }
                                        (&r.model, &mut r.effort, &mut r.fast)
                                    } else {
                                        return;
                                    };
                                    if field == Field::Model
                                        && input.read(cx).value().as_str() != value
                                    {
                                        input.update(cx, |e, cx| e.set_value(value.clone(), w, cx));
                                        effort.clear();
                                        *fast = false;
                                    } else if field == Field::Effort {
                                        effort.clone_from(&value);
                                    }
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            })
    }

    fn model_fields(
        &self,
        index: Option<usize>,
        disabled: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (input, effort, fast) = index
            .map(|i| {
                let row = &self.rows[i];
                (&row.model, &row.effort, row.fast)
            })
            .unwrap_or((&self.default, &self.default_effort, self.default_fast));
        let id = input.entity_id();
        let available = supports_fast(&self.catalog, &input.read(cx).value());
        let manual = self.advanced || (self.catalog.is_empty() && !self.querying);
        let selector = if manual {
            Input::new(input)
                .id(format!("models-name-{index:?}"))
                .aria_label(if index.is_some() {
                    tr!("v3-matched-model")
                } else {
                    tr!("v3-default-model")
                })
                .disabled(disabled)
                .into_any_element()
        } else {
            self.select(Field::Model, index, &input.read(cx).value(), disabled, cx)
                .into_any_element()
        };
        h_flex()
            .min_w_0()
            .gap_2()
            .child(div().min_w_0().flex_1().child(selector))
            .when(!self.legacy && (available || fast), |row| {
                row.child(
                    fast_button(format!("models-fast-{index:?}"), fast)
                        .disabled(disabled || self.revision.is_none())
                        .on_click(cx.listener(move |panel, _, w, cx| {
                            if panel.busy() || panel.revision.is_none() || w.has_marked_text(cx) {
                                return;
                            }
                            let (input, fast) = if panel.default.entity_id() == id {
                                (&panel.default, &mut panel.default_fast)
                            } else if let Some(row) =
                                panel.rows.iter_mut().find(|r| r.model.entity_id() == id)
                            {
                                (&row.model, &mut row.fast)
                            } else {
                                return;
                            };
                            *fast =
                                !*fast && supports_fast(&panel.catalog, &input.read(cx).value());
                            cx.notify();
                        })),
                )
            })
            .when(!self.legacy, |f| {
                f.child(
                    div()
                        .w(px(if index.is_none() { 132. } else { 102. }))
                        .flex_none()
                        .child(self.select(Field::Effort, index, effort, disabled, cx)),
                )
            })
    }

    fn rule(&self, i: usize, r: &Row, disabled: bool, cx: &Context<Self>) -> impl IntoElement {
        let id = r.condition.entity_id();
        let locked = disabled || self.revision.is_none();
        let condition = if self.advanced {
            Input::new(&r.condition)
                .id(format!("models-condition-{i}"))
                .aria_label(tr!("v3-condition"))
                .disabled(disabled)
                .into_any_element()
        } else {
            self.select(
                Field::Condition,
                Some(i),
                &r.condition.read(cx).value(),
                locked,
                cx,
            )
            .into_any_element()
        };
        h_flex()
            .flex_none()
            .w_full()
            .gap_2()
            .child(
                div()
                    .w(relative(0.18))
                    .max_w(px(118.))
                    .flex_none()
                    .child(self.select(Field::Scope, Some(i), &r.app, locked, cx)),
            )
            .child(div().min_w_0().flex_1().child(condition))
            .child(div().w(relative(0.44)).flex_none().child(self.model_fields(
                Some(i),
                disabled,
                cx,
            )))
            .child(
                Button::new(format!("models-remove-{i}"))
                    .ghost()
                    .label(tr!("v3-delete"))
                    .w(px(52.))
                    .flex_none()
                    .text_color(rgb(ERROR))
                    .disabled(locked)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.busy() && this.revision.is_some() {
                            this.rows.retain(|row| row.condition.entity_id() != id);
                            cx.notify();
                        }
                    })),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Keep text selectable after a conflict. Only an explicit reload
        // can supply the fresh base revision needed to save again.
        let disabled =
            self.busy() || (self.revision.is_none() && !matches!(self.status, Status::Conflict));
        let draft = self.draft(cx);
        let changed = self.routing != self.stored_policy
            || self.stored != draft
            || self.fast_mode != self.stored_mode;
        let invalid = draft.validate_codex().err();
        let (status, color) = match &self.status {
            Status::Loading => (tr!("v3-loading").to_owned(), MUTED),
            Status::Saving => (tr!("v3-saving").to_owned(), MUTED),
            Status::Failed(message) => (message.clone(), ERROR),
            Status::Conflict => (tr!("v3-settings-conflict").to_owned(), ERROR),
            _ if let Some(problem) = &invalid => (problem.to_string(), ERROR),
            _ if changed => (tr!("v3-unsaved").to_owned(), MUTED),
            Status::Saved => (tr!("v3-saved-server").to_owned(), GREEN),
            _ => ("".to_owned(), MUTED),
        };
        let note = if self.demo {
            tr!("v3-model-demo")
        } else {
            tr!("v3-models-shared")
        };
        let mut form = v_flex()
            .id("models-form")
            .w_full()
            .min_h_0()
            .flex_1()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .gap_3()
            .p_1()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(MUTED))
                            .whitespace_normal()
                            .child(note),
                    )
                    .child(
                        Button::new("models-details")
                            .label(if self.advanced {
                                tr!("v3-model-basic")
                            } else {
                                tr!("v3-model-advanced")
                            })
                            .disabled(disabled)
                            .on_click(cx.listener(|panel, _, w, cx| {
                                if !w.has_marked_text(cx) {
                                    panel.advanced = !panel.advanced;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .when_some(self.routing.as_ref(), |f, r| {
                f.child(self.routing_choices(r, disabled, cx))
            })
            .when_some(self.fast_mode, |form, current| {
                let mut modes = h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(div().font_semibold().child(tr!("v3-speed")));
                for (mode, label) in [
                    (FastMode::Auto, tr!("v3-speed-auto")),
                    (FastMode::On, tr!("v3-speed-always")),
                    (FastMode::Off, tr!("v3-speed-never")),
                ] {
                    modes = modes.child(
                        Button::new(format!("models-speed-{mode:?}"))
                            .label(label)
                            .toggled(current == mode)
                            .when(current == mode, |b| b.primary())
                            .disabled(disabled || self.revision.is_none())
                            .on_click(cx.listener(move |panel, _, w, cx| {
                                if !panel.busy()
                                    && panel.revision.is_some()
                                    && !w.has_marked_text(cx)
                                {
                                    panel.fast_mode = Some(mode);
                                    cx.notify();
                                }
                            })),
                    );
                }
                form.child(
                    v_flex().flex_none().gap_1().child(modes).child(
                        div()
                            .whitespace_normal()
                            .text_size(px(13.))
                            .text_color(rgb(MUTED))
                            .child(tr!("v3-speed-help")),
                    ),
                )
            })
            .when(
                self.querying || (self.catalog.is_empty() && !self.demo),
                |f| {
                    f.child(
                        div()
                            .whitespace_normal()
                            .text_color(rgb(MUTED))
                            .text_size(px(13.))
                            .child(if self.querying {
                                tr!("v3-loading")
                            } else if self.legacy {
                                tr!("v3-model-old")
                            } else {
                                tr!("v3-model-unavailable")
                            }),
                    )
                },
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_3()
                    .py_2()
                    .child(
                        div().font_semibold().child(
                            if self
                                .routing
                                .as_ref()
                                .is_some_and(|p| p.family != Family::Fixed)
                            {
                                tr!("ai-backup")
                            } else {
                                tr!("v3-model-front")
                            },
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.model_fields(None, disabled, cx)),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .pt_3()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .gap_3()
                    .child(div().font_semibold().child(tr!("v3-routing-rules")))
                    .child(
                        div()
                            .flex_1()
                            .text_color(rgb(MUTED))
                            .child(format!("{} / 32", self.rows.len())),
                    )
                    .child(
                        Button::new("models-add")
                            .label(tr!("v3-add-rule"))
                            .disabled(disabled || self.revision.is_none() || self.rows.len() >= 32)
                            .on_click(cx.listener(|this, _, w, cx| this.add(w, cx))),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .whitespace_normal()
                    .text_size(px(13.))
                    .text_color(rgb(MUTED))
                    .child(tr!("v3-routing")),
            );
        if self.rows.is_empty() {
            form = form.child(
                v_flex()
                    .flex_none()
                    .gap_2()
                    .p_4()
                    .bg(rgb(0xf5f8f7))
                    .rounded_md()
                    .child(div().font_semibold().child(tr!("v3-rule-example")))
                    .child(div().whitespace_normal().child(tr!("v3-model-book"))),
            );
        } else {
            form = form.child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .text_color(rgb(MUTED))
                    .text_size(px(12.))
                    .child(
                        div()
                            .w(relative(0.18))
                            .max_w(px(118.))
                            .child(tr!("v3-scope")),
                    )
                    .child(div().flex_1().child(if self.advanced {
                        tr!("v3-rule-length")
                    } else {
                        tr!("v3-condition")
                    }))
                    .child(
                        div().w(relative(0.44)).child(
                            h_flex()
                                .gap_2()
                                .child(div().flex_1().child(tr!("v3-model-name")))
                                .when(!self.legacy, |f| {
                                    f.child(div().w(px(102.)).child(tr!("v3-model-effort")))
                                }),
                        ),
                    )
                    .child(div().w(px(52.))),
            );
            for (i, r) in self.rows.iter().enumerate() {
                form = form.child(self.rule(i, r, disabled, cx));
            }
        }
        v_flex()
            .w_full()
            .max_w(px(760.))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_3()
            .child(form)
            .child(
                h_flex()
                    .flex_none()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .pt_3()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(13.))
                            .text_color(rgb(color))
                            .whitespace_normal()
                            .child(status),
                    )
                    .child(
                        Button::new("models-reload")
                            .ghost()
                            .label(if changed {
                                tr!("v3-discard")
                            } else {
                                tr!("v3-reload")
                            })
                            .disabled(self.busy())
                            .on_click(
                                cx.listener(|this, _, w, cx| this.request(Request::Models, w, cx)),
                            ),
                    )
                    .child(
                        Button::new("models-save")
                            .primary()
                            .label(tr!("v3-save"))
                            .disabled(
                                disabled
                                    || self.revision.is_none()
                                    || !changed
                                    || invalid.is_some(),
                            )
                            .on_click(cx.listener(|this, _, w, cx| this.save(w, cx))),
                    ),
            )
    }
}
