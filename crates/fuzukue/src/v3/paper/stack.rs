//! One column and one real scroll offset. Only construct the few sheets
//! intersecting the viewport and a small margin on each side.
use super::*;
use fuzukue_v3::PreviewSite;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const GAP: f32 = 16.;
const PREFETCH: usize = 2;
const MAX_VISIBLE: usize = 24;
const NEIGHBOUR_WIDTH: u32 = 1152;

#[derive(Clone, Copy)]
struct Reveal {
    site: PreviewSite,
    explicit: bool,
    shown: Option<Instant>,
}

impl Reveal {
    // In-page coordinates are fractions. Keep a visible line in place
    // during autosave. An explicit navigation centers it on taller sheets.
    fn scroll(self, step: f32, top: f32, height: f32) -> Option<f32> {
        let page = step * self.site.page as f32;
        let first = page + self.site.top * (step - GAP);
        let last = page + self.site.bottom * (step - GAP);
        if !self.explicit && first >= top + 12. && last <= top + height - 32. {
            return None;
        }
        Some(
            (0.5 * (first + last - height))
                .max(page - 0.5 * height.min(step) + 1.)
                .max(0.),
        )
    }

    fn marker(self) -> Div {
        let site = self.site;
        let height = (site.bottom - site.top).clamp(0.006, 0.08);
        div()
            .absolute()
            .left_0()
            .w_full()
            .top(relative(site.top))
            .h(relative(height))
            .bg(gpui_kit::rgba(0x26b89820))
            .child(
                div()
                    .absolute()
                    .left(relative(site.left))
                    .h_full()
                    .min_w(px(3.))
                    .w(relative(site.right - site.left))
                    .bg(gpui_kit::rgba(0x099d7827))
                    .child(
                        div()
                            .absolute()
                            .top(relative(1.))
                            .left_0()
                            .w_full()
                            .h(px(1.))
                            .bg(rgb(0x126759)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .h_full()
                    .w(px(4.))
                    .bg(rgb(0x128365)),
            )
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Band {
    start: usize,
    end: usize,
    focus: usize,
}

impl Band {
    fn new(count: usize, step: f32, top: f32, height: f32) -> Self {
        if count == 0 || step <= 0. {
            return Self::default();
        }
        let y = top.max(0.);
        let first = ((y / step).floor() as usize).min(count - 1);
        let end = (((y + height.max(1.)) / step).ceil() as usize)
            .clamp(first + 1, count)
            .min(first + MAX_VISIBLE);
        let anchor = height.min(step).max(0.) / 2.;
        let focus = (((y + anchor) / step).floor() as usize).clamp(first, end - 1);
        Self {
            start: first,
            end,
            focus,
        }
    }
    fn visible(self, count: usize) -> Range<usize> {
        self.start.saturating_sub(PREFETCH)..self.end.saturating_add(PREFETCH).min(count)
    }
    fn ordered(self, count: usize) -> Vec<usize> {
        let mut list = self.visible(count).collect::<Vec<_>>();
        list.sort_by_key(|&n| {
            (
                !(self.start..self.end).contains(&n),
                n.abs_diff(self.focus),
                n < self.focus,
            )
        });
        list
    }
}

#[derive(Default)]
pub(super) struct Stack {
    pages: BTreeMap<usize, Page>,
    band: Band,
    step: f32,
    jump: Option<usize>,
    reveal: Option<Reveal>,
    // Only a viewport change can request focus. Background work finishing
    // must not steal it from a page the writer just clicked or edited.
    pending: Option<usize>,
    failed: BTreeMap<usize, Instant>,
}

impl Stack {
    pub(super) fn clear(&mut self, cx: &mut App) {
        for (_, page) in std::mem::take(&mut self.pages) {
            cx.drop_image(page.image, None);
        }
        *self = Self::default();
    }
    pub(super) fn updated(&mut self, page: &Page, old: Option<&Page>, cx: &mut App) {
        self.reveal = None;
        if old.is_none_or(|p| p.index != page.index) {
            self.jump = Some(page.index);
            self.pending = None;
        }
        self.failed.clear();
        // Retain old rasters as placeholders while replacing their maps.
        // A stale map must never be an edit target.
        self.pages.retain(|&i, p| {
            let keep = i != page.index
                && i < page.count
                && p.width_pt == page.width_pt
                && p.height_pt == page.height_pt;
            if !keep {
                cx.drop_image(p.image.clone(), None);
            }
            keep
        });
    }
    fn trim(&mut self, cx: &mut App) {
        let keep = self.band.start.saturating_sub(PREFETCH + 1)
            ..self.band.end.saturating_add(PREFETCH + 1);
        self.failed.retain(|i, _| keep.contains(i));
        self.pages.retain(|i, p| {
            if keep.contains(i) {
                true
            } else {
                cx.drop_image(p.image.clone(), None);
                false
            }
        });
    }
}

fn same_book(a: &Page, b: &Page) -> bool {
    a.features.revision == b.features.revision
        && a.count == b.count
        && a.width_pt == b.width_pt
        && a.height_pt == b.height_pt
        && Arc::ptr_eq(&a.source, &b.source)
}

fn crisp(p: &Page, width: u32) -> bool {
    let (w, h, _) = super::super::canvas::raster_size(p.width_pt, p.height_pt, Some(width));
    let size = p.image.size(0);
    size.width.0 as u32 == w && size.height.0 as u32 == h
}

impl Paper {
    fn activate_page(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(active) = &self.page else {
            return false;
        };
        if active.index == index {
            self.stack.pending = None;
            return true;
        }
        if self.composing()
            || self.drag.is_some()
            || self.selecting.is_some()
            || !self
                .stack
                .pages
                .get(&index)
                .is_some_and(|p| same_book(active, p))
            || !self
                .composed_text
                .matches(self.input.read(cx).text(), &active.source)
        {
            return false;
        }
        let old = self.page.take().unwrap();
        self.stack.pending = None;
        let page = self.stack.pages.remove(&index).unwrap();
        self.stack.pages.insert(old.index, old);
        self.install(page, w, cx);
        self.start_marker(index, cx);
        self.stack.trim(cx);
        cx.emit(Action::Visible(index));
        true
    }

    pub fn jump(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.stack.reveal = None;
        self.stack.pending = None;
        self.stack.jump = Some(index);
        cx.notify();
        if self.activate_page(index, w, cx) {
            return true;
        }
        // A distant page is a cache miss, not a document change. Allow
        // the same viewport worker to fetch it from the accepted book.
        if !self.composing()
            && self.drag.is_none()
            && self.selecting.is_none()
            && self.formula.is_none()
            && self.motion.turn.is_none()
            && self.page.as_ref().is_some_and(|active| {
                index < active.count
                    && self
                        .composed_text
                        .matches(self.input.read(cx).text(), &active.source)
            })
        {
            self.stack.pending = Some(index);
            self.stack.failed.remove(&index);
            return true;
        }
        false
    }

    pub fn reveal(
        &mut self,
        mut site: PreviewSite,
        explicit: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(page) = &self.page else { return false };
        if !site.valid(page.count) || page.width_pt <= 0. || page.height_pt <= 0. {
            return false;
        }
        site.left = (site.left / page.width_pt).clamp(0., 1.);
        site.right = (site.right / page.width_pt).clamp(site.left, 1.);
        site.top = (site.top / page.height_pt).clamp(0., 1.);
        site.bottom = (site.bottom / page.height_pt).clamp(site.top, 1.);
        if !self.jump(site.page, w, cx) {
            self.stack.jump = None;
            return false;
        }
        self.stack.reveal = Some(Reveal {
            site,
            explicit,
            shown: None,
        });
        if self.page.as_ref().is_some_and(|p| p.index == site.page) {
            self.start_marker(site.page, cx);
        }
        true
    }

    fn start_marker(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(mark) = self
            .stack
            .reveal
            .as_mut()
            .filter(|m| m.site.page == index && m.shown.is_none())
        else {
            return;
        };
        let start = Instant::now();
        mark.shown = Some(start);
        cx.spawn(async move |paper, cx| {
            smol::Timer::after(Duration::from_millis(2100)).await;
            let _ = paper.update(cx, |p, cx| {
                if p.stack.reveal.is_some_and(|m| m.shown == Some(start)) {
                    p.stack.reveal = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Return an (accepted revision, page, width, resize-only) job.
    pub fn page_job(&self) -> Option<(u64, usize, u32, bool)> {
        let active = self.page.as_ref()?;
        let width = self.resize_target()?;
        let revision = active.features.revision;
        let ready = |i| {
            !self
                .stack
                .failed
                .get(&i)
                .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
        };
        if let Some(i) = self
            .stack
            .pending
            .filter(|&i| i < active.count && i != active.index && ready(i))
        {
            if !self
                .stack
                .pages
                .get(&i)
                .is_some_and(|p| same_book(active, p))
            {
                return Some((revision, i, width, false));
            }
        }
        if !crisp(active, width) && ready(active.index) {
            return Some((revision, active.index, width, true));
        }
        if active.count <= 1 || self.stack.step <= 0. {
            return None;
        }
        let target = width.min(NEIGHBOUR_WIDTH);
        for i in self.stack.band.ordered(active.count) {
            if i == active.index || !ready(i) {
                continue;
            }
            let cached = self.stack.pages.get(&i);
            if cached.is_some_and(|p| same_book(active, p) && (crisp(p, target) || crisp(p, width)))
            {
                continue;
            }
            return Some((
                revision,
                i,
                if i == self.stack.band.focus {
                    width
                } else {
                    target
                },
                false,
            ));
        }
        None
    }

    pub fn page_failed(&mut self, index: usize) {
        self.stack.failed.insert(index, Instant::now());
    }

    pub fn remember(&mut self, page: Page, w: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = &self.page else { return };
        if !same_book(active, &page) {
            return;
        }
        let i = page.index;
        if i == active.index {
            self.replace_image(page.image, w, cx);
            return;
        }
        if let Some(previous) = self.stack.pages.insert(i, page) {
            cx.drop_image(previous.image, Some(w));
        }
        if self.stack.pending == Some(i) && self.formula.is_none() && self.motion.turn.is_none() {
            self.activate_page(i, w, cx);
        }
        self.stack.trim(cx);
        cx.notify();
    }

    fn observed(&mut self, band: Band, step: f32, w: &mut Window, cx: &mut Context<Self>) {
        let focus_changed = self.stack.band.focus != band.focus;
        self.stack.band = band;
        self.stack.step = step;
        self.stack.trim(cx);
        if focus_changed {
            self.stack.pending = None;
            if self.formula.is_none()
                && self.motion.turn.is_none()
                && !self.activate_page(band.focus, w, cx)
            {
                self.stack.pending = Some(band.focus);
            }
        }
        cx.notify();
    }

    fn neighbour(&self, i: usize, cx: &Context<Self>) -> impl IntoElement {
        let mut tile = div().relative().size_full().bg(rgb(0xffffff)).shadow_sm();
        if let Some(p) = self.stack.pages.get(&i) {
            tile = tile.child(
                img(p.image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            );
            if self
                .page
                .as_ref()
                .is_some_and(|active| same_book(p, active))
            {
                let area = Area::default();
                let mouse = area.clone();
                let generation = self.generation;
                tile = tile
                    .cursor_text()
                    .on_prepaint(move |b, _, _| area.set(Some(b)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                            let Some(bounds) = mouse.get() else { return };
                            if generation != this.generation || w.has_marked_text(cx) {
                                return;
                            }
                            if this.activate_page(i, w, cx) {
                                w.prevent_default();
                                this.press(e, bounds, w, cx);
                            }
                        }),
                    );
            }
        } else {
            tile = tile.child(
                div()
                    .absolute()
                    .top_3()
                    .right_4()
                    .text_sm()
                    .text_color(rgb(0x8a9490))
                    .child((i + 1).to_string()),
            );
        }
        tile
    }
}

impl Render for Paper {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mark = self.stack.reveal;
        let Some(page) = self.page.as_ref().filter(|p| p.count > 1) else {
            if let Some(mark) = mark {
                let jump = self.stack.jump.take().is_some();
                let handle = self.scroll.clone();
                let sheet = self.sheet(cx).child(mark.marker());
                return div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .child(sheet)
                    .on_prepaint(move |bounds, w, cx| {
                        if !jump {
                            return;
                        }
                        let view = handle.bounds();
                        let top = f32::from(view.top() - bounds.top());
                        if let Some(y) = mark.scroll(
                            f32::from(bounds.size.height) + GAP,
                            top,
                            f32::from(view.size.height),
                        ) {
                            let scroll = handle.clone();
                            w.defer(cx, move |w, _| {
                                let mut offset = scroll.offset();
                                offset.y = -px(y).min(scroll.max_offset().y);
                                scroll.set_offset(offset);
                                w.refresh();
                            });
                        }
                    })
                    .into_any_element();
            }
            return self.sheet(cx).into_any_element();
        };
        let count = page.count;
        let aspect = page.height_pt / page.width_pt;
        let active = page.index;
        let step = if self.stack.step > 0. {
            self.stack.step
        } else {
            self.width_px()
                .map_or(640., |n| n as f32 / w.scale_factor())
                * aspect
                + GAP
        };
        let old = self.stack.band;
        let band = if old.end == 0 {
            Band::new(count, step, step * active as f32, 1.)
        } else {
            old
        };
        let handle = self.scroll.clone();
        let measured = self.measured.clone();
        let owner = cx.weak_entity();
        let jump = self.stack.jump.take().filter(|i| *i < count);
        let generation = self.generation;
        let mut stack = div()
            .w_full()
            .relative()
            .flex_none()
            .h(px(step * count as f32 - GAP))
            .on_prepaint(move |bounds, w, cx| {
                let width = w.pixel_snap(bounds.right()) - w.pixel_snap(bounds.left());
                let physical = (f32::from(width) * w.scale_factor()).round() as u32;
                if physical > 0 && measured.get().map(|(w, _)| w) != Some(physical) {
                    measured.set(Some((physical, Instant::now())));
                }
                let new_step = (f32::from(bounds.size.width) * aspect + GAP).max(GAP + 1.);
                let viewport = handle.bounds();
                let top = f32::from(viewport.top() - bounds.top());
                // Page coordinates exclude the preview pane's outer padding.
                // The scroll handle includes it. Otherwise a heading near
                // the top of a short sheet may activate the preceding one.
                let inset = -f32::from(handle.offset().y) - top;
                let resize = (new_step - step).abs() > 0.1;
                let y = jump
                    .and_then(|i| match mark {
                        Some(m) if m.site.page == i => {
                            m.scroll(new_step, top, f32::from(viewport.size.height))
                        }
                        _ => Some(i as f32 * new_step),
                    })
                    .or_else(|| resize.then(|| -f32::from(handle.offset().y) * new_step / step));
                let seen = Band::new(
                    count,
                    new_step,
                    y.unwrap_or(top),
                    f32::from(viewport.size.height),
                );
                if seen != old || resize || jump.is_some() {
                    let owner = owner.clone();
                    let scroll = handle.clone();
                    w.defer(cx, move |w, cx| {
                        let _ = owner.update(cx, |this, cx| {
                            if this.generation != generation {
                                return;
                            }
                            if let Some(y) = y {
                                let mut pos = scroll.offset();
                                let pad = if jump.is_some() && mark.is_some() {
                                    inset
                                } else {
                                    0.
                                };
                                pos.y = -px((y + pad).max(0.));
                                scroll.set_offset(pos);
                            }
                            this.observed(seen, new_step, w, cx);
                        });
                    });
                }
            });
        for i in band.visible(count) {
            let sheet = div()
                .absolute()
                .left_0()
                .top(px(i as f32 * step))
                .w_full()
                .h(px(step - GAP));
            stack = stack.child(if i == active {
                sheet
                    .child(self.sheet(cx))
                    .children(mark.filter(|m| m.site.page == i).map(Reveal::marker))
            } else {
                sheet.child(self.neighbour(i, cx))
            });
        }
        stack.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_distant_line_is_centered_once_and_does_not_pull_on_autosave() {
        let mut reveal = Reveal {
            site: PreviewSite {
                page: 312,
                left: 0.3,
                right: 0.4,
                top: 0.8,
                bottom: 0.82,
            },
            explicit: true,
            shown: None,
        };
        let y = reveal.scroll(1016., 0., 500.).unwrap();
        assert_eq!(y, 312. * 1016. + 560.);
        assert_eq!(Band::new(428, 1016., y, 500.).focus, 312);
        reveal.explicit = false;
        assert_eq!(reveal.scroll(1016., y - 50., 500.), None);
        assert_eq!(reveal.scroll(1016., 0., 500.), Some(y));
    }
    #[test]
    fn page_boundary_has_both_pages_and_a_small_working_set() {
        let first = Band::new(428, 1000., 0., 730.);
        assert_eq!(first.ordered(428), vec![0, 1, 2]);
        let edge = Band::new(428, 1000., 633., 730.);
        assert_eq!(edge.focus, 0);
        assert_eq!(edge.start..edge.end, 0..2);
        let after = Band::new(428, 1000., 637., 730.);
        assert_eq!(after.focus, 1);
        assert_eq!(edge.visible(428), after.visible(428));
        let final_band = Band::new(428, 1000., 427270., 730.);
        assert_eq!(final_band.focus, 427);
        assert_eq!(final_band.visible(428), 425..428);
        let slides = Band::new(1200, 255., 127500., 790.);
        assert_eq!(slides.start..slides.end, 500..504);
        assert_eq!(
            slides.ordered(1200),
            vec![500, 501, 502, 503, 499, 498, 504, 505]
        );
    }
}
