use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui_kit::{
    component::{button::{Button, ButtonVariants as _}, h_flex, ActiveTheme as _, Icon, Sizable as _}, point, prelude::*, px, size,
    Bounds, Context, Div, Pixels, ScrollHandle, Size, Stateful, Task,
};

use fuzukue_i18n::Locale;

pub(crate) const COLUMN_WIDTH: Pixels = px(288.);
const MIN_COLUMN_WIDTH: Pixels = px(160.);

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

/// Keep the child flush with the visible portion of its parent row, including
/// after scrolling. A narrow viewport may need a back button to reach the parent.
pub(crate) struct Cascade {
    anchor: Bounds<Pixels>,
    viewport: Size<Pixels>,
    row_height: Pixels,
    pub(crate) panels: Vec<Bounds<Pixels>>,
    insets: (Pixels, Pixels),
    offset: Pixels,
}

pub(crate) struct Placement {
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) content_height: Pixels,
    pub(crate) back: bool,
}

impl Cascade {
    pub(crate) fn new(anchor: Bounds<Pixels>, viewport: Size<Pixels>, row_height: Pixels) -> Self {
        Self { anchor, viewport, row_height, panels: Vec::new(), insets: Default::default(), offset: px(0.) }
    }

    pub(crate) fn push(
        &mut self, parent_row: usize, rows: usize, scroll: &FlyoutScroll, allow_back: bool,
    ) -> Option<Placement> {
        let mut content_height = self.row_height * rows as f32 + px(2.);
        let height = column_height(content_height, self.viewport);
        let mut back = false;
        let mut bounds = if let Some(&parent) = self.panels.last() {
            let top = parent.top() + px(1.) + self.insets.0;
            let bottom = parent.bottom() - px(1.) - self.insets.1;
            let row_top = parent.top() + px(1.) + self.row_height * parent_row as f32 + self.offset;
            if row_top + self.row_height <= top || row_top >= bottom {
                return None;
            }
            let row_top = row_top.max(top);
            if let Some(mut child) = child_column(parent, row_top, height, self.viewport) {
                if allow_back && self.panels.iter().any(|other|
                    other.left() < child.right() && child.left() < other.right())
                {
                    // Prefer a slightly narrower column to covering a previous one.
                    let right = self.viewport.width - parent.right();
                    if child.right() == parent.left() && right >= MIN_COLUMN_WIDTH
                        && self.panels.iter().all(|other| other.right() <= parent.right())
                    {
                        child.origin.x = parent.right();
                        child.size.width = right.min(COLUMN_WIDTH);
                    } else {
                        back = true;
                    }
                }
                child
            } else if allow_back {
                back = true;
                root_column(self.anchor, height, self.viewport)
            } else {
                return None;
            }
        } else {
            root_column(self.anchor, height, self.viewport)
        };
        if back {
            content_height += self.row_height;
            bounds.size.height = column_height(content_height, self.viewport);
            bounds.origin.y = bounds.origin.y.min(self.viewport.height - bounds.size.height);
        }
        self.panels.push(bounds);
        self.insets = scroll.edge_insets(bounds.size.height, content_height);
        self.offset = scroll.handle.offset().y;
        Some(Placement { bounds, content_height, back })
    }
}

/// Crossing another row on the way to a child should not immediately switch folders.
#[derive(Default)]
pub(crate) struct FlyoutHover(Option<(usize, usize, Task<()>)>);

impl FlyoutHover {
    pub(crate) fn cancel(&mut self) { self.0 = None; }

    pub(crate) fn leave(&mut self, depth: usize, index: usize) {
        if self.0.as_ref().is_some_and(|(d, i, _)| (*d, *i) == (depth, index)) {
            self.cancel();
        }
    }

    pub(crate) fn delay<T: 'static>(
        &mut self, depth: usize, index: usize, cx: &mut Context<T>,
        action: impl FnOnce(&mut T, &mut Context<T>) + 'static,
    ) {
        self.0 = Some((depth, index, cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_millis(175)).await;
            let _ = view.update(cx, action);
        })));
    }
}

pub(crate) fn next_row(
    current: Option<usize>, count: usize, backwards: bool, enabled: impl Fn(usize) -> bool,
) -> Option<usize> {
    let start = current.unwrap_or(if backwards { 0 } else { count.saturating_sub(1) });
    (1..=count)
        .map(|step| if backwards { (start + count - step) % count } else { (start + step) % count })
        .find(|&index| enabled(index))
}

#[derive(Clone, Copy, PartialEq)]
enum Direction { Up, Down }

impl Direction {
    fn sign(self) -> f32 {
        match self { Self::Up => 1., Self::Down => -1. }
    }
}

const EDGE_HEIGHT: Pixels = px(32.);

#[derive(Default)]
pub(crate) struct FlyoutScroll {
    pub(crate) handle: ScrollHandle,
    hover: Rc<RefCell<Option<(Direction, Task<()>)>>>,
}

impl FlyoutScroll {
    pub(crate) fn edge_insets(&self, height: Pixels, content_height: Pixels) -> (Pixels, Pixels) {
        let strip = EDGE_HEIGHT.min((height - px(2.)).max(px(0.)) / 3.);
        let offset = self.handle.offset().y;
        let top = if offset < px(0.) { strip } else { px(0.) };
        let bottom = if offset > height - content_height { strip } else { px(0.) };
        (top, bottom)
    }

    pub(crate) fn edges<T: 'static>(
        &self, panel: Stateful<Div>, id: &str, height: Pixels, content_height: Pixels, locale: Locale, cx: &Context<T>,
    ) -> Stateful<Div> {
        let (top, bottom) = self.edge_insets(height, content_height);
        panel.h(height).overflow_hidden()
            .children((top > px(0.)).then(|| self.edge(id, Direction::Up, top, height, locale, cx)))
            .children((bottom > px(0.)).then(|| self.edge(id, Direction::Down, bottom, height, locale, cx)))
    }

    fn edge<T: 'static>(
        &self, id: &str, direction: Direction, strip: Pixels, height: Pixels, locale: Locale, cx: &Context<T>,
    ) -> impl IntoElement {
        let (suffix, label, icon) = match direction {
            Direction::Up => ("up", locale.text("sidebar-flyout-scroll-up"), include_bytes!("../assets/icons/chevron-up.svg").as_slice()),
            Direction::Down => ("more", locale.text("sidebar-more-files"), include_bytes!("../assets/icons/chevron-down.svg").as_slice()),
        };
        let scroll = self.handle.clone();
        let click_scroll = scroll.clone();
        let task = self.hover.clone();
        h_flex().absolute().left(px(1.)).right(px(1.)).h(strip).justify_center()
            .when(direction == Direction::Up, |edge| edge.top(px(1.)))
            .when(direction == Direction::Down, |edge| edge.bottom(px(1.)))
            .bg(cx.theme().background).occlude()
            .child(Button::new(format!("{id}-{suffix}")).ghost().xsmall().compact()
                .icon(Icon::default().data(icon)).tooltip(label).accessibility_label(label).w_full().h_full()
                .on_click(cx.listener(move |_, _, _, cx| {
                    let y = click_scroll.offset().y + direction.sign() * (height - strip * 2. - EDGE_HEIGHT).max(EDGE_HEIGHT);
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

    #[test]
    fn a_third_column_uses_remaining_space_before_covering_ancestors() {
        let anchor = Bounds::new(point(px(148.), px(65.)), size(px(44.), px(44.)));
        let mut layout = Cascade::new(anchor, size(px(980.), px(690.)), px(44.));
        let scroll = FlyoutScroll::default();
        let root = layout.push(0, 2, &scroll, true).unwrap();
        let child = layout.push(0, 2, &scroll, true).unwrap();
        let grandchild = layout.push(1, 2, &scroll, true).unwrap();
        assert_eq!(child.bounds.left(), root.bounds.right());
        assert_eq!(grandchild.bounds.left(), child.bounds.right());
        assert_eq!(grandchild.bounds.right(), px(980.));
        assert!(!grandchild.back);
        let fourth = layout.push(1, 2, &scroll, true).unwrap();
        assert!(fourth.back);
    }

    #[test]
    fn keyboard_wraps_skipping_disabled_rows_and_loading_columns() {
        assert_eq!(next_row(None, 0, false, |_| true), None);
        assert_eq!(next_row(None, 3, true, |_| true), Some(2));
        assert_eq!(next_row(Some(2), 3, false, |row| row != 0), Some(1));
        assert_eq!(next_row(Some(1), 3, true, |row| row != 0), Some(2));
    }
}
