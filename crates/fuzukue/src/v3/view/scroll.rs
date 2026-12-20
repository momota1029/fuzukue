//! Use one scroll handle for wheel, caret reveal, and the visible thumb.
//! Only one physical page is rasterized at a time. A short transition on
//! the track allows dragging through pages, even for slides that fit.
use super::*;
use gpui_kit::{
    base::{Scrollbar, ScrollbarHandle, ScrollbarMode},
    App, Pixels, Point, RenderOnce, ScrollHandle, Size, Stateful,
};
use std::{cell::Cell, rc::Rc};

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

pub(crate) type Seek = Rc<Cell<Option<usize>>>;
#[derive(Clone)]
pub(super) struct Pages {
    handle: ScrollHandle,
    page: usize,
    count: usize,
    seek: Seek,
}
impl Pages {
    pub fn new(handle: &ScrollHandle, page: usize, count: usize, seek: Seek) -> Self {
        Self {
            handle: handle.clone(),
            page,
            count: count.max(1),
            seek,
        }
    }
    fn stride(&self) -> Pixels {
        let height = self.handle.bounds().size.height;
        let max = self.handle.max_offset().y;
        (max + px(30.)).max(height * 0.35).max(px(1.))
    }
}
fn split(y: Pixels, stride: Pixels, limit: Pixels, count: usize) -> (usize, Pixels) {
    let page = (((y + (stride - limit) * 0.5) / stride).floor() as usize).min(count - 1);
    (page, (y - stride * page as f32).clamp(px(0.), limit))
}
impl ScrollbarHandle for Pages {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.handle.bounds()
    }
    fn content_size(&self) -> Size<Pixels> {
        let mut size = self.handle.content_size();
        size.height += self.stride() * (self.count - 1) as f32;
        size
    }
    fn offset(&self) -> Point<Pixels> {
        let mut point = self.handle.offset();
        point.y -= self.stride() * self.page as f32;
        point
    }
    fn set_offset(&self, mut offset: Point<Pixels>) {
        let (page, y) = split(
            -offset.y,
            self.stride(),
            self.handle.max_offset().y,
            self.count,
        );
        offset.y = -y;
        self.handle.set_offset(offset);
        self.seek.set(Some(page));
    }
}
#[test]
fn track_covers_the_last_pixel_and_short_slides() {
    for page in 0..5 {
        for y in [0., 14., 900.] {
            assert_eq!(
                split(px(page as f32 * 930. + y), px(930.), px(900.), 5),
                (page, px(y))
            );
        }
        assert_eq!(
            split(px(page as f32 * 200.), px(200.), px(0.), 5),
            (page, px(0.))
        );
    }
}
