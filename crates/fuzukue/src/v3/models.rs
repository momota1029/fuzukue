//! Edit a local draft of the server-wide model policy. Only Save writes it.
//! A stale revision never replaces newer settings or erases the draft.
use fuzukue_v3::{wire::Endpoint, ModelRule, Models, Reply, Request};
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
    px, relative, rgb, App, Context, Entity, ScrollHandle, Window,
};
use std::rc::Rc;

const GREEN: u32 = 0x126759;
const MUTED: u32 = 0x657876;
const LINE: u32 = 0xdfe6e3;
const ERROR: u32 = 0xa2372b;

struct Row {
    app: String,
    condition: Entity<InputState>,
    model: Entity<InputState>,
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
    default: Entity<InputState>,
    rows: Vec<Row>,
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
            default: Self::field("", tr!("v3-cli-default"), w, cx),
            rows: vec![],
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
                .default_value(value.to_owned())
        });
        cx.subscribe(&input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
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
        }
    }

    fn draft(&self, cx: &App) -> Models {
        Models {
            default: self.default.read(cx).value().to_string(),
            rules: self
                .rows
                .iter()
                .map(|r| ModelRule {
                    app: r.app.clone(),
                    condition: r.condition.read(cx).value().to_string(),
                    model: r.model.read(cx).value().to_string(),
                })
                .collect(),
        }
    }

    fn busy(&self) -> bool {
        matches!(self.status, Status::Loading | Status::Saving)
    }

    fn request(&mut self, request: Request, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || w.has_marked_text(cx) {
            return;
        }
        let save = matches!(request, Request::SetModels { .. });
        self.status = if save {
            Status::Saving
        } else {
            Status::Loading
        };
        let endpoint = self.endpoint.clone();
        cx.notify();
        cx.spawn_in(w, async move |view, cx| {
            let reply = smol::unblock(move || endpoint.connection().call(request)).await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.status = match reply {
                    Ok(Reply::Models { revision, models }) => {
                        if !save {
                            this.default =
                                Self::field(&models.default, tr!("v3-cli-default"), w, cx);
                            this.rows = models.rules.iter().map(|r| Self::row(r, w, cx)).collect();
                            this.scroll = ScrollHandle::new();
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
        if models != self.stored && models.validate().is_ok() {
            self.request(Request::SetModels { base, models }, w, cx);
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
            },
            w,
            cx,
        );
        row.condition.update(cx, |e, cx| e.focus(w, cx));
        self.rows.push(row);
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn rule(&self, i: usize, r: &Row, disabled: bool, cx: &Context<Self>) -> impl IntoElement {
        let key = r.app.clone();
        let label = self
            .apps
            .iter()
            .find(|(id, _)| id == &key)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| key.clone());
        let choices = self.apps.clone();
        let view = cx.weak_entity();
        let id = r.condition.entity_id();
        let locked = disabled || self.revision.is_none();
        let scope = Button::new(format!("models-scope-{i}"))
            .w_full()
            .disabled(locked)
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
                for (app, label) in choices.iter() {
                    let view = view.clone();
                    let app = app.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(key == app)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |panel, cx| {
                                    if panel.busy() || panel.revision.is_none() {
                                        return;
                                    }
                                    if let Some(row) = panel
                                        .rows
                                        .iter_mut()
                                        .find(|r| r.condition.entity_id() == id)
                                    {
                                        row.app.clone_from(&app);
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });
        h_flex()
            .flex_none()
            .w_full()
            .gap_2()
            .child(
                div()
                    .w(relative(0.22))
                    .max_w(px(118.))
                    .flex_none()
                    .child(scope),
            )
            .child(
                div().min_w_0().flex_1().child(
                    Input::new(&r.condition)
                        .id(format!("models-condition-{i}"))
                        .aria_label(tr!("v3-condition"))
                        .disabled(disabled),
                ),
            )
            .child(
                div().w(relative(0.25)).max_w(px(165.)).flex_none().child(
                    Input::new(&r.model)
                        .id(format!("models-name-{i}"))
                        .aria_label(tr!("v3-matched-model"))
                        .disabled(disabled),
                ),
            )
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
        let changed = self.stored != draft;
        let invalid = draft.validate().err();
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
            .child(div().text_color(rgb(MUTED)).whitespace_normal().child(note))
            .child(
                h_flex()
                    .flex_none()
                    .gap_3()
                    .py_2()
                    .child(div().font_semibold().child(tr!("v3-default-model")))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.default)
                                .id("models-default")
                                .aria_label(tr!("v3-default-model"))
                                .disabled(disabled),
                        ),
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
                            .w(relative(0.22))
                            .max_w(px(118.))
                            .child(tr!("v3-scope")),
                    )
                    .child(div().flex_1().child(tr!("v3-rule-length")))
                    .child(
                        div()
                            .w(relative(0.25))
                            .max_w(px(165.))
                            .child(tr!("v3-model-name")),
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
