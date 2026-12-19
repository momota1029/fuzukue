//! Keep the chat anchored to the center. On small windows the Inbox
//! takes the center's place and its switcher stays on the bottom edge.
use super::*;
use fuzukue_i18n::Locale;
use gpui_kit::{component::h_flex, relative, Stateful};

pub(super) struct Layout {
    left: Pixels,
    right: Pixels,
    center: bool,
    compact: bool,
    inbox: bool,
}

impl Layout {
    fn new(width: Pixels, source: bool, has_tabs: bool, show_tab: bool) -> Self {
        let compact = has_tabs && width < px(700.);
        let right = if has_tabs && !compact {
            (width * 0.27).clamp(px(252.), px(380.))
        } else {
            px(0.)
        };
        let inbox = has_tabs && (!compact || show_tab);
        let space = width - right;
        let center = !(compact && inbox) && (!source || space >= px(710.));
        let left = if !source || (compact && inbox) {
            px(0.)
        } else if center {
            space * 0.48
        } else {
            space
        };
        Self {
            left,
            right,
            center,
            inbox,
            compact,
        }
    }
}

impl Viewer {
    pub(crate) fn app_chat_insets(&self, width: Pixels) -> Option<(Pixels, Pixels, Pixels)> {
        let app = self.app()?;
        let reference = self.reference_width(width);
        let layout = app.layout(width - reference);
        layout.center.then_some((
            layout.left,
            layout.right + reference,
            if layout.compact {
                crate::sizes::CONTROL_HEIGHT + px(10.)
            } else {
                px(0.)
            },
        ))
    }
}

impl Panel {
    pub(super) fn layout(&self, width: Pixels) -> Layout {
        Layout::new(
            width,
            self.source_open,
            self.selected_inbox.is_some(),
            self.compact_inbox,
        )
    }

    pub(super) fn layout_body(
        &self,
        layout: Layout,
        editor: Stateful<Div>,
        locale: Locale,
        cx: &Context<Viewer>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let main = div()
            .id("yumark-app-screen")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .items_center()
            .bg(theme.background)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .w_full()
                    .max_w(px(820.))
                    // Let the workspace fill the area above the chat handle.
                    // Taller content still scrolls with its bottom padding.
                    .min_h(relative(1.))
                    .gap_3()
                    .px(px(if layout.compact { 14. } else { 28. }))
                    .pt_6()
                    .pb(px(80.))
                    .when_some(self.frame.as_ref(), |body, f| {
                        body.children(
                            f.screen
                                .iter()
                                .filter(|n| !matches!(n, Node::Inbox { .. }))
                                .map(|node| self.node(node, f.revision, true, cx)),
                        )
                    }),
            );
        let body = h_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .overflow_hidden()
            .when(layout.left > px(0.), |row| {
                row.child(
                    div()
                        .flex()
                        .flex_none()
                        .w(layout.left)
                        .min_w_0()
                        .h_full()
                        .border_r_1()
                        .border_color(theme.border)
                        .child(editor),
                )
            })
            .when(layout.center, |row| row.child(main))
            .when(layout.inbox, |row| {
                row.child(self.inbox_pane(&layout, locale, cx))
            });
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(body)
            .when(layout.compact, |v| {
                v.child(self.inbox_tabs(true, locale, cx))
            })
    }

    fn inbox_pane(
        &self,
        layout: &Layout,
        locale: Locale,
        cx: &Context<Viewer>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let contents = self.frame.as_ref().and_then(|f| {
            f.screen.iter().find_map(|node| match node {
                Node::Inbox { id, children, .. } if self.selected_inbox.as_ref() == Some(id) => {
                    Some((f, id, children))
                }
                _ => None,
            })
        });
        div()
            .id("app-inbox")
            .flex()
            .flex_col()
            .h_full()
            .min_w_0()
            .when(layout.compact, |v| v.flex_1())
            .when(!layout.compact, |v| {
                v.flex_none()
                    .w(layout.right)
                    .border_l_1()
                    .border_color(theme.border)
            })
            .bg(theme.sidebar)
            .child(
                h_flex()
                    .flex_none()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .font_semibold()
                    .child(crate::desk_ui::icon(
                        include_bytes!("../../../../assets/icons/inbox.svg"),
                        cx,
                    ))
                    .child("Inbox"),
            )
            .when_some(contents, |body, (f, id, children)| {
                body.child(
                    div()
                        .id(format!("app-inbox-content-{id}"))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .px_3()
                        .pb_3()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&self.inbox_scroll[id])
                        .children(children.iter().map(|n| self.node(n, f.revision, true, cx))),
                )
            })
            .when(!layout.compact, |v| {
                v.child(self.inbox_tabs(false, locale, cx))
            })
    }

    fn inbox_tabs(&self, compact: bool, locale: Locale, cx: &Context<Viewer>) -> impl IntoElement {
        let number = self.number;
        let choose = move |id: Option<String>,
                           this: &mut Viewer,
                           window: &mut Window,
                           cx: &mut Context<Viewer>| {
            if window.has_marked_text(cx) {
                return;
            }
            if let Some(app) = this.app_mut().filter(|a| a.number == number) {
                app.compact_inbox = id.is_some();
                if let Some(id) = id {
                    if app.inbox_scroll.contains_key(&id) {
                        app.selected_inbox = Some(id);
                    }
                } else {
                    app.source_open = false;
                }
                app.focus.focus(window, cx);
                cx.notify();
            }
        };
        h_flex()
            .id("app-inbox-tabs")
            .flex_none()
            .gap_1()
            .w_full()
            .h(crate::sizes::CONTROL_HEIGHT + px(10.))
            .px_2()
            .bg(cx.theme().background)
            .border_t_1()
            .border_color(cx.theme().border)
            .overflow_x_scroll()
            .when(compact, |tabs| {
                tabs.child(
                    touch_button("app-workspace-center")
                        .ghost()
                        .flex_none()
                        .selected(!self.compact_inbox)
                        .label(locale.text("editor-app-center"))
                        .on_click(cx.listener(move |v, _, w, cx| choose(None, v, w, cx))),
                )
            })
            .when_some(self.frame.as_ref(), |tabs, frame| {
                tabs.children(frame.screen.iter().filter_map(|node| {
                    let Node::Inbox { id, title, .. } = node else {
                        return None;
                    };
                    let selected = (!compact || self.compact_inbox)
                        && self.selected_inbox.as_ref() == Some(id);
                    let id = id.clone();
                    Some(
                        touch_button(format!("app-inbox-tab-{id}"))
                            .ghost()
                            .flex_none()
                            .selected(selected)
                            .toggled(selected)
                            .accessibility_label(title.clone())
                            .tooltip(title.clone())
                            .child(div().max_w(px(155.)).truncate().child(title.clone()))
                            .on_click(
                                cx.listener(move |v, _, w, cx| choose(Some(id.clone()), v, w, cx)),
                            ),
                    )
                }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_windows_give_each_surface_its_own_turn() {
        let wide = Layout::new(px(1200.), true, true, true);
        assert!(wide.center && wide.inbox && wide.left > px(0.) && wide.right > px(0.));
        for width in [360., 520., 675.] {
            let main = Layout::new(px(width), false, true, false);
            assert!(main.center && main.compact && !main.inbox);
            let inbox = Layout::new(px(width), false, true, true);
            assert!(inbox.inbox && !inbox.center);
            let code = Layout::new(px(width), true, true, false);
            assert!(!code.center && code.left == px(width) && !code.inbox);
        }
    }
}
