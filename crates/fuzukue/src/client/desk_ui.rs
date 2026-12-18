//! Shared presentation for the desk and the desktop pickers. No desk state
//! or transport is needed to display a location or choose a destination.
use crate::sizes::{touch_button, ICON_SIZE, TARGET_GAP};
use fuzukue_i18n::Locale;
use gpui_kit::{
    base::{Selectable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _}, h_flex, notification::Notification, v_flex,
        ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _,
    },
    div, prelude::*, px, Anchor, App, Div, ElementId, Hsla, Window,
};

pub const FOLDER: &[u8] = include_bytes!("../../assets/icons/folder.svg");
pub const SERVER: &[u8] = include_bytes!("../../assets/icons/server.svg");
pub const CHAT: &[u8] = include_bytes!("../../assets/icons/message-square.svg");
pub const SETTINGS: &[u8] = include_bytes!("../../assets/icons/settings.svg");
pub const BACK: &[u8] = include_bytes!("../../assets/icons/arrow-left.svg");
pub const BOOK: &[u8] = include_bytes!("../../assets/icons/book-open.svg");
pub const SEARCH: &[u8] = include_bytes!("../../assets/icons/search.svg");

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

pub fn section(title: &'static str, cx: &App) -> Div {
    group(cx).flex_none().min_w_0().p_3().gap_2()
        .child(div().text_sm().font_semibold().text_color(ink(cx)).child(title))
}

pub fn action(id: impl Into<ElementId>, data: &'static [u8], label: &'static str, cx: &App) -> Button {
    touch_button(id).ghost().justify_start()
        .accessibility_label(label)
        .child(h_flex().w_full().min_w_0().gap_3()
            .child(icon(data, cx))
            .child(div().min_w_0().truncate().child(label)))
}

pub fn back(id: impl Into<ElementId>, locale: Locale, cx: &App) -> Button {
    action(id, BACK, locale.text("research-back"), cx).flex_none()
}

pub fn choice(id: impl Into<ElementId>, selected: bool, name: String) -> Button {
    touch_button(id).ghost().w_full().flex_none().h(px(52.)).justify_start()
        .selected(selected).accessibility_label(name.clone()).tooltip(name)
}

// A leading mark also distinguishes selection from hover in dense tables.
// It occupies no column or button space, even at the minimum sidebar width.
pub fn selected<T: Styled + ParentElement>(row: T, cx: &App) -> T {
    row.relative().bg(ink(cx).opacity(if cx.theme().is_dark() { 0.16 } else { 0.10 }))
        .child(div().absolute().left_0().top_1().bottom_1().w(px(3.)).bg(ink(cx)))
}

pub fn status(message: impl Into<String>, error: bool, cx: &App) -> Div {
    let (data, color) = if error {
        (include_bytes!("../../assets/icons/triangle-alert.svg").as_slice(), cx.theme().danger)
    } else {
        (include_bytes!("../../assets/icons/info.svg").as_slice(), cx.theme().muted_foreground)
    };
    h_flex().w_full().min_w_0().gap_2().py_1().text_sm().text_color(color)
        .child(icon(data, cx).text_color(color))
        .child(div().flex_1().min_w_0().child(message.into()))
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

pub fn notice<T: 'static>(message: String, success: bool) -> Notification {
    let notice = if success { Notification::success(message) } else { Notification::warning(message) };
    notice.placement(Anchor::BottomCenter).id::<T>()
}

pub fn feedback<T: 'static>(message: String, success: bool, w: &mut Window, cx: &mut App) {
    w.push_notification(notice::<T>(message, success), cx);
}
