//! Shared presentation for the desk and the desktop pickers. No desk state
//! or transport is needed to display a location or choose a destination.
use crate::sizes::{touch_button, ICON_SIZE, TARGET_GAP};
use fuzukue_i18n::Locale;
use gpui_kit::{
    base::StyledExt as _,
    component::{
        button::ButtonVariants as _, h_flex, notification::Notification, v_flex,
        ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _,
    },
    div, prelude::*, px, Anchor, App, Div, Hsla, Window,
};

pub const FOLDER: &[u8] = include_bytes!("../../assets/icons/folder.svg");
pub const SERVER: &[u8] = include_bytes!("../../assets/icons/server.svg");

pub fn ink(cx: &App) -> Hsla {
    gpui_kit::rgb(if cx.theme().is_dark() { 0x83cbbc } else { 0x25695f }).into()
}

pub fn icon(data: &'static [u8], cx: &App) -> Icon {
    Icon::default().data(data).with_size(ICON_SIZE).text_color(ink(cx)).flex_none()
}

pub fn group(cx: &App) -> Div {
    v_flex()
        .w_full()
        .border_1()
        .rounded_lg()
        .border_color(cx.theme().border)
        .bg(ink(cx).opacity(if cx.theme().is_dark() { 0.035 } else { 0.022 }))
}

pub fn heading(data: &'static [u8], title: impl IntoElement, cx: &App) -> Div {
    h_flex().min_w_0().gap_3()
        .child(icon(data, cx).with_size(px(26.)))
        .child(title)
}

pub fn dialog_width(window: &Window, preferred: f32) -> gpui_kit::Pixels {
    let padding = gpui_kit::component::window_paddings(window);
    px(preferred).min(window.viewport_size().width - padding.left - padding.right - px(24.))
}

pub fn dialog_title(data: &'static [u8], title: &'static str, locale: Locale, cx: &App) -> Div {
    let close = locale.text("fuzukue-client-close");
    h_flex().justify_between().gap(TARGET_GAP)
        .child(heading(data, div().min_w_0().font_semibold().child(title), cx))
        .child(touch_button("close").ghost().flex_none().icon(IconName::Close)
            .accessibility_label(close).tooltip(close)
            .on_click(|_, w, cx| w.close_dialog(cx)))
}

pub fn actions() -> Div {
    h_flex().w_full().flex_none().flex_wrap().justify_end().gap(TARGET_GAP)
}

// Keep the state next to the name, visible even when a long name is clipped.
// Callers can supply a richer detail line (page number, error, etc.).
pub fn row(
    data: &'static [u8], title: String, status: Option<&'static str>,
    detail: impl IntoElement, cx: &App,
) -> Div {
    let heading = h_flex().w_full().min_w_0().gap_2()
        .child(div().min_w_0().truncate().font_semibold().child(title))
        .when_some(status, |h, s| h.child(div().flex_none().text_xs().text_color(ink(cx)).child(s)));
    h_flex().w_full().min_w_0().gap_3()
        .child(icon(data, cx))
        .child(v_flex().min_w_0().flex_1().text_left().line_height(px(21.))
            .child(heading).child(detail))
}

pub fn context(
    data: &'static [u8], title: String, status: Option<&'static str>, detail: String, cx: &App,
) -> Div {
    row(data, title, status, div().min_w_0().truncate().text_xs()
        .text_color(cx.theme().muted_foreground).child(detail), cx)
}

pub fn feedback<T: 'static>(message: String, success: bool, w: &mut Window, cx: &mut App) {
    let notice = if success { Notification::success(message) } else { Notification::warning(message) };
    w.push_notification(notice.placement(Anchor::BottomCenter).id::<T>(), cx);
}
