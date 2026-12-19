//! The document chooses the layout. Only the host owns native editor state.
use super::*;
use fuzukue_i18n::Locale;
use gpui_kit::base::input::RopeExt as _;
use gpui_kit::{
    component::{h_flex, input::Editor},
    relative, AnyElement,
};

impl Panel {
    pub(super) fn refresh_editors(
        &mut self,
        screen: &[Node],
        window: &mut Window,
        cx: &mut Context<Viewer>,
    ) {
        let mut previous = std::mem::take(&mut self.editors);
        let mut nodes = screen.iter().collect::<Vec<_>>();
        while let Some(node) = nodes.pop() {
            match node {
                Node::Row { children, .. }
                | Node::Column { children, .. }
                | Node::Workspace { children }
                | Node::Inbox { children, .. } => nodes.extend(children),
                Node::Editor { id, value, action } => {
                    let draft = self.draft.as_ref().filter(|d| d.id == *id);
                    // Never transfer a pending local edit to a different action
                    // even if the next screen has reused the same control ID.
                    if draft.is_some_and(|d| action.as_ref() != Some(&d.action)) {
                        previous.remove(id);
                    }
                    let input = if let Some(input) = previous.remove(id) {
                        if draft.is_none() && input.read(cx).text() != value.as_str() {
                            input.update(cx, |input, cx| {
                                let range = input.selected_range();
                                let reversed = input.is_selection_reversed();
                                let offset = input.scroll_offset();
                                input.set_value(value.clone(), window, cx);
                                input.set_selected_range_with_direction(range, reversed, cx);
                                input.set_scroll_offset(offset, cx);
                            });
                        }
                        input
                    } else {
                        let input = cx.new(|cx| {
                            EditorState::new(window, cx)
                                .soft_wrap(true)
                                .line_number(false)
                                .default_value(value.clone())
                        });
                        let key = id.clone();
                        let number = self.number;
                        cx.subscribe_in(
                            &input,
                            window,
                            move |this, input, event: &InputEvent, window, cx| {
                                if matches!(event, InputEvent::Change) {
                                    if let Some(panel) = this.instance_mut(number) {
                                        panel.change(&key, input.clone(), window, cx);
                                    }
                                }
                            },
                        )
                        .detach();
                        input
                    };
                    self.editors.insert(id.clone(), input);
                }
                _ => {}
            }
        }
    }

    pub(super) fn node(
        &self,
        node: &Node,
        revision: u64,
        root: bool,
        cx: &Context<Viewer>,
    ) -> AnyElement {
        let theme = cx.theme();
        match node {
            Node::Workspace { children } | Node::Inbox { children, .. } => div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_none()
                // Only direct editors in the center take the remaining height.
                // Keep the Inbox, rows and nested control groups content-sized.
                .when(
                    matches!(node, Node::Workspace { .. })
                        && children.iter().any(|child| {
                            matches!(
                                child,
                                Node::Editor {
                                    action: Some(_),
                                    ..
                                }
                            )
                        }),
                    |v| v.flex_grow(1.).min_h(px(200.)),
                )
                .gap_3()
                .children(
                    children
                        .iter()
                        .map(|child| self.node(child, revision, false, cx)),
                )
                .into_any_element(),
            Node::Column { id, children } | Node::Row { id, children } => {
                let vertical = matches!(node, Node::Column { .. });
                div()
                    .id(format!("yumark-app-group-{id}"))
                    .flex()
                    .flex_none()
                    .w_full()
                    .min_w_0()
                    .when(vertical, |v| v.flex_col().gap_3())
                    .when(!vertical, |v| v.items_center().flex_wrap().gap_2())
                    .when(root, |v| {
                        v.rounded_lg()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.background)
                            .p_4()
                    })
                    .children(
                        children
                            .iter()
                            .map(|child| self.node(child, revision, false, cx)),
                    )
                    .into_any_element()
            }
            Node::Text { text } => div()
                .min_w_0()
                .text_base()
                .font_semibold()
                .child(text.clone())
                .into_any_element(),
            Node::Editor { id, action, .. } => {
                let lines = self.editors[id].read(cx).text().lines_len().clamp(1, 10);
                let height = crate::fonts::theme_size(cx) * (1.6 * lines as f32) + px(20.);
                div()
                    .id(format!("yumark-app-editor-{id}"))
                    .min_w(px(88.))
                    .when(root, |v| v.flex_none())
                    .when(!root, |v| v.flex_grow(1.))
                    .h(height)
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(crate::fonts::prose_editor(
                        Editor::new(&self.editors[id])
                            .aria_label(id.clone())
                            .readonly(action.is_none() || !self.editable(id))
                            .bordered(false)
                            .line_height(relative(1.6))
                            .size_full(),
                        1.,
                        cx,
                    ))
                    .into_any_element()
            }
            Node::Button { id, action, title } => {
                let key = id.clone();
                let number = self.number;
                touch_button(format!("yumark-app-button-{key}"))
                    .primary()
                    .px_4()
                    .accessibility_label(title.clone())
                    .tooltip(action.clone())
                    .disabled(self.busy())
                    .child(title.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if window.has_marked_text(cx) {
                            return;
                        }
                        if let Some(app) = this.app_mut().filter(|p| p.number == number) {
                            app.click(revision, key.clone());
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    pub(in super::super) fn pane(
        &self,
        locale: Locale,
        width: Pixels,
        editor: gpui_kit::Stateful<Div>,
        cx: &Context<Viewer>,
    ) -> impl IntoElement {
        let number = self.number;
        let layout = self.layout(width);
        let compact = width < px(550.);
        let theme = cx.theme();
        let failed = self.draft.as_ref().filter(|d| d.failed || !self.bound(d));
        let status = if self.disconnected.is_some() {
            "editor-app-stopped"
        } else if failed.is_some() {
            "editor-app-draft"
        } else if self.busy() {
            "editor-app-loading"
        } else if self.source_error.is_none() {
            "editor-app-running"
        } else if self.frame.is_some() {
            "editor-app-previous"
        } else {
            "editor-app-failed"
        };
        let diagnostic = self
            .disconnected
            .as_ref()
            .or(self.action_error.as_ref())
            .or(self.source_error.as_ref());
        div()
            .id("yumark-app-pane")
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .flex_1()
            .w_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(theme.background)
            .child(
                h_flex()
                    .w_full()
                    .flex_none()
                    .min_h(crate::sizes::CONTROL_HEIGHT)
                    .px_3()
                    .gap_2()
                    .bg(theme.background)
                    .border_b_1()
                    .border_color(theme.border)
                    .text_sm()
                    .when(!compact || self.bundled_app, |row| {
                        row.child(crate::desk_ui::icon(crate::desk_ui::BOOK, cx))
                            .child(div().font_semibold().child(workspace_label(locale, number)))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .when(
                                self.source_open || diagnostic.is_some() || self.frame.is_none(),
                                |v| v.child(locale.text(status)),
                            ),
                    )
                    .when(self.bundled_app && !compact, |row| {
                        row.child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(locale.text("editor-app-memory")),
                        )
                    })
                    .when(self.source_open, |row| {
                        row.children(self.frame.as_ref().map(|frame| {
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("v{}", frame.revision))
                        }))
                    })
                    .when(!self.bundled_app, |row| {
                        row.child(
                            touch_button("app-source")
                                .ghost()
                                .selected(self.source_open)
                                .toggled(self.source_open)
                                .accessibility_label(locale.text("editor-app-source"))
                                .tooltip(locale.text("editor-app-source"))
                                .child(crate::desk_ui::icon(
                                    include_bytes!("../../../../assets/icons/settings.svg"),
                                    cx,
                                ))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if window.has_marked_text(cx) {
                                        return;
                                    }
                                    if let Some(panel) =
                                        this.app_mut().filter(|p| p.number == number)
                                    {
                                        panel.source_open = !panel.source_open;
                                        panel.compact_inbox = false;
                                        if let Some(focus) = this.edit_focus(cx) {
                                            focus.focus(window, cx);
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .children(failed.map(|d| {
                let bound = self.bound(d);
                div()
                    .flex()
                    .flex_col()
                    .p_2()
                    .gap_1()
                    .when(!bound, |v| {
                        v.child(div().h(px(84.)).child(Editor::new(&d.input).readonly(true)))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .when(bound, |v| {
                                v.child(
                                    touch_button("retry-yumark-app-edit")
                                        .ghost()
                                        .child(locale.text("editor-app-retry"))
                                        .on_click(cx.listener(|v, _, window, cx| {
                                            if let Some(panel) = v.app_mut() {
                                                if let Some(d) = &mut panel.draft {
                                                    d.failed = false;
                                                    panel.schedule_edit(window, cx);
                                                    cx.notify();
                                                }
                                            }
                                        })),
                                )
                            })
                            .child(
                                touch_button("discard-yumark-app-edit")
                                    .ghost()
                                    .child(locale.text("editor-app-discard"))
                                    .on_click(cx.listener(|v, _, window, cx| {
                                        if let Some(panel) = v.app_mut() {
                                            panel.discard(window, cx);
                                        }
                                    })),
                            ),
                    )
            }))
            .children(diagnostic.map(|detail| {
                div()
                    .id("yumark-app-diagnostic")
                    .flex_none()
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .bg(theme.background)
                    .text_sm()
                    .text_color(theme.danger)
                    .child(detail.clone())
            }))
            .child(self.layout_body(layout, editor, locale, cx))
    }
}

fn workspace_label(locale: Locale, number: u64) -> String {
    let mut args = fuzukue_i18n::FluentArgs::new();
    args.set("number", number.to_string());
    locale.format("editor-app-workspace", &args)
}
