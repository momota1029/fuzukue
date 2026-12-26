//! Extend a single editor selection across sheets. Positions are derived
//! from the scroll container, so the sheet where the drag began can go away.
use super::*;

pub(in super::super) struct Selection {
    origin: Point<Pixels>,
    pub(in super::super) unit: Option<(words::Unit, Range<usize>)>,
    pub(super) pointer: Point<Pixels>,
    pub(super) moving: bool,
    frame: Option<Instant>,
}

#[derive(Clone, Copy)]
pub(in super::super) struct Screen {
    pub(super) index: usize,
    pub(super) offset: Pixels,
    x: f32,
    y: f32,
    head: usize,
    anchor: Option<usize>,
}

impl Selection {
    pub(in super::super) fn new(origin: Point<Pixels>) -> Self {
        Self {
            origin,
            unit: None,
            pointer: origin,
            moving: false,
            frame: None,
        }
    }
}

// A little overlap makes it possible to sweep across the gap without
// having to aim at a glyph. Coordinates in the gap stay outside the sheet
// so the closest text edge wins, just as it does in a margin.
fn sheet_at(y: f32, step: f32, count: usize) -> (usize, f32) {
    let page = (((y + GAP / 2.) / step).floor() as usize).min(count - 1);
    (page, (y - page as f32 * step) / (step - GAP))
}

// Logical pixels per second. Slow close to the edge, faster beyond it,
// and capped so a pen dragged out of the window cannot jump many pages.
fn speed(y: f32, height: f32) -> f32 {
    let edge = (height * 0.15).min(40.);
    if edge <= 0. {
        return 0.;
    }
    let pressure = ((y - (height - edge)).max(0.) - (edge - y).max(0.)) / edge;
    pressure.clamp(-1.8, 1.8) * 620.
}

impl Paper {
    /// Page Up/Down use the height of the visible paper, never the hidden
    /// source editor. Preserve a couple of lines of reading context.
    pub(in super::super) fn move_screen(
        &mut self,
        down: bool,
        extend: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(page) = &self.page else { return false };
        let Some(bounds) = self.scroll.bounds_for_item(0) else {
            return false;
        };
        let view = self.scroll.bounds();
        if view.is_empty() || bounds.is_empty() {
            return false;
        }
        let step = (f32::from(bounds.size.height) + GAP) / page.count as f32;
        let height = f32::from(view.size.height);
        let mut offset = self.scroll.offset();
        let old = offset.y;
        // Near the end the scroll bar has less than one slide left.
        // The caret must still advance a full slide, even if two or more
        // already fit in the window and there is no scroll range at all.
        let slide = (page.features.place && step - GAP <= height)
            .then(|| navigation::adjacent(page.index, page.count, down).unwrap_or(page.index));
        let amount = height - (height * 0.12).min(56.);
        offset.y = slide
            .map_or_else(
                || old + px(if down { -amount } else { amount }),
                |index| -px(index as f32 * step),
            )
            .clamp(-self.scroll.max_offset().y, px(0.));
        let input = self.input.read(cx);
        let head = input.cursor();
        let site = self.sites(cx).and_then(|s| caret(s, head, self.clicked));
        let x = self
            .motion
            .aim
            .or_else(|| site.map(|s| navigation::edge(s, head)))
            .unwrap_or(0.);
        let row = site.map(|s| (s.top + s.bottom) * 0.5);
        let top = f32::from(view.top() - bounds.top() - old);
        let (index, y) = if let Some(index) = slide {
            (index, row.unwrap_or(0.))
        } else {
            let y = if old == offset.y {
                if down {
                    top + height
                } else {
                    top
                }
            } else {
                row.map(|y| page.index as f32 * step + y * (step - GAP))
                    .filter(|y| (top..=top + height).contains(y))
                    .unwrap_or(top + height * 0.5)
                    + f32::from(old - offset.y)
            };
            sheet_at(y, step, page.count)
        };
        // A page key deliberately follows the caret, which may not be
        // on the middle sheet. Only the next manual scroll may retarget it.
        self.stack.band = Band::new(page.count, step, top + f32::from(old - offset.y), height);
        let anchor = extend.then(|| {
            if input.is_selection_reversed() {
                input.selected_range().end
            } else {
                input.selected_range().start
            }
        });
        self.cancel_turn(cx);
        self.scroll.set_offset(offset);
        self.stack.pending = None;
        self.stack.jump = None;
        self.stack.reveal = None;
        self.stack.screen = Some(Screen {
            index,
            offset: offset.y,
            x,
            y,
            head,
            anchor,
        });
        self.finish_screen(w, cx);
        cx.notify();
        true
    }

    pub(super) fn finish_screen(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.stack.screen.take() else {
            return;
        };
        let input = self.input.read(cx);
        if input.cursor() != target.head
            || !input.focus_handle(cx).is_focused(w)
            || !self.motion.active
            || self.scroll.offset().y != target.offset
            || w.has_marked_text(cx)
            || self.selecting.is_some()
        {
            return;
        }
        if !self.activate_page(target.index, w, cx) {
            self.stack.screen = Some(target);
            return;
        }
        let Some(sites) = self.sites(cx) else { return };
        let Some(i) = navigation::closest(sites, target.x, target.y) else {
            return;
        };
        let site = &sites[i];
        let byte = if target.x < (site.left + site.right) * 0.5 {
            site.range.start
        } else {
            site.range.end
        };
        self.land((byte, i), target.anchor, target.x, w, cx);
    }

    pub(in super::super) fn selection_bounds(&self, span: &Range<usize>, cx: &App) -> bool {
        let Some((text, sites)) = self.contents(cx) else {
            return false;
        };
        let Some(active) = &self.page else {
            return false;
        };
        let same = self.local.is_none() || text == &*active.source;
        let known = self.stack.selection.get().filter(|_| same);
        let mut first = known.is_some_and(|(start, _)| start == span.start);
        let mut last = known.is_some_and(|(_, end)| end == span.end);
        let mut check = |sites: &[Site]| {
            for s in sites.iter().filter(|s| s.kind != Kind::Embedding) {
                first |= s.range.start == span.start;
                last |= s.range.end == span.end;
                if first && last {
                    return true;
                }
            }
            false
        };
        let valid = check(sites)
            || (same
                && self
                    .stack
                    .pages
                    .values()
                    .any(|p| same_book(p, active) && check(&p.sites)));
        if same && valid {
            self.stack.selection.set(Some((span.start, span.end)));
        }
        valid
    }

    // The paper is the scroll handle's sole child after the first build.
    // Its layout bounds do not include the current scroll offset.
    fn pointer_target(&self, pointer: Point<Pixels>) -> Option<(usize, f32, f32)> {
        let count = self.page.as_ref()?.count;
        let bounds = self.scroll.bounds_for_item(0)?;
        let step = (f32::from(bounds.size.height) + GAP) / count as f32;
        if bounds.is_empty() || count == 0 || step <= GAP {
            return None;
        }
        let content = pointer - self.scroll.offset();
        let x = (content.x - bounds.left()) / bounds.size.width;
        let (i, y) = sheet_at(f32::from(content.y - bounds.top()), step, count);
        Some((i, x, y))
    }

    pub(super) fn extend_selection(
        &mut self,
        pos: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = self.scroll.bounds();
        let pointer = gpui_kit::point(pos.x, pos.y.max(view.top()).min(view.bottom()));
        let Some((index, x, y)) = self.pointer_target(pointer) else {
            return;
        };
        // Scrolling must not transfer ownership of an in-progress drag.
        // Only an explicit hit on a sheet of this exact revision may do so.
        let gesture = self.selecting.take();
        let ready = self.activate_page(index, w, cx);
        self.selecting = gesture;
        if ready {
            self.stack.screen = None;
            self.click((x, y), true, false, w, cx);
        } else if self.page.as_ref().is_some_and(|page| {
            self.composed_text
                .matches(self.input.read(cx).text(), &page.source)
        }) {
            // The pointer may be released before the destination map
            // arrives. The same focus, selection and scroll checks used by
            // Page Up/Down prevent a late response from moving a new caret.
            let input = self.input.read(cx);
            let anchor = if input.is_selection_reversed() {
                input.selected_range().end
            } else {
                input.selected_range().start
            };
            self.stack.screen = Some(Screen {
                index,
                x,
                y,
                head: input.cursor(),
                anchor: Some(anchor),
                offset: self.scroll.offset().y,
            });
        }
    }

    pub(in super::super) fn track_selection(
        &mut self,
        pos: Point<Pixels>,
        held: bool,
        up: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.selecting.as_mut() else {
            return;
        };
        if !held || w.has_marked_text(cx) || !self.input.read(cx).focus_handle(cx).is_focused(w) {
            self.selecting = None;
            return;
        }
        drag.pointer = pos;
        drag.moving |=
            (pos.x - drag.origin.x).abs() >= px(2.) || (pos.y - drag.origin.y).abs() >= px(2.);
        if drag.moving {
            self.extend_selection(pos, w, cx);
            if !up {
                self.scroll_selection(w, cx);
            }
        }
        if up {
            self.selecting = None;
            self.follow_spelling(cx);
            cx.notify();
        }
    }

    fn scroll_selection(&mut self, w: &Window, cx: &Context<Self>) {
        let Some(drag) = self.selecting.as_mut().filter(|d| d.frame.is_none()) else {
            return;
        };
        let view = self.scroll.bounds();
        let y = f32::from(drag.pointer.y - view.top());
        let rate = speed(y, view.size.height.into());
        if rate == 0. {
            return;
        }
        let time = Instant::now();
        drag.frame = Some(time);
        let owner = cx.weak_entity();
        w.on_next_frame(move |w, cx| {
            let _ = owner.update(cx, |paper, cx| {
                let Some(drag) = paper.selecting.as_mut().filter(|d| d.frame == Some(time)) else {
                    return;
                };
                drag.frame = None;
                if w.has_marked_text(cx) || !paper.input.read(cx).focus_handle(cx).is_focused(w) {
                    paper.selecting = None;
                    return;
                }
                let pos = drag.pointer;
                let bounds = paper.scroll.bounds();
                let rate = speed((pos.y - bounds.top()).into(), bounds.size.height.into());
                let mut offset = paper.scroll.offset();
                let next = (offset.y - px(rate * time.elapsed().as_secs_f32().min(0.08)))
                    .clamp(-paper.scroll.max_offset().y, px(0.));
                if next == offset.y {
                    return;
                }
                offset.y = next;
                paper.scroll.set_offset(offset);
                paper.extend_selection(pos, w, cx);
                paper.scroll_selection(w, cx);
                cx.notify();
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossing_the_gap_clamps_to_the_near_sheet_edge() {
        assert_eq!(sheet_at(-4., 1016., 3), (0, -0.004));
        assert_eq!(sheet_at(1006., 1016., 3), (0, 1.006));
        assert_eq!(sheet_at(1010., 1016., 3), (1, -0.006));
        assert_eq!(sheet_at(1516., 1016., 3), (1, 0.5));
        assert_eq!(sheet_at(3040., 1016., 3), (2, 1.008));
    }

    #[test]
    fn edge_scrolling_is_symmetric_and_stops_in_the_middle() {
        assert_eq!(speed(55., 630.), 0.);
        assert_eq!(speed(606., 630.), -speed(24., 630.));
        assert!(speed(620., 630.) > speed(606., 630.));
        assert_eq!(speed(900., 630.), speed(7000., 630.));
        assert_eq!(speed(0., 0.), 0.);
    }
}
