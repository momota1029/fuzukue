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
const DEFAULT_HINT: &str = "空欄なら CLI の既定";
const EXPLANATION: &str = "対象に合う候補があるときだけ、選択のために既定のモデルを 1 回追加で呼び出します。該当する条件がなければ既定のモデルで応答します。";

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
        apps.insert(0, (String::new(), "全体".to_owned()));
        let mut panel = Self {
            endpoint,
            demo,
            apps: Rc::new(apps),
            revision: None,
            stored: Models::default(),
            default: Self::field("", DEFAULT_HINT, w, cx),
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
            condition: Self::field(&rule.condition, "例　数式の導出を検証するとき", w, cx),
            model: Self::field(&rule.model, "モデル名", w, cx),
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
                            this.default = Self::field(&models.default, DEFAULT_HINT, w, cx);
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
                    Ok(_) => Status::Failed("このサーバーではモデルを設定できません。".into()),
                    Err(error) => {
                        Status::Failed(format!("サーバーとの通信を確認してください。{error}"))
                    }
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
                        .aria_label("使い分けの条件")
                        .disabled(disabled),
                ),
            )
            .child(
                div().w(relative(0.25)).max_w(px(165.)).flex_none().child(
                    Input::new(&r.model)
                        .id(format!("models-name-{i}"))
                        .aria_label("条件に合うモデル")
                        .disabled(disabled),
                ),
            )
            .child(
                Button::new(format!("models-remove-{i}"))
                    .ghost()
                    .label("削除")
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
            Status::Loading => ("読み込み中…".to_owned(), MUTED),
            Status::Saving => ("保存中…".to_owned(), MUTED),
            Status::Failed(message) => (message.clone(), ERROR),
            Status::Conflict => (
                "別の端末で変更されました。必要な入力をコピーしてから再読込してください。"
                    .to_owned(),
                ERROR,
            ),
            _ if let Some(problem) = &invalid => (problem.to_string(), ERROR),
            _ if changed => ("未保存の変更があります".to_owned(), MUTED),
            Status::Saved => ("サーバーに保存しました".to_owned(), GREEN),
            _ => ("".to_owned(), MUTED),
        };
        let note = if self.demo {
            "設定はサーバーの全端末で共通です。デモでは設定の保存のみ行い、モデルは呼び出しません。"
        } else {
            "このサーバーを使うすべての端末に適用します。"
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
                    .child(div().font_semibold().child("既定のモデル"))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.default)
                                .id("models-default")
                                .aria_label("既定のモデル")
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
                    .child(div().font_semibold().child("条件ごとの使い分け"))
                    .child(
                        div()
                            .flex_1()
                            .text_color(rgb(MUTED))
                            .child(format!("{} / 32", self.rows.len())),
                    )
                    .child(
                        Button::new("models-add")
                            .label("＋ 条件を追加")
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
                    .child(EXPLANATION),
            );
        if self.rows.is_empty() {
            form =
                form.child(
                    v_flex()
                        .flex_none()
                        .gap_2()
                        .p_4()
                        .bg(rgb(0xf5f8f7))
                        .rounded_md()
                        .child(div().font_semibold().child("条件の例"))
                        .child(div().whitespace_normal().child(
                            "「本」で文章を校正するときだけ、推敲に使うモデルに切り替える。",
                        )),
                );
        } else {
            form = form.child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .text_color(rgb(MUTED))
                    .text_size(px(12.))
                    .child(div().w(relative(0.22)).max_w(px(118.)).child("対象"))
                    .child(div().flex_1().child("条件（256 文字まで）"))
                    .child(div().w(relative(0.25)).max_w(px(165.)).child("モデル名"))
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
                                "変更を破棄して再読込"
                            } else {
                                "再読込"
                            })
                            .disabled(self.busy())
                            .on_click(
                                cx.listener(|this, _, w, cx| this.request(Request::Models, w, cx)),
                            ),
                    )
                    .child(
                        Button::new("models-save")
                            .primary()
                            .label("保存")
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
