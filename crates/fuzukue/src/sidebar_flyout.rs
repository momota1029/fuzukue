use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui_kit::{
    component::{h_flex, ActiveTheme as _}, point, prelude::*, px, size,
    Bounds, Context, Div, Pixels, ScrollHandle, Size, Stateful, Task, Window,
};

use crate::{icons::Symbol, sidebar::{row_button, TREE_ROW_HEIGHT}, Workbench};

const COLUMN_WIDTH: Pixels = px(288.);
const MIN_COLUMN_WIDTH: Pixels = px(160.);

pub(crate) fn flyout_row_height(window: &Window, cx: &Context<Workbench>) -> Pixels {
    let rem = cx.theme().font_size;
    let line = crate::appearance::UI_LINE_HEIGHT.to_pixels((rem * 0.875).into(), rem);
    TREE_ROW_HEIGHT.max(window.pixel_snap(line))
}

pub(crate) fn column_height(content_height: Pixels, viewport: Size<Pixels>) -> Pixels {
    content_height.min(viewport.height)
}

pub(crate) fn root_column(anchor: Bounds<Pixels>, height: Pixels, viewport: Size<Pixels>) -> Bounds<Pixels> {
    let width = COLUMN_WIDTH.min(viewport.width);
    let x = if anchor.right() + width > viewport.width && anchor.left() >= width {
        anchor.left() - width
    } else {
        anchor.right().clamp(px(0.), viewport.width - width)
    };
    Bounds::new(point(x, anchor.top().clamp(px(0.), viewport.height - height)), size(width, height))
}

pub(crate) fn child_column(
    parent: Bounds<Pixels>, row_top: Pixels, height: Pixels, viewport: Size<Pixels>,
) -> Option<Bounds<Pixels>> {
    let left = parent.left();
    let right = viewport.width - parent.right();
    let opens_right = right >= COLUMN_WIDTH || (left < COLUMN_WIDTH && right >= left);
    let width = COLUMN_WIDTH.min(if opens_right { right } else { left });
    if width < MIN_COLUMN_WIDTH {
        return None;
    }
    let x = if opens_right { parent.right() } else { left - width };
    let y = row_top.clamp(px(0.), viewport.height - height);
    Some(Bounds::new(point(x, y), size(width, height)))
}

#[derive(Clone, Copy, PartialEq)]
enum Direction { Up, Down }

impl Direction {
    fn sign(self) -> f32 {
        match self { Self::Up => 1., Self::Down => -1. }
    }
}

#[derive(Default)]
pub(crate) struct FlyoutScroll {
    pub(crate) handle: ScrollHandle,
    hover: Rc<RefCell<Option<(Direction, Task<()>)>>>,
}

impl FlyoutScroll {
    pub(crate) fn edge_insets(&self, height: Pixels, content_height: Pixels) -> (Pixels, Pixels) {
        let strip = TREE_ROW_HEIGHT.min((height - px(2.)).max(px(0.)) / 3.);
        let offset = self.handle.offset().y;
        let top = if offset < px(0.) { strip } else { px(0.) };
        let bottom = if offset > height - content_height { strip } else { px(0.) };
        (top, bottom)
    }

    pub(crate) fn edges(
        &self, panel: Stateful<Div>, id: &str, height: Pixels, content_height: Pixels, cx: &Context<Workbench>,
    ) -> Stateful<Div> {
        let (top, bottom) = self.edge_insets(height, content_height);
        panel.h(height).overflow_hidden()
            .children((top > px(0.)).then(|| self.edge(id, Direction::Up, top, height, cx)))
            .children((bottom > px(0.)).then(|| self.edge(id, Direction::Down, bottom, height, cx)))
    }

    fn edge(
        &self, id: &str, direction: Direction, strip: Pixels, height: Pixels, cx: &Context<Workbench>,
    ) -> impl IntoElement {
        let (suffix, icon) = match direction {
            Direction::Up => ("up", Symbol::ChevronUp),
            Direction::Down => ("more", Symbol::ChevronDown),
        };
        let scroll = self.handle.clone();
        let click_scroll = scroll.clone();
        let task = self.hover.clone();
        h_flex().absolute().left(px(1.)).right(px(1.)).h(strip).justify_center()
            .when(direction == Direction::Up, |edge| edge.top(px(1.)))
            .when(direction == Direction::Down, |edge| edge.bottom(px(1.)))
            .bg(cx.theme().background).occlude()
            .child(row_button(format!("{id}-{suffix}"), icon, match direction {
                Direction::Up => tr!("sidebar-flyout-scroll-up"),
                Direction::Down => tr!("sidebar-more-files"),
            }).w_full().h_full()
                .on_click(cx.listener(move |_, _, _, cx| {
                    let y = click_scroll.offset().y + direction.sign() * (height - strip * 2. - TREE_ROW_HEIGHT).max(TREE_ROW_HEIGHT);
                    click_scroll.set_offset(point(px(0.), y.clamp(-click_scroll.max_offset().y, px(0.))));
                    cx.notify();
                })))
            .id(format!("{id}-edge-{suffix}"))
            .on_hover(cx.listener(move |_, hovered: &bool, _, cx| {
                let mut task = task.borrow_mut();
                if !*hovered {
                    if task.as_ref().is_some_and(|(current, _)| *current == direction) {
                        task.take();
                    }
                    return;
                }
                let scroll = scroll.clone();
                *task = Some((direction, cx.spawn(async move |this, cx| loop {
                    cx.background_executor().timer(Duration::from_millis(35)).await;
                    let old = scroll.offset().y;
                    let next = (old + px(10.) * direction.sign()).clamp(-scroll.max_offset().y, px(0.));
                    if next == old {
                        break;
                    }
                    scroll.set_offset(point(px(0.), next));
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                })));
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascade_columns_touch_and_use_available_width() {
        let anchor = Bounds::new(point(px(230.), px(90.)), size(px(24.), px(24.)));
        let height = px(216.);
        let wide = size(px(1480.), px(860.));
        assert_eq!(column_height(px(700.), wide), px(700.));
        assert_eq!(column_height(px(1000.), wide), wide.height);
        let parent = root_column(anchor, height, wide);
        assert_eq!(parent.left(), anchor.right());
        assert_eq!(parent.top(), anchor.top());
        let child = child_column(parent, px(135.), height, wide).unwrap();
        assert_eq!(child.left(), parent.right());
        assert_eq!(child.top(), px(135.));

        let narrow = size(px(660.), px(820.));
        let parent = root_column(anchor, height, narrow);
        let child = child_column(parent, px(700.), height, narrow).unwrap();
        assert_eq!(child.right(), parent.left());
        assert_eq!(child.size.width, px(254.));
        assert_eq!(child.bottom(), narrow.height);
    }
}
