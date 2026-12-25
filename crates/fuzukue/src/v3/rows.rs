//! Lay out only the rows near the viewport of a scrolling column.
//!
//! Row heights are remembered from the last time each row was laid out and
//! estimated before that. The real heights of a frame are known before its
//! scroll container is placed, so the row being read stays where it was when
//! an estimate above it turns out wrong or the width changes.
use gpui_kit::{
    base::TextSelection, canvas, div, prelude::*, px, AnyElement, App, Bounds, Element, ElementId,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, ScrollHandle, Window,
};
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};

// After a plain press, Shift+click may extend from there. Do not keep an
// unlimited history laid out for a press that was only a click.
const PRESSED_ROWS: usize = 24;

#[derive(Default)]
struct State {
    scroll: ScrollHandle,
    heights: HashMap<String, Pixels>,
    /// Rows a text selection may span. Text that is not laid out leaves the
    /// selection, so these stay until it is cleared.
    kept: Option<Range<usize>>,
    pressed: bool,
}

pub(super) struct Rows {
    state: Rc<RefCell<State>>,
    pub scroll: ScrollHandle,
    pub range: Range<usize>,
    before: Pixels,
    after: Pixels,
    anchor: usize,
    inside: Pixels,
    follow: bool,
    view: Pixels,
    ids: Vec<String>,
    laid_out: Rc<RefCell<Vec<LayoutId>>>,
}

/// First row on screen, how far into it the viewport starts and the rows to
/// lay out, including half a screen on either side.
fn visible(heights: &[Pixels], top: Pixels, view: Pixels) -> (usize, Pixels, Range<usize>) {
    let spare = (view * 0.5).max(px(300.));
    let (mut anchor, mut inside) = (0, top);
    let mut range = heights.len()..heights.len();
    let mut y = px(0.);
    for (i, height) in heights.iter().enumerate() {
        if y <= top {
            (anchor, inside) = (i, top - y);
        }
        if y + *height > top - spare {
            range.start = range.start.min(i);
        }
        if y >= top + view + spare {
            range.end = i;
            break;
        }
        y += *height;
    }
    (anchor, inside, range)
}

impl Rows {
    /// `tail` keeps the end in view while the reader is already there.
    /// `estimate` is called once for each row that was never laid out.
    pub fn new<'a>(
        key: &str,
        ids: impl Iterator<Item = &'a str>,
        estimate: impl Fn(usize, Pixels) -> Pixels,
        tail: Option<bool>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let shared = window
            .use_keyed_state(format!("v3-rows-{key}"), cx, |_, _| {
                Rc::new(RefCell::new(State::default()))
            })
            .read(cx)
            .clone();
        let selected = TextSelection::snapshot(window, cx).is_some();
        let touched = TextSelection::touch_selection(window, cx).is_some();
        let mut state = shared.borrow_mut();
        let scroll = state.scroll.clone();
        let size = scroll.bounds().size;
        let (width, view) = if size.height > px(0.) {
            (size.width, size.height)
        } else {
            (window.viewport_size().width, window.viewport_size().height)
        };
        let ids: Vec<_> = ids.collect();
        let heights: Vec<_> = ids
            .iter()
            .enumerate()
            .map(|(i, id)| match state.heights.get(*id) {
                Some(height) => *height,
                None => {
                    let height = estimate(i, width);
                    state.heights.insert((*id).to_owned(), height);
                    height
                }
            })
            .collect();
        let total = heights.iter().fold(px(0.), |sum, h| sum + *h);
        // Before layout these offsets describe the previous frame. Follow the
        // tail on first open, when asked to or if we were already reading it.
        let follow =
            tail.is_some_and(|jump| jump || scroll.max_offset().y + scroll.offset().y <= px(1.));
        let end = (total - view).max(px(0.));
        let top = if follow {
            end
        } else {
            (-scroll.offset().y).clamp(px(0.), end)
        };
        let (anchor, inside, mut range) = visible(&heights, top, view);
        if touched {
            range = 0..ids.len();
        } else if selected || state.pressed {
            let mut kept = match &state.kept {
                Some(old) => old.start.min(range.start)..old.end.max(range.end),
                None => range.clone(),
            };
            kept.end = kept.end.min(ids.len());
            if selected || kept.len() <= PRESSED_ROWS.max(range.len()) {
                range = kept.clone();
                state.kept = Some(kept);
            } else {
                state.pressed = false;
                state.kept = None;
            }
        } else {
            state.kept = None;
        }
        if follow {
            scroll.scroll_to_bottom();
        }
        let sum = |part: &[Pixels]| part.iter().fold(px(0.), |sum, h| sum + *h);
        drop(state);
        Self {
            scroll,
            before: sum(&heights[..range.start]),
            after: sum(&heights[range.end..]),
            ids: ids[range.clone()].iter().map(|s| (*s).to_owned()).collect(),
            state: shared,
            range,
            anchor,
            inside,
            follow,
            view,
            laid_out: Rc::default(),
        }
    }

    pub fn row(&self, element: impl IntoElement) -> AnyElement {
        Measured {
            element: element.into_any_element(),
            laid_out: self.laid_out.clone(),
        }
        .into_any_element()
    }

    /// Fill the scrolling column with these rows, made by [`Self::row`] in
    /// the order of `range`, and the height of those left out.
    pub fn fill<E: ParentElement + InteractiveElement>(
        &self,
        column: E,
        rows: Vec<AnyElement>,
    ) -> E {
        let state = self.state.clone();
        column
            .capture_any_mouse_down(move |event, _, _| {
                if !event.modifiers.shift {
                    let mut state = state.borrow_mut();
                    state.pressed = true;
                    state.kept = None;
                }
            })
            .child(div().flex_none().h(self.before))
            .children(rows)
            .child(div().flex_none().h(self.after))
    }

    /// Place this before the scrolling column in the same parent. It reads
    /// the heights of the frame and corrects the offset the column will use.
    pub fn settle(self) -> impl IntoElement {
        canvas(
            move |_, window, cx| self.update(window, cx),
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
    }

    fn update(self, window: &mut Window, _: &mut App) {
        let layouts = std::mem::take(&mut *self.laid_out.borrow_mut());
        let mut state = self.state.borrow_mut();
        let mut y = self.before;
        let mut offset = None;
        for (i, (id, layout)) in self.ids.into_iter().zip(layouts).enumerate() {
            let height = window.layout_bounds(layout).size.height;
            if self.range.start + i == self.anchor {
                offset = Some(y + self.inside.min(height));
            }
            y += height;
            state.heights.insert(id, height);
        }
        let end = (y + self.after - self.view).max(px(0.));
        let mut top = end;
        if !self.follow {
            let mut old = self.scroll.offset();
            top = offset.unwrap_or(-old.y).min(end);
            if (old.y + top).abs() > px(0.5) {
                old.y = -top;
                self.scroll.set_offset(old);
            }
        }
        // Estimates that were too tall can leave part of the screen without
        // rows. The heights just recorded select the missing ones.
        if self.range.start > 0 && self.before > top || self.after > px(0.) && y < top + self.view {
            window.request_animation_frame();
        }
    }
}

struct Measured {
    element: AnyElement,
    laid_out: Rc<RefCell<Vec<LayoutId>>>,
}

impl IntoElement for Measured {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Measured {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let id = self.element.request_layout(window, cx);
        self.laid_out.borrow_mut().push(id);
        (id, ())
    }
    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.element.prepaint(window, cx);
    }
    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.element.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rows_near_the_viewport_are_laid_out() {
        let heights = vec![px(200.); 50];
        assert_eq!(visible(&heights, px(0.), px(800.)).2, 0..6);
        let (anchor, inside, range) = visible(&heights, px(4_050.), px(800.));
        assert_eq!((anchor, inside), (20, px(50.)));
        assert_eq!(range, 18..27);
        assert_eq!(visible(&heights, px(9_200.), px(800.)).2, 44..50);
        assert_eq!(visible(&[], px(0.), px(800.)).2, 0..0);
        // A single reply taller than the screen is always present.
        assert_eq!(visible(&[px(5_000.)], px(2_000.), px(800.)).2, 0..1);
    }
}
