//! The shortcut edits the same draft as the roles dialog. A different
//! provider is only used after an explicit save of the common settings.
use super::*;

impl Desk {
    pub(crate) fn dialogue_defaults(&self, catalog: &[ModelOption], cx: &Cx) -> impl IntoElement {
        let current = self.tabs.agent_default.as_ref();
        let model = current.map_or("", responder);
        let role = if current.is_some_and(|r| !r.front.is_empty()) {
            Role::Front
        } else {
            Role::Processor
        };
        let (provider, id) = Provider::split(model);
        let mut row = h_flex().flex_none().flex_wrap().gap_2().child(
            v_flex()
                .flex_1()
                .min_w(px(145.))
                .child(div().font_semibold().child(tr!("v3-dialogue-model")))
                .child(hint(role.label())),
        );
        for kind in [Provider::Codex, Provider::Claude, Provider::OpenRouter] {
            let selected = kind == provider;
            let name = if selected {
                responder_name(current)
            } else {
                kind.name().to_owned()
            };
            let button = Button::new(format!("default-provider-{kind:?}"))
                .label(format!("{name} ▾"))
                .when(selected, |b| b.primary());
            if kind == Provider::OpenRouter {
                row = row.child(button.on_click(cx.listener(move |s, _, w, cx| {
                    s.agent_dialog(true, Some((kind, String::new())), w, cx);
                })));
            } else {
                let entries = Panel::model_choices(catalog, kind, role == Role::Processor);
                let owner = cx.weak_entity();
                let checked = id.to_owned();
                row = row.child(button.disabled(entries.is_empty()).dropdown_menu(
                    move |mut menu, _, _| {
                        for (value, label) in &entries {
                            let owner = owner.clone();
                            let id = value.clone();
                            menu = menu.item(
                                PopupMenuItem::new(label.clone())
                                    .checked(selected && *value == checked)
                                    .on_click(move |_, w, cx| {
                                        let _ = owner.update(cx, |s, cx| {
                                            s.agent_dialog(true, Some((kind, id.clone())), w, cx);
                                        });
                                    }),
                            );
                        }
                        menu
                    },
                ));
            }
        }
        row.child(
            Button::new("default-roles")
                .label(tr!("v3-dialogue-roles"))
                .on_click(cx.listener(|s, _, w, cx| s.edit_agents(true, w, cx))),
        )
    }
}
