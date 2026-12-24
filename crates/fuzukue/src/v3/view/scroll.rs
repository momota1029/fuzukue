//! A visible thumb shares the actual content offset with wheel and caret motion.
use super::*;
use gpui_kit::{
    base::{Scrollbar, ScrollbarHandle, ScrollbarMode},
    App, RenderOnce, ScrollHandle, Stateful,
};

pub(super) fn frame(body: Stateful<Div>, handle: &(impl ScrollbarHandle + Clone)) -> Div {
    v_flex()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .child(body)
        .child(Scrollbar::vertical(handle).mode(ScrollbarMode::Always))
}

#[derive(IntoElement)]
pub(super) struct Panel {
    pub id: String,
    pub body: Stateful<Div>,
}
impl RenderOnce for Panel {
    fn render(self, w: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = w
            .use_keyed_state(self.id, cx, |_, _| ScrollHandle::new())
            .read(cx)
            .clone();
        frame(self.body.track_scroll(&scroll), &scroll)
    }
}
