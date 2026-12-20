use gpui_kit::{
    ElementId, Entity, ParentElement as _, Pixels, SharedString, Styled,
    component::{
        IconName, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Textarea, TextareaState},
    },
    px,
};

pub(super) const TOUCH_TARGET: Pixels = px(44.);
pub(super) const ICON_SIZE: Pixels = px(20.);
pub(super) const TARGET_GAP: Pixels = px(8.);
pub(super) const ROW_HEIGHT: Pixels = TOUCH_TARGET;
pub(super) const CONTROL_HEIGHT: Pixels = TOUCH_TARGET;

pub(super) fn touch_button(id: impl Into<ElementId>) -> Button {
    // GPUI Kit renders icons at 75% of a button's custom size.
    Button::new(id)
        .with_size(ICON_SIZE / 0.75)
        .min_w(TOUCH_TARGET)
        .min_h(CONTROL_HEIGHT)
        .px(TARGET_GAP)
}

pub(super) fn touch_textarea(
    input: &Entity<TextareaState>,
    label: impl Into<SharedString>,
) -> Textarea {
    // The large textarea adds 10px above and below the auto-growing text area.
    crate::chat_ui::composer_textarea(input, label)
        .large()
        .px_0()
        .text_base()
        .line_height(CONTROL_HEIGHT - px(20.))
}

pub(super) fn dialog_title(title: &'static str, close: &'static str) -> impl gpui_kit::IntoElement {
    h_flex()
        .justify_between()
        .gap(TARGET_GAP)
        .child(title)
        .child(
            touch_button("close")
                .ghost()
                .icon(IconName::Close)
                .accessibility_label(close)
                .tooltip(close)
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
}

pub(super) const STATUS_DOT_SIZE: Pixels = px(6.);
pub(super) const STATUS_GAP: Pixels = px(4.);
pub(super) const STATUS_PULSE_PERIOD: std::time::Duration = std::time::Duration::from_millis(1350);
pub(super) const STATUS_PULSE_FRAME: std::time::Duration = std::time::Duration::from_millis(40);
pub(super) const THINKING_ELAPSED_DELAY: u64 = 4;
