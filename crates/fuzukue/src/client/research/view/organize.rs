//! The same stable identities drive pointer drops, touch menus and keyboard actions.
use super::*;
use gpui_kit::{
    component::{
        input::{Input, InputState},
        WindowExt as _,
    },
    App, Pixels, Point,
};

const MORE: &[u8] = include_bytes!("../../../../assets/icons/ellipsis.svg");

pub(crate) struct Drag {
    address: SocketAddr,
    card: Card,
    label: String,
}

impl Drag {
    pub(crate) fn file(address: SocketAddr, resource: Resource, label: String) -> Self {
        Self {
            address,
            card: resource.into(),
            label,
        }
    }

    pub(super) fn new(client: &Client, card: Card, label: String) -> Self {
        Self {
            address: client.address,
            card,
            label,
        }
    }

    pub(crate) fn preview(
        &self,
        offset: Point<Pixels>,
        _: &mut Window,
        cx: &mut App,
    ) -> Entity<Preview> {
        cx.new(|_| Preview(self.label.clone(), offset))
    }
}

pub(crate) struct Preview(String, Point<Pixels>);

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().pl(self.1.x + px(10.)).pt(self.1.y + px(10.)).child(
            div()
                .max_w(px(236.))
                .truncate()
                .text_sm()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(cx.theme().background)
                .border_1()
                .border_color(cx.theme().border)
                .child(self.0.clone()),
        )
    }
}

#[derive(Clone)]
enum Action {
    Edit(Change),
    Rename(String, String),
}

fn option(
    key: String,
    title: String,
    action: Action,
    client: gpui_kit::WeakEntity<Client>,
) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| {
        h_flex()
            .id(key.clone())
            .max_w(px(268.))
            .min_h(px(44.))
            .child(div().min_w_0().whitespace_normal().child(title.clone()))
    })
    .on_click(move |_, w, cx| {
        let _ = client.update(cx, |this, cx| match &action {
            Action::Edit(Change::Dissolve(id))
                if plan::Store::new(&client_state_dir(), this.address, id).exists() =>
            {
                this.confirm_dissolve_plan(id.clone(), w, cx);
            }
            Action::Edit(edit) => {
                this.edit_desk(edit.clone(), w, cx);
            }
            Action::Rename(id, name) => this.name_group(Some(id.clone()), name.clone(), w, cx),
        });
    })
}

impl Client {
    pub(in crate::research) fn confirm_dissolve_plan(&self, id: String, w: &mut Window, cx: &mut Context<Self>) {
        let client = cx.weak_entity();
        let l = self.locale;
        w.open_dialog(cx, move |dialog, _, _| {
            let client = client.clone();
            let id = id.clone();
            dialog
                .title(l.text("desk-dissolve"))
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(div().whitespace_normal().child(l.text("plan-dissolve")))
                .footer(
                    h_flex()
                        .flex_wrap()
                        .justify_end()
                        .gap_2()
                        .child(
                            touch_button("plan-cancel-dissolve")
                                .ghost()
                                .label(l.text("fuzukue-client-cancel"))
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(
                            touch_button("plan-confirm-dissolve")
                                .primary()
                                .label(l.text("desk-dissolve"))
                                .on_click(move |_, w, cx| {
                                    let _ = client.update(cx, |this, cx| {
                                        if this.edit_desk(Change::Dissolve(id.clone()), w, cx) {
                                            w.close_dialog(cx);
                                        }
                                    });
                                }),
                        ),
                )
        });
    }

    pub(super) fn group_switcher(&self, selected: Option<&str>, cx: &Context<Self>) -> AnyElement {
        let groups = &self.research.pins.layout.groups;
        let mut bar = h_flex().w_full().gap_1().flex_wrap();
        let all = self.locale.text("desk-all-groups");
        for (i, (id, name)) in std::iter::once((None, all))
            .chain(
                groups
                    .iter()
                    .map(|g| (Some(g.id.as_str()), g.name.as_str())),
            )
            .enumerate()
        {
            let target = id.map(str::to_owned);
            let button = touch_button(format!("desk-switch-{i}"))
                .ghost()
                .max_w(px(156.))
                .when(id == selected, |b| {
                    b.bg(ink(cx).opacity(0.10)).text_color(ink(cx))
                })
                .accessibility_label(name.to_owned())
                .tooltip(name.to_owned())
                .child(div().min_w_0().truncate().child(name.to_owned()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.research.compact_group = target.clone();
                    this.research.home_scroll.set_offset(Default::default());
                    cx.notify();
                }));
            if let Some(id) = id {
                // A hidden group is still a drop target.
                bar = bar.child(div().child(self.drop_slot(button, id, None, cx)));
            } else {
                bar = bar.child(button);
            }
        }
        bar.into_any_element()
    }

    pub(crate) fn drop_on_desk(&mut self, drag: &Drag, w: &mut Window, cx: &mut Context<Self>) {
        if self.address == drag.address {
            self.edit_desk(Change::Pin(drag.card.clone()), w, cx);
        }
    }

    pub(super) fn drop_slot(
        &self,
        content: impl IntoElement,
        group: &str,
        before: Option<&Card>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let group = group.to_owned();
        let before = before.cloned();
        let color = ink(cx);
        let insert = before.is_some();
        div()
            .w_full()
            .min_w_0()
            .flex_none()
            .drag_over::<Drag>(move |s, _, _, _| {
                let s = s.bg(color.opacity(0.09));
                if insert {
                    s.border_t_2().border_color(color)
                } else {
                    s
                }
            })
            .on_drop(cx.listener(move |this, drag: &Drag, w, cx| {
                if this.address == drag.address {
                    this.edit_desk(
                        Change::Place {
                            card: drag.card.clone(),
                            group: group.clone(),
                            before: before.clone(),
                        },
                        w,
                        cx,
                    );
                }
            }))
            .child(content)
            .into_any_element()
    }

    pub(super) fn move_menu(
        &self,
        key: String,
        label: &str,
        card: Card,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let layout = &self.research.pins.layout;
        let mut options = Vec::new();
        let current = layout.find(&card);
        if let Some((_, index, len)) = current {
            for (down, name, enabled) in [
                (false, "desk-up", index > 0),
                (true, "desk-down", index + 1 < len),
            ] {
                if enabled {
                    options.push((
                        name.to_owned(),
                        l.text(name).to_owned(),
                        Change::Step(card.clone(), down),
                    ));
                }
            }
        }
        for (i, group) in layout.groups.iter().enumerate() {
            if current.is_some_and(|(id, _, _)| id == group.id) {
                continue;
            }
            options.push((
                format!("desk-to-{i}"),
                format!("{}  {}", i + 1, group.name),
                Change::Place {
                    card: card.clone(),
                    group: group.id.clone(),
                    before: None,
                },
            ));
        }
        if !current.is_some_and(|(id, _, _)| id.is_empty()) {
            options.push((
                "desk-loose".to_owned(),
                l.text(if layout.groups.is_empty() {
                    "desk-add"
                } else {
                    "desk-loose"
                })
                .to_owned(),
                Change::Place {
                    card: card.clone(),
                    group: String::new(),
                    before: None,
                },
            ));
        }
        if options.is_empty() {
            return div().into_any_element();
        }
        let client = cx.weak_entity();
        touch_button(key)
            .ghost()
            .flex_none()
            .icon(Icon::default().data(MORE))
            .tooltip(l.text("desk-move"))
            .accessibility_label(format!("{} · {label}", l.text("desk-move")))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (key, name, edit) in &options {
                    menu = menu.item(option(
                        key.clone(),
                        name.clone(),
                        Action::Edit(edit.clone()),
                        client.clone(),
                    ));
                }
                menu
            })
            .into_any_element()
    }

    pub(super) fn group_header(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let groups = &self.research.pins.layout.groups;
        let group = &groups[index];
        let id = group.id.clone();
        let mut options = vec![(
            "desk-rename",
            Action::Rename(id.clone(), group.name.clone()),
        )];
        if index > 0 {
            options.push(("desk-up", Action::Edit(Change::Reorder(id.clone(), false))));
        }
        if index + 1 < groups.len() {
            options.push(("desk-down", Action::Edit(Change::Reorder(id.clone(), true))));
        }
        options.push(("desk-dissolve", Action::Edit(Change::Dissolve(id))));
        let client = cx.weak_entity();
        let menu = touch_button(format!("desk-group-menu-{index}"))
            .ghost()
            .icon(Icon::default().data(MORE))
            .tooltip(l.text("desk-group-options"))
            .accessibility_label(format!("{} · {}", l.text("desk-group-options"), group.name))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
                for (name, action) in &options {
                    menu = menu.item(option(
                        (*name).to_owned(),
                        l.text(name).to_owned(),
                        action.clone(),
                        client.clone(),
                    ));
                }
                menu
            });
        let plan_group = group.id.clone();
        let content = h_flex()
            .id(format!("desk-group-{index}"))
            .w_full()
            .px_2()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_semibold()
                    .child(group.name.clone()),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(group.cards.len().to_string()),
            )
            .child(
                touch_button(format!("desk-plan-{index}"))
                    .ghost()
                    .text_color(ink(cx))
                    .label(l.text("plan-title"))
                    .disabled(self.research.notebook.editor.is_some())
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.open_plan(&plan_group, w, cx)),
                    ),
            )
            .child(menu);
        self.drop_slot(content, &group.id, None, cx)
    }

    pub(super) fn name_group(
        &mut self,
        id: Option<String>,
        name: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let l = self.locale;
        let heading = l.text(if id.is_some() {
            "desk-rename"
        } else {
            "desk-new-group"
        });
        let input = cx.new(|cx| {
            let mut input = InputState::new(w, cx).placeholder(l.text("desk-group-name"));
            input.set_value(name, w, cx);
            input
        });
        let save = move |this: &mut Client,
                         input: &Entity<InputState>,
                         w: &mut Window,
                         cx: &mut Context<Self>| {
            let name = input.read(cx).value().trim().to_owned();
            if !composing(input, w, cx)
                && layout::valid_name(&name)
                && this.edit_desk(Change::Name(id.clone(), name), w, cx)
            {
                if id.is_none() {
                    this.research.compact_group = None;
                    this.research.home_scroll.set_offset(Default::default());
                }
                w.close_dialog(cx);
            }
        };
        cx.subscribe_in(&input, w, {
            let save = save.clone();
            move |this, input, event, w, cx| match event {
                InputEvent::Change => w.refresh(),
                InputEvent::PressEnter { .. } => save(this, input, w, cx),
                _ => {}
            }
        })
        .detach();
        let client = cx.weak_entity();
        let field = input.clone();
        w.open_dialog(cx, move |dialog, _, cx| {
            let client = client.clone();
            let field = field.clone();
            let save = save.clone();
            dialog
                .title(heading)
                .close_button(false)
                .on_ok(|_, _, _| false)
                .child(
                    Input::new(&field)
                        .id("desk-group-name")
                        .h(px(44.))
                        .aria_label(l.text("desk-group-name")),
                )
                .footer(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            touch_button("desk-group-cancel")
                                .ghost()
                                .label(l.text("fuzukue-client-cancel"))
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(
                            touch_button("desk-group-save")
                                .primary()
                                .label(l.text("desk-group-save"))
                                .disabled(!layout::valid_name(field.read(cx).value().trim()))
                                .on_click(move |_, w, cx| {
                                    let _ = client.update(cx, |this, cx| save(this, &field, w, cx));
                                }),
                        ),
                )
        });
        input.read(cx).focus_handle(cx).focus(w, cx);
        input.update(cx, |input, cx| input.select_all(w, cx));
    }
}
