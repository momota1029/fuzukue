//! The central work area reserves one row for chat. Expanding the composer
//! covers the bottom of that area without moving the paper or the Inbox.
use super::{
    composing, desk_ui,
    rich_document::Viewer,
    sizes::{touch_button, touch_textarea},
    Client,
};
use gpui_kit::{
    base::{
        input::Enter,
        motion::{MotionReveal, Presence, Transition},
        Disableable as _, StyledExt as _,
    },
    component::{button::ButtonVariants as _, h_flex, v_flex, ActiveTheme as _, Icon},
    div,
    prelude::*,
    AnyElement, App, Context, Entity, Focusable as _, Pixels, Window,
};
use std::time::Duration;

impl Client {
    pub(super) fn app_chat_pending(&self, id: gpui_kit::EntityId, number: u64, cx: &App) -> bool {
        self.app_chats
            .get(&(id, number))
            .is_some_and(|chat| chat.sending || chat.input.read(cx).text().len() != 0)
    }

    pub(super) fn app_chat_bar(
        &mut self,
        viewer: &Entity<Viewer>,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let number = viewer.read(cx).app_workspace_number()?;
        let (left, right, bottom) = viewer.read(cx).app_chat_insets(width)?;
        let key = (viewer.entity_id(), number);
        self.ensure_app_chat(number, viewer, window, cx);
        let chat = &self.app_chats[&key];
        let title = chat.thread.as_ref().map(|id| {
            self.threads
                .iter()
                .find(|t| &t.id == id)
                .map(|t| t.title.clone())
                .unwrap_or_else(|| self.locale.text("fuzukue-client-new-thread").into())
        });
        let input = chat.input.clone();
        let focus = input.read(cx).focus_handle(cx);
        let expanded = chat.hovered || chat.pinned || focus.is_focused(window) || chat.sending;
        let reveal = Presence::new(format!("app-chat-{:?}-{number}", key.0), expanded)
            .transition(Transition::new(Duration::from_millis(160)))
            .sample(window, cx);
        let locale = self.locale;
        let theme = cx.theme();
        let enabled = !chat.sending
            && !self.tab_busy
            && self.close_request.is_none()
            && !input.read(cx).value().trim().is_empty();
        let hover = key;
        let click = key;
        let close = key;
        let owner = self.tab_focus.clone();
        let editor = input.clone();
        let stop = self.tab_focus.clone();
        let clear = key;
        let keyboard_owner = key;
        let icon = if expanded {
            include_bytes!("../../assets/icons/chevron-down.svg").as_slice()
        } else {
            include_bytes!("../../assets/icons/chevron-up.svg").as_slice()
        };
        let handle = touch_button("app-chat-handle")
            .ghost()
            .w_full()
            .accessibility_label(locale.text("fuzukue-client-app-chat"))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(desk_ui::icon(desk_ui::CHAT, cx))
                    .child(
                        div()
                            .font_semibold()
                            .child(locale.text("fuzukue-client-app-chat")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(title.unwrap_or_else(|| {
                                locale.text("fuzukue-client-document-command-new").into()
                            })),
                    )
                    .child(desk_ui::icon(icon, cx)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if composing(&input, window, cx) {
                    return;
                }
                if let Some(chat) = this.app_chats.get_mut(&click) {
                    if chat.pinned || focus.is_focused(window) {
                        chat.pinned = false;
                        chat.hovered = false;
                        owner.focus(window, cx);
                    } else {
                        chat.pinned = true;
                        focus.focus(window, cx);
                    }
                    cx.notify();
                }
            }));
        let panel = v_flex()
            .id("app-chat-overlay")
            .absolute()
            .left(left)
            .right(right)
            .bottom(bottom)
            .bg(theme.background)
            .occlude()
            .border_t_1()
            .border_color(theme.border)
            .px_2()
            .py_1()
            .on_hover(cx.listener(move |this, over: &bool, w, cx| {
                if *over && (w.last_input_was_touch() || w.last_input_was_keyboard()) {
                    return;
                }
                if let Some(chat) = this.app_chats.get_mut(&hover) {
                    if chat.hovered != *over {
                        chat.hovered = *over;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                if let Some(chat) = this.app_chats.get_mut(&close) {
                    if chat.pinned || chat.hovered {
                        chat.hovered = false;
                        chat.pinned = false;
                        cx.notify();
                    }
                }
            }))
            .child(handle)
            .when(reveal.should_render(), |v| {
                let body =
                    v_flex()
                        .w_full()
                        .py_1()
                        .gap_1()
                        .child(
                            div()
                                .pl_2()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(locale.text("fuzukue-client-app-chat-scope")),
                        )
                        .children(
                            chat.error.clone().map(|message| {
                                div().text_sm().text_color(theme.danger).child(message)
                            }),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .items_end()
                                .border_1()
                                .rounded_lg()
                                .border_color(theme.border)
                                .pl_2()
                                .p_1()
                                .gap_1()
                                .child(
                                    div()
                                        .id("app-chat-field")
                                        .flex_1()
                                        .min_w_0()
                                        .capture_action(cx.listener(
                                            move |this, action: &Enter, w, cx| {
                                                if composing(&editor, w, cx) {
                                                    cx.stop_propagation();
                                                } else if action.secondary && !action.shift {
                                                    this.send_app_chat(&keyboard_owner, w, cx);
                                                    cx.stop_propagation();
                                                }
                                            },
                                        ))
                                        .on_key_down(cx.listener(
                                            move |this, event: &gpui_kit::KeyDownEvent, w, cx| {
                                                if event.keystroke.key != "escape" {
                                                    return;
                                                }
                                                if let Some(chat) = this.app_chats.get_mut(&clear) {
                                                    if composing(&chat.input, w, cx) {
                                                        return;
                                                    }
                                                    chat.hovered = false;
                                                    chat.pinned = false;
                                                    stop.focus(w, cx);
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .child(touch_textarea(
                                            &chat.input,
                                            locale.text("fuzukue-client-app-chat-message"),
                                        )),
                                )
                                .when_some(chat.thread.clone(), |v, thread| {
                                    v.child(
                                        touch_button("app-chat-open")
                                            .ghost()
                                            .icon(Icon::default().data(desk_ui::CHAT))
                                            .tooltip(locale.text("fuzukue-client-app-chat-open"))
                                            .accessibility_label(
                                                locale.text("fuzukue-client-app-chat-open"),
                                            )
                                            .disabled(self.tab_busy || chat.sending)
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                this.open_conversation(thread.clone(), w, cx)
                                            })),
                                    )
                                })
                                .child(
                                    touch_button("app-chat-send")
                                        .primary()
                                        .disabled(!enabled)
                                        .icon(Icon::default().data(include_bytes!(
                                            "../../assets/icons/chevron-up.svg"
                                        )))
                                        .accessibility_label(
                                            locale.text("fuzukue-client-app-chat-send"),
                                        )
                                        .tooltip(locale.text("fuzukue-client-app-chat-send"))
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            this.send_app_chat(&key, w, cx)
                                        })),
                                ),
                        );
                v.child(MotionReveal::new(
                    "app-chat-drawer",
                    reveal.progress,
                    body.into_any_element(),
                ))
            });
        Some(panel.into_any_element())
    }
}
