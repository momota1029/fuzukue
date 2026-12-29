//! Keep choices and numeric settings local to the dialog.
//! Apply once, after checking that its target and preamble are still current.
use super::{
    source::{engine, Frame, Group, Method, Number, Problem},
    *,
};
use gpui_kit::{
    base::Disableable as _,
    component::{
        button::{Button, ButtonVariants as _},
        input::{Input as Field, InputState},
        WindowExt as _,
    },
    App, WeakEntity,
};

mod methods;
mod names;
use names::{caption, title};

const RED: u32 = 0xb42318;

struct Item {
    spec: Number,
    input: Option<Entity<InputState>>,
}

impl Item {
    fn value(&self, cx: &App) -> String {
        self.input
            .as_ref()
            .map(|e| e.read(cx).value().to_string())
            .unwrap_or_default()
    }

    fn changed(&self, cx: &App) -> bool {
        let Some(raw) = &self.spec.raw else {
            return false;
        };
        let value = self.value(cx);
        value != *raw && self.spec.normalized(&value).is_ok_and(|n| n != *raw)
    }
}

struct Panel {
    desk: WeakEntity<Desk>,
    file: String,
    head: String,
    items: Vec<Item>,
    group: Group,
    stale: bool,
    methods: Vec<Method>,
    frame: Frame,
}

impl Desk {
    pub(super) fn open_advanced(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_active_dialog(cx)
            || w.has_marked_text(cx)
            || self.paper.read(cx).composing()
            || !self.can_insert(cx)
            || !self.composition_open
        {
            return;
        }
        let Some(head) = preamble(self.source.read(cx).text()) else {
            return;
        };
        let Some(doc) = Document::read(&head) else {
            return;
        };
        let desk = cx.weak_entity();
        let panel = cx.new(|cx: &mut Context<Panel>| {
            let mut items = Vec::new();
            for spec in doc.numbers() {
                let input = spec.raw.as_ref().map(|text| {
                    let field = cx.new(|cx| {
                        InputState::new(w, cx)
                            .default_value(text.clone())
                            .placeholder(spec.default.clone())
                    });
                    cx.subscribe_in(&field, w, |panel, _, event, w, cx| match event {
                        InputEvent::Change => cx.notify(),
                        InputEvent::PressEnter { .. } => panel.apply(w, cx),
                        _ => {}
                    })
                    .detach();
                    field
                });
                items.push(Item { spec, input });
            }
            Panel {
                desk,
                file: self.file.clone(),
                head: head.clone(),
                items,
                group: if doc.kind == Kind::Japanese {
                    Group::Pages
                } else {
                    Group::Methods
                },
                stale: false,
                methods: doc.methods(),
                frame: doc.frame(),
            }
        });
        let content = panel.clone();
        w.open_dialog(cx, move |d, w, _| {
            d.title(tr!("v3-compose-advanced"))
                .w((w.viewport_size().width - px(38.)).min(px(622.)))
                .on_ok(|_, _, _| false)
                .child(content.clone())
        });
        panel.update(cx, |p, cx| p.focus_first(w, cx));
    }
}

impl Panel {
    fn focus_first(&self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self
            .items
            .iter()
            .filter(|r| r.spec.group == self.group)
            .find_map(|r| r.input.as_ref())
        {
            input.update(cx, |e, cx| {
                e.focus(w, cx);
                e.select_all(w, cx)
            });
        }
    }

    fn clear_group(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) {
            return;
        }
        for m in self.methods.iter_mut().filter(|m| m.group() == self.group) {
            m.clear()
        }
        for row in self.items.iter().filter(|r| r.spec.group == self.group) {
            if let Some(e) = &row.input {
                e.update(cx, |e, cx| e.set_value("", w, cx));
            }
        }
        self.focus_first(w, cx);
        cx.notify();
    }

    fn apply(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.stale || w.has_marked_text(cx) || self.problem(cx).is_some() {
            return;
        }
        let Some(edit) = Document::read(&self.head).and_then(|d| {
            d.advanced_edit(
                &self.methods,
                self.items.iter().map(|r| (&r.spec, r.value(cx))),
            )
        }) else {
            return;
        };
        let applied = self
            .desk
            .update(cx, |desk, cx| {
                if !desk.can_insert(cx)
                    || !desk.composition_open
                    || self.file != desk.file
                    || desk.paper.read(cx).composing()
                    || preamble(desk.source.read(cx).text()).as_ref() != Some(&self.head)
                {
                    return false;
                }
                w.close_dialog(cx);
                desk.apply_composition(edit, w, cx);
                cx.notify();
                true
            })
            .unwrap_or(false);
        if !applied {
            self.stale = true;
            cx.notify()
        }
    }

    fn problem(&self, cx: &App) -> Option<(&'static str, Problem)> {
        let values: Vec<_> = self.items.iter().map(|r| r.value(cx)).collect();
        self.frame.problem(
            self.items
                .iter()
                .zip(&values)
                .map(|(r, v)| (&r.spec, v.as_str())),
        )
    }

    fn message(&self, issue: Option<(&'static str, Problem)>) -> Option<String> {
        if self.stale {
            return Some(tr!("v3-compose-stale").to_owned());
        }
        let (key, problem) = issue?;
        let r = self.items.iter().find(|r| r.spec.key == key)?;
        let detail = match problem {
            Problem::Integer => tr!("v3-compose-integer", low = r.spec.min, high = r.spec.max),
            Problem::Points => tr!("v3-compose-pt").to_string(),
            Problem::Measure => tr!("v3-compose-measure").to_string(),
            Problem::Decimal => tr!("v3-compose-decimal", low = r.spec.min, high = r.spec.max),
            Problem::Leading if matches!(self.frame, Frame::Ams { .. }) => {
                tr!("v3-compose-leading-ams").to_string()
            }
            Problem::Leading => tr!("v3-compose-leading-grid").to_string(),
            Problem::Width => tr!("v3-compose-width").to_string(),
            Problem::Height => tr!("v3-compose-height").to_string(),
            Problem::Indent => tr!("v3-compose-indent").to_string(),
            Problem::Margin => tr!("v3-compose-margin").to_string(),
            Problem::Size => tr!("v3-compose-size").to_string(),
            Problem::Scale => tr!("v3-compose-scale").to_string(),
        };
        Some(format!(
            "{}  /  {}  ·  {detail}",
            title(r.spec.group),
            caption(&r.spec)
        ))
    }
}

impl Render for Panel {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let issue = self.problem(cx);
        let invalid = |key: &str| issue.is_some_and(|(k, _)| k == key);
        let error = self.message(issue);
        let changed = self.items.iter().filter(|item| item.changed(cx)).count()
            + self.methods.iter().filter(|m| m.changed()).count();
        let mut tabs = h_flex().gap(px(2.)).flex_wrap();
        for group in [
            Group::Methods,
            Group::Pages,
            Group::Lines,
            Group::Hyphens,
            Group::Native,
            Group::Floats,
            Group::Paper,
            Group::Typography,
        ] {
            if !self.methods.iter().any(|m| m.group() == group)
                && !self.items.iter().any(|r| r.spec.group == group)
            {
                continue;
            }
            let bad = self
                .items
                .iter()
                .any(|r| r.spec.group == group && invalid(r.spec.key));
            tabs = tabs.child(
                Button::new(format!("compose-group-{group:?}"))
                    .small()
                    .label(title(group))
                    .when(group == self.group, |b| b.primary())
                    .when(bad, |b| b.danger())
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !w.has_marked_text(cx) {
                            s.group = group;
                            s.focus_first(w, cx);
                            cx.notify();
                        }
                    })),
            );
        }
        let mut rows = v_flex()
            .id(format!("compose-rows-{:?}", self.group))
            .min_h_0()
            .h((w.viewport_size().height - px(360.)).clamp(px(111.), px(373.)))
            .overflow_y_scroll();
        let compact = self
            .methods
            .iter()
            .filter(|m| m.group() == self.group)
            .count()
            > 8;
        for (index, method) in self.methods.iter().enumerate() {
            if method.group() == self.group {
                rows = rows.child(methods::row(index, method, compact, cx));
            }
        }
        for item in self.items.iter().filter(|r| r.spec.group == self.group) {
            let spec = &item.spec;
            let color = if invalid(spec.key) {
                RED
            } else if item.changed(cx) {
                GREEN
            } else {
                INK
            };
            let title = caption(spec);
            let register = if spec.group == Group::Native {
                format!("line_balance · {}", spec.name)
            } else if spec.key == "hyphen_limit" || spec.group == Group::Paper {
                spec.name.to_string()
            } else {
                format!(r"\{}", spec.name)
            };
            let mut row = h_flex()
                .w_full()
                .flex_none()
                .gap_2()
                .h(px(46.))
                .border_b_1()
                .border_color(rgb(LINE))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(13.)).text_color(rgb(color)).child(title))
                        .child(label(register)),
                );
            if let Some(input) = &item.input {
                row = row.child(div().w(px(135.)).child(Field::new(input).aria_label(title)));
            } else {
                row = row.child(label(tr!("v3-compose-code")));
            }
            if !spec.unit.is_empty() {
                row = row.child(label(if spec.unit == "zw" {
                    tr!("v3-compose-zw")
                } else {
                    spec.unit
                }))
            }
            rows = rows.child(row);
        }
        let hint = match self.group {
            Group::Methods if matches!(self.frame, Frame::Js { .. }) => tr!("v3-compose-hint-js"),
            Group::Methods => tr!("v3-compose-hint-methods"),
            Group::Typography => tr!("v3-compose-hint-type"),
            Group::Pages => tr!("v3-compose-hint-page"),
            Group::Lines => tr!("v3-compose-hint-line"),
            Group::Hyphens => tr!("v3-compose-hint-word"),
            Group::Native => tr!("v3-compose-hint-native"),
            Group::Floats => tr!("v3-compose-hint-float"),
            Group::Paper => match self.frame {
                Frame::Ams { .. } => tr!("v3-compose-hint-paper-ams"),
                Frame::Grid { .. } => tr!("v3-compose-hint-paper-grid"),
                Frame::Js { .. } => tr!("v3-compose-hint-paper-js"),
            },
        };
        let can_clear = self
            .methods
            .iter()
            .any(|m| m.group() == self.group && m.explicit())
            || self
                .items
                .iter()
                .any(|r| r.spec.group == self.group && !r.value(cx).is_empty());
        let apply = changed > 0 && error.is_none();
        v_flex()
            .gap_2()
            .w_full()
            .child(tabs)
            .child(label(hint).whitespace_normal())
            .child(rows)
            .child(if let Some(message) = error {
                label(message).text_color(rgb(RED)).whitespace_normal()
            } else {
                let note = self.summary();
                label(note).whitespace_normal()
            })
            .child(
                h_flex()
                    .gap_2()
                    .w_full()
                    .flex_wrap()
                    .child(
                        Button::new("compose-reset")
                            .label(tr!("v3-compose-clear"))
                            .disabled(!can_clear)
                            .on_click(cx.listener(|s, _, w, cx| s.clear_group(w, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("compose-cancel")
                            .label(tr!("v3-cancel"))
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("compose-apply")
                            .primary()
                            .label(if changed == 0 {
                                tr!("v3-apply-action").to_owned()
                            } else {
                                tr!("v3-compose-count", count = changed)
                            })
                            .disabled(!apply)
                            .on_click(cx.listener(|s, _, w, cx| s.apply(w, cx))),
                    ),
            )
    }
}
