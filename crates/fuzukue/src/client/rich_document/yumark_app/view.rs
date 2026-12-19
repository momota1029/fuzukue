//! The document chooses the layout. Only the host owns native editor state.
use super::*;
use fuzukue_i18n::Locale;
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
                Node::Row { children, .. } | Node::Column { children, .. } => {
                    nodes.extend(children)
                }
                Node::Editor { id, value } => {
                    let input = if let Some(input) = previous.remove(id) {
                        if input.read(cx).text() != value.as_str() {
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
                        cx.new(|cx| {
                            EditorState::new(window, cx)
                                .soft_wrap(true)
                                .line_number(false)
                                .default_value(value.clone())
                        })
                    };
                    self.editors.insert(id.clone(), input);
                }
                _ => {}
            }
        }
    }

    fn node(&self, node: &Node, revision: u64, root: bool, cx: &Context<Viewer>) -> AnyElement {
        let theme = cx.theme();
        match node {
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
            Node::Editor { id, value } => {
                let lines = value.lines().take(10).count().max(1);
                let height = crate::fonts::theme_size(cx) * (1.6 * lines as f32) + px(20.);
                div()
                    .id(format!("yumark-app-editor-{id}"))
                    .min_w(px(88.))
                    .flex_grow(1.)
                    .h(height)
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(crate::fonts::prose_editor(
                        Editor::new(&self.editors[id])
                            .aria_label(id.clone())
                            .readonly(true)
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
                touch_button(format!("yumark-app-button-{key}"))
                    .primary()
                    .px_4()
                    .accessibility_label(title.clone())
                    .tooltip(action.clone())
                    .disabled(self.busy())
                    .child(title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(app) = this.app_mut() {
                            app.click(revision, key.clone());
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    pub(in super::super) fn pane(&self, locale: Locale, cx: &Context<Viewer>) -> impl IntoElement {
        let theme = cx.theme();
        let status = if self.disconnected.is_some() {
            "editor-app-stopped"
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
            .flex_none()
            .w(relative(0.5))
            .h_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.muted)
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
                    .child(div().font_semibold().child("Yumark App"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.muted_foreground)
                            .child(locale.text(status)),
                    )
                    .children(self.frame.as_ref().map(|frame| {
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("v{}", frame.revision))
                    })),
            )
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
            .child(
                div()
                    .id("yumark-app-screen")
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_3()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when_some(self.frame.as_ref(), |body, frame| {
                        body.children(
                            frame
                                .screen
                                .iter()
                                .map(|node| self.node(node, frame.revision, true, cx)),
                        )
                    }),
            )
    }
}
