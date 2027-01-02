//! One column and one real scroll offset. Only construct the few sheets
//! intersecting the viewport and a small margin on each side.
use super::*;
use fuzukue_v3::PreviewSite;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[path = "chooser.rs"]
mod chooser;
#[path = "selection.rs"]
mod selection;
use super::super::relations::Action as ReferenceAction;
pub(super) use selection::Selection;

const GAP: f32 = 16.;
const PREFETCH: usize = 2;
const MAX_VISIBLE: usize = 24;
const NEIGHBOUR_WIDTH: u32 = 1152;

#[derive(Clone, Copy)]
struct Reveal {
    // A return should preserve the vertical context, even after a resize.
    position: Option<(f32, f32)>,
    site: PreviewSite,
    explicit: bool,
    shown: Option<Instant>,
}

impl Reveal {
    // In-page coordinates are fractions. Keep a visible line in place
    // during autosave. Leave space for the statement below a link destination.
    fn scroll(self, step: f32, top: f32, height: f32) -> Option<f32> {
        if let Some((old_top, old_step)) = self.position {
            return Some((old_top * step / old_step).max(0.));
        }
        let page = step * self.site.page as f32;
        let first = page + self.site.top * (step - GAP);
        let last = page + self.site.bottom * (step - GAP);
        if !self.explicit && first >= top + 12. && last <= top + height - 32. {
            return None;
        }
        Some(
            (0.5 * (first + last) - height * 0.26)
                .min(page + step - height * 0.51)
                .max(page - 0.5 * height.min(step) + 1.)
                .max(0.),
        )
    }

    fn marker(self, tone: Tone) -> Div {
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
                            .bg(tone.color(0x126759, 0x79d7bc)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .h_full()
                    .w(px(4.))
                    .bg(tone.color(0x128365, 0x79d7bc)),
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

// The selection belongs to the end we are returning to. Swap it on each
// traversal so a later selection at the destination also survives Forward.
// Entries are only usable with the same text and printed map.
#[derive(Clone)]
struct LinkStep {
    position: Option<(f32, f32)>,
    citation: bool,
    overview: crate::waypoints::OverviewState,
    sites: (PreviewSite, PreviewSite),
    selection: (std::ops::Range<usize>, bool),
}
/// An explicit handoff is a boundary between two local paths. Only the
/// navigation data travels with it, never rasters, buffers or undo state.
#[derive(Clone, Default)]
pub(crate) struct Trail {
    history: std::collections::VecDeque<LinkStep>,
    forward: Vec<LinkStep>,
    last: Option<(PreviewSite, PreviewSite)>,
}
#[derive(Default)]
pub(super) struct Stack {
    overview: crate::waypoints::OverviewState,
    restored: bool,
    pages: BTreeMap<usize, Page>,
    band: Band,
    thumbnails: std::cell::RefCell<std::collections::VecDeque<usize>>,
    step: f32,
    previous_scroll: Option<Pixels>,
    jump: Option<usize>,
    reveal: Option<Reveal>,
    history: std::collections::VecDeque<LinkStep>,
    forward: Vec<LinkStep>,
    last_route: Option<(PreviewSite, PreviewSite)>,
    // Only a viewport change can request focus. Background work finishing
    // must not steal it from a page the writer just clicked or edited.
    pending: Option<usize>,
    pub(super) visit: Option<usize>,
    pub(super) screen: Option<selection::Screen>,
    // Validated literal edges survive eviction of the anchor's raster,
    // only for as long as this exact typesetting remains current.
    selection: Cell<Option<(usize, usize)>>,
    failed: BTreeMap<usize, Instant>,
}

impl Stack {
    pub(super) fn clear(&mut self, cx: &mut App) {
        for (_, page) in std::mem::take(&mut self.pages) {
            cx.drop_image(page.raster.image, None);
        }
        *self = Self::default();
    }
    pub(super) fn updated(&mut self, page: &Page, old: Option<&Page>, cx: &mut App) {
        self.screen = None;
        self.selection.set(None);
        self.reveal = None;
        if !old.is_some_and(|p| same_book(page, p)) {
            self.last_route = None;
            self.history.clear();
            self.forward.clear();
        }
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
                cx.drop_image(p.raster.image.clone(), None);
            }
            keep
        });
    }
    fn trim(&mut self, cx: &mut App) {
        let keep = self.band.start.saturating_sub(PREFETCH + 1)
            ..self.band.end.saturating_add(PREFETCH + 1);
        let recent = self.thumbnails.get_mut();
        self.failed
            .retain(|i, _| keep.contains(i) || recent.contains(i));
        self.pages.retain(|i, p| {
            if keep.contains(i) || recent.contains(i) {
                true
            } else {
                cx.drop_image(p.raster.image.clone(), None);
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
    let size = p.raster.image.size(0);
    size.width.0 as u32 == w && size.height.0 as u32 == h
}

impl Paper {
    fn matches_page_source(&self, page: &Page, cx: &App) -> bool {
        let Self {
            local: projection, ..
        } = self;
        projection.is_none()
            && self
                .composed_text
                .matches(self.input.read(cx).text(), &page.source)
    }

    // Never follow rectangles from the previous composition, including
    // while a local edit, an IME candidate or a drawing is projected.
    pub(super) fn links_ready(&self, cx: &App) -> bool {
        self.motion.turn.is_none()
            && !self.composing()
            && self.drag.is_none()
            && self.selecting.is_none()
            && self
                .page
                .as_ref()
                .is_some_and(|p| self.matches_page_source(p, cx))
    }

    fn link_selection(&self, cx: &App) -> (std::ops::Range<usize>, bool) {
        let input = self.input.read(cx);
        (input.selected_range(), input.is_selection_reversed())
    }
    fn select_link(&mut self, selection: (std::ops::Range<usize>, bool), cx: &mut Context<Self>) {
        if self.link_selection(cx) != selection {
            self.input.update(cx, |input, cx| {
                input.set_selected_range_with_direction(selection.0, selection.1, cx)
            });
        }
    }
    pub fn position(&self) -> Option<(f32, f32)> {
        let b = self.last_bounds.get()?;
        let p = self.page.as_ref()?;
        let height = f32::from(b.size.height);
        let step = height + GAP;
        let top = f32::from(self.scroll.bounds().top() - b.top()) + p.index as f32 * step;
        (height > 0. && self.scroll.bounds().size.height > px(0.)).then_some((top, step))
    }
    pub fn restore_site(
        &mut self,
        site: PreviewSite,
        position: Option<(f32, f32)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.reveal(site, true, w, cx) {
            if let Some(m) = &mut self.stack.reveal {
                m.position = position;
            }
        }
    }
    pub(crate) fn trail(&self, with_future: bool) -> Trail {
        Trail {
            history: self.stack.history.clone(),
            forward: if with_future {
                self.stack.forward.clone()
            } else {
                Vec::new()
            },
            last: self.stack.last_route,
        }
    }
    pub(crate) fn restore_trail(&mut self, t: Trail) {
        self.stack.history = t.history;
        self.stack.forward = t.forward;
        self.stack.last_route = t.last;
        self.stack.restored = false;
    }
    pub fn return_path(&self) -> impl Iterator<Item = (PreviewSite, PreviewSite, bool)> + '_ {
        self.stack
            .history
            .iter()
            .rev()
            .map(|s| (s.sites.0, s.sites.1, s.citation))
    }
    fn remember_link(
        &mut self,
        site: PreviewSite,
        target: PreviewSite,
        position: Option<(f32, f32)>,
        citation: bool,
        cx: &App,
    ) {
        self.stack.last_route = Some((site, target));
        if site == target
            || self
                .stack
                .history
                .back()
                .is_some_and(|step| step.sites == (site, target) && step.citation == citation)
        {
            return;
        }
        self.stack.forward.clear();
        if self.stack.history.len() >= 64 {
            self.stack.history.pop_front();
        }
        self.stack.history.push_back(LinkStep {
            position,
            citation,
            overview: self.stack.overview.clone(),
            sites: (site, target),
            selection: self.link_selection(cx),
        });
    }

    pub fn edition(&self) -> Option<u64> {
        Some(self.page.as_ref()?.features.revision)
    }
    pub fn remember_outline(&mut self, state: &crate::waypoints::OverviewState) {
        if !self.stack.restored && self.stack.overview != *state {
            self.stack.overview = state.clone()
        }
    }
    pub fn take_outline(&mut self) -> Option<crate::waypoints::OverviewState> {
        std::mem::take(&mut self.stack.restored).then(|| self.stack.overview.clone())
    }
    pub fn route(&self) -> Option<(PreviewSite, PreviewSite)> {
        self.stack.last_route
    }

    pub fn configure(
        &mut self,
        index: Arc<crate::waypoints::Index>,
        writing: bool,
        no_hover: bool,
        cx: &mut Context<Self>,
    ) {
        if index.revision != self.index.revision {
            self.revealed.clear()
        }
        self.index = index;
        if !writing {
            self.board.reset();
        }
        self.writing = writing;
        self.no_hover = no_hover;
        cx.notify();
    }

    pub fn reference_span(&self, site: PreviewSite, cx: &App) -> Option<Range<usize>> {
        if !self.links_ready(cx) {
            return None;
        }
        let page = self.page.as_ref()?;
        let page = if page.index == site.page {
            page
        } else {
            self.stack
                .pages
                .get(&site.page)
                .filter(|p| same_book(page, p))?
        };
        let x = (site.left + site.right) * 0.5 / page.width_pt;
        let y = (site.top + site.bottom) * 0.5 / page.height_pt;
        page.commands
            .iter()
            .filter(|s| s.left <= x && x <= s.right && s.top <= y && y <= s.bottom)
            .filter(|s| spelling::command(&page.source, s))
            .min_by_key(|s| s.range.len())
            .map(|s| s.range.clone())
    }

    #[cfg(test)]
    pub(crate) fn test_position(&self, site: PreviewSite) -> gpui_kit::Point<gpui_kit::Pixels> {
        let page = self.page.as_ref().unwrap();
        let b = self.last_bounds.get().unwrap();
        gpui_kit::point(
            b.left() + b.size.width * ((site.left + site.right) * 0.5 / page.width_pt),
            b.top() + b.size.height * ((site.top + site.bottom) * 0.5 / page.height_pt),
        )
    }
    pub fn selection_site(&self, cx: &App) -> Option<PreviewSite> {
        let range = self.selected_text(cx)?;
        let page = self.page.as_ref()?;
        let site = page.sites.iter().find(|s| s.range.contains(&range.start))?;
        Some(PreviewSite {
            page: page.index,
            left: site.left * page.width_pt,
            right: site.right * page.width_pt,
            top: site.top * page.height_pt,
            bottom: site.bottom * page.height_pt,
        })
    }
    pub fn reading_settings(&mut self, c: crate::waypoints::Columns, marks: Vec<Range<usize>>) {
        if (c.hide_proofs, c.hide_answers, c.hide_clues)
            != (
                self.reading.hide_proofs,
                self.reading.hide_answers,
                self.reading.hide_clues,
            )
        {
            self.revealed.clear()
        }
        self.reading = c;
        self.marks = marks;
    }
    // Decoration lives above the editor raster only. The audience, the
    // exported document and the source mapping use the untouched page.
    fn reading_layer(&self, n: usize, tone: Tone, cx: &Context<Self>) -> Vec<gpui_kit::AnyElement> {
        use crate::waypoints::{Kind as K, Role};
        let mut items = Vec::new();
        let Some(active) = self.page.as_ref() else {
            return items;
        };
        let page = if active.index == n {
            active
        } else if let Some(p) = self.stack.pages.get(&n).filter(|p| same_book(active, p)) {
            p
        } else {
            return items;
        };
        if self.writing || self.index.rows.is_empty() || !self.matches_page_source(active, cx) {
            return items;
        }
        let idx = &self.index;
        let c = &self.reading;
        let (x, y) = (page.width_pt, page.height_pt);
        if x <= 0. || y <= 0. {
            return items;
        }
        let mut previous = -20.;
        if c.detail > 0 && c.style != 7 && !page.features.place {
            for i in idx.page_rows(n) {
                let row = &idx.rows[i];
                let site = row.site;
                let dest = if row.role == Role::Body
                    && matches!(
                        row.kind,
                        K::Definition | K::Statement | K::Exercise | K::Proof
                    ) {
                    idx.major_heading(i)
                } else if row.role == Role::Use
                    && c.detail >= 2
                    && !row
                        .link_text
                        .as_deref()
                        .is_some_and(|s| s.starts_with(['←', '↑']) || s.ends_with('→'))
                {
                    // Directional controls already contain the destination.
                    idx.target(i)
                        .filter(|&k| idx.major_heading(i) != idx.major_heading(k) || c.detail == 3)
                } else {
                    None
                };
                let Some(j) = dest else { continue };
                if site.top - previous < 13. || idx.rows[j].concealed() {
                    continue;
                }
                let label = if c.detail == 3 {
                    idx.section_name(j)
                } else {
                    idx.short_section(j)
                };
                if label.is_empty() {
                    continue;
                }
                let right = idx
                    .bands
                    .get(&n)
                    .into_iter()
                    .flatten()
                    .filter(|(_, b)| b.top <= site.bottom && b.bottom >= site.top)
                    .fold(site.right, |a, (_, b)| a.max(b.right));
                let left = (right / x + 0.01).max(0.865);
                if left > 0.94 {
                    continue;
                }
                previous = site.top;
                let to = idx.rows[j].site;
                let origin = site;
                let key = idx.revision.clone();
                let edition = idx.clone();
                items.push(
                    div()
                        .id(("paper-section", i))
                        .absolute()
                        .left(relative(left))
                        .right_0()
                        .top(relative(site.top / y))
                        .truncate()
                        .text_size(px(11.))
                        .text_color(
                            tone.color(if c.style == 6 { 0x333333 } else { 0x526d68 }, 0xadd2cb),
                        )
                        .cursor_pointer()
                        .child(label)
                        .on_hover(cx.listener(move |s, over: &bool, _, cx| {
                            s.preview_hover(&edition, j, origin, *over, cx)
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                                cx.stop_propagation();
                                if s.index.revision == key && !w.has_marked_text(cx) {
                                    if e.modifiers.shift {
                                        cx.emit(Action::Alongside(to))
                                    } else {
                                        s.visit(Some(origin), to, w, cx);
                                    }
                                }
                            }),
                        )
                        .into_any_element(),
                );
            }
        }
        // A transient reader control in the outer margin. The document and
        // the printed links keep their original geometry and page numbers.
        if let Some(&(from, to)) = self
            .stack
            .history
            .back()
            .filter(|t| t.citation)
            .map(|t| &t.sites)
        {
            if let Some(k) = idx.nearest(to).map(|k| idx.paragraph(k)) {
                let id = idx.rows[k].id;
                let proof = idx.proof_map.get(&k).and_then(|p| p.first()).copied();
                let mut members = std::collections::HashSet::from([id]);
                if let Some(j) = proof {
                    members.insert(idx.rows[j].id);
                    members.extend(
                        idx.proof_members
                            .iter()
                            .filter_map(|(&m, &owner)| (owner == j).then(|| idx.rows[m].id)),
                    );
                }
                let end = idx
                    .bands
                    .iter()
                    .flat_map(|(_, bands)| bands.iter())
                    .filter(|(p, _)| members.contains(p))
                    .map(|(_, s)| *s)
                    .max_by(|a, b| a.page.cmp(&b.page).then(a.bottom.total_cmp(&b.bottom)))
                    .unwrap_or(idx.rows[k].site);
                if n == end.page {
                    let top = (end.bottom / y + 0.004).min(0.96);
                    let left = idx
                        .bands
                        .get(&n)
                        .into_iter()
                        .flatten()
                        .filter(|(_, b)| b.bottom >= top * y && b.top <= (top + 0.05) * y)
                        .map(|(_, b)| b.right / x + 0.008)
                        .fold(0.85_f32, f32::max);
                    if left <= 0.93 {
                        let title = idx.return_title(from);
                        items.push(
                            div()
                                .id("return-after-item")
                                .absolute()
                                .left(relative(left))
                                .right_0()
                                .top(relative(top))
                                .rounded_md()
                                .py_1()
                                .bg(tone.color(0xe2f3ec, 0x27443b))
                                .text_color(tone.color(0x126759, 0xade4d6))
                                .text_size(px(12.))
                                .truncate()
                                .cursor_pointer()
                                .child(format!("↩ {}", title))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |p, _, w, cx| {
                                        cx.stop_propagation();
                                        if p.stack
                                            .history
                                            .back()
                                            .is_some_and(|s| s.sites == (from, to))
                                        {
                                            p.return_to_link(w, cx);
                                        }
                                    }),
                                )
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        // Emphasize only the literal, contiguous source of a named definition.
        // Never split or replace a glyph run, including during composition.
        if matches!(c.style, 0 | 1 | 3 | 4 | 6) && !page.features.place {
            let mut terms = BTreeMap::<usize, Vec<_>>::new();
            for site in &page.sites {
                if idx.names.contains_key(&site.paragraph) {
                    terms.entry(site.paragraph).or_default().push(site);
                }
            }
            for (id, mut sites) in terms {
                let name = &idx.names[&id];
                sites.sort_by_key(|s| s.range.start);
                let start = sites[0].range.start;
                let Some(range) = start
                    .checked_add(name.len())
                    .and_then(|end| page.source.get(start..end).map(|raw| (end, raw)))
                else {
                    continue;
                };
                if range.1 != name {
                    continue;
                }
                let mut next = start;
                let mut spans = BTreeMap::new();
                for site in sites {
                    if site.range.start != next || site.range.end > range.0 {
                        break;
                    }
                    next = site.range.end;
                    let (left, right, base) =
                        spans
                            .entry(site.row)
                            .or_insert((site.left, site.right, site.bottom));
                    *left = left.min(site.left);
                    *right = right.max(site.right);
                    *base = base.max(site.bottom);
                    if next == range.0 {
                        break;
                    }
                }
                if next != range.0 {
                    continue;
                }
                for (_, (left, right, base)) in spans {
                    items.push(
                        div()
                            .absolute()
                            .left(relative(left))
                            .top(relative(base))
                            .w(relative(right - left))
                            .h(px(if c.style == 1 { 2. } else { 1. }))
                            .bg(tone
                                .color(if c.style == 6 { 0x333333 } else { 0x145f59 }, 0xadd2cb))
                            .into_any_element(),
                    );
                }
            }
        }
        if !c.hide_marks {
            let mut marks = BTreeMap::new();
            for range in &self.marks {
                if let Some(s) = page.sites.iter().find(|s| s.range.contains(&range.start)) {
                    *marks.entry((s.top * y).round() as usize).or_insert(0) += 1;
                }
            }
            for (line, count) in marks {
                items.push(
                    div()
                        .id(format!("paper-comments-{n}-{line}"))
                        .absolute()
                        .left(relative(0.015))
                        .top(relative(line as f32 / y))
                        .text_size(px(12.))
                        .text_color(tone.color(0x126759, 0xadd2cb))
                        .cursor_pointer()
                        .child(format!("◌ {count}"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(Action::Comments)
                            }),
                        )
                        .into_any_element(),
                );
            }
        }
        if c.hide_answers || c.hide_proofs || c.hide_clues {
            for &(id, b) in idx.bands.get(&n).into_iter().flatten() {
                let Some(&i) = idx.by_id.get(&id) else {
                    continue;
                };
                if !idx.hidden.contains(&i) {
                    continue;
                }
                if self.revealed.contains(&id) {
                    items.push(
                        div()
                            .id(format!("study-close-{n}-{id}"))
                            .absolute()
                            .right_0()
                            .top(relative(b.top / y))
                            .text_size(px(11.))
                            .cursor_pointer()
                            .text_color(tone.color(0x00665f, 0xadd2cb))
                            .child(tr!("nav-mask"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |s, _, _, cx| {
                                    cx.stop_propagation();
                                    s.revealed.remove(&id);
                                    cx.notify();
                                }),
                            )
                            .into_any_element(),
                    );
                    continue;
                }
                let key = idx.revision.clone();
                items.push(
                    div()
                        .id(format!("study-cover-{n}-{id}"))
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(relative((b.top - 1.).max(0.) / y))
                        .h(relative((b.bottom - b.top + 2.) / y))
                        .bg(tone.background())
                        .text_color(tone.color(0x00665f, 0xadd2cb))
                        .overflow_hidden()
                        .text_size(px(11.))
                        .text_center()
                        .cursor_pointer()
                        .child(format!("{} · {}", idx.topic(i), tr!("nav-reveal")))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |s, _, _, cx| {
                                cx.stop_propagation();
                                if s.index.revision == key {
                                    s.revealed.insert(id);
                                    cx.notify();
                                }
                            }),
                        )
                        .into_any_element(),
                );
            }
        }
        items
    }
    pub fn viewport(&self) -> Option<PreviewSite> {
        let page = self.page.as_ref()?;
        let y = self
            .last_bounds
            .get()
            .filter(|b| b.size.height > px(0.))
            .map_or(0., |b| {
                ((self.scroll.bounds().center().y - b.top()) / b.size.height).clamp(0., 1.)
                    * page.height_pt
            });
        Some(PreviewSite {
            page: page.index,
            left: 0.,
            right: 0.,
            top: y,
            bottom: y,
        })
    }

    pub fn visit(
        &mut self,
        from: Option<PreviewSite>,
        site: PreviewSite,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.links_ready(cx) || w.has_marked_text(cx) {
            return false;
        }
        if let Some(from) = from.or_else(|| self.viewport()) {
            return self.navigate(from, site, w, cx);
        }
        false
    }

    pub fn reveal_click(
        &mut self,
        site: PreviewSite,
        old: (usize, usize, bool),
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(from) = self.viewport() else {
            return false;
        };
        let position = self.position();
        if !self.links_ready(cx) || !self.reveal(site, true, w, cx) {
            return false;
        }
        let (start, end, reverse) = old;
        self.remember_link(from, site, position, false, cx);
        if let Some(last) = self
            .stack
            .history
            .back_mut()
            .filter(|s| s.sites == (from, site))
        {
            let input = self.input.read(cx);
            if start <= end && end <= input.text().len() {
                last.selection = (start..end, reverse);
            }
        }
        cx.emit(Action::FollowedLink);
        true
    }

    pub fn reveal_heading(
        &mut self,
        site: PreviewSite,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(page) = &self.page else { return false };
        if !self.links_ready(cx) {
            return false;
        }
        let y = self
            .last_bounds
            .get()
            .filter(|b| b.size.height > px(0.))
            .map(|b| ((self.scroll.bounds().center().y - b.top()) / b.size.height).clamp(0., 1.))
            .unwrap_or(0.)
            * page.height_pt;
        let from = PreviewSite {
            page: page.index,
            left: 0.,
            right: 0.,
            top: y,
            bottom: y,
        };
        let position = self.position();
        if !self.reveal(site, true, w, cx) {
            return false;
        }
        self.remember_link(from, site, position, false, cx);
        cx.emit(Action::FollowedLink);
        true
    }

    pub fn can_return(&self, cx: &App) -> bool {
        !self.stack.history.is_empty() && self.links_ready(cx)
    }

    pub fn steps_back(&self) -> impl Iterator<Item = PreviewSite> + '_ {
        self.stack.history.iter().rev().map(|step| step.sites.0)
    }
    pub fn return_to_link(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.retrace(1, w, cx)
    }
    pub fn retrace(&mut self, count: usize, w: &mut Window, cx: &mut Context<Self>) {
        if count == 0 || w.has_marked_text(cx) || !self.can_return(cx) {
            return;
        }
        let Some((site, to)) = self
            .stack
            .history
            .iter()
            .rev()
            .nth(count - 1)
            .map(|step| step.sites)
        else {
            return;
        };
        let mut position = self.position();
        if self.reveal(site, true, w, cx) {
            let mut selection = self.link_selection(cx);
            for _ in 0..count {
                if let Some(mut step) = self.stack.history.pop_back() {
                    std::mem::swap(&mut position, &mut step.position);
                    std::mem::swap(&mut selection, &mut step.selection);
                    std::mem::swap(&mut self.stack.overview, &mut step.overview);
                    self.stack.restored = true;
                    self.stack.forward.push(step);
                }
            }
            if let Some(m) = &mut self.stack.reveal {
                m.position = position;
            }
            self.select_link(selection, cx);
            self.stack.last_route = Some((to, site));
            cx.emit(Action::FollowedLink);
        }
    }

    // The renderer may allocate a new source Arc after switching files.
    // Restore just the route when text, printed targets and geometry match.
    // Cached rasters still require strict identity in same_book.
    pub fn show_edition(
        &mut self,
        page: Page,
        revision: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = !revision.is_empty()
            && self.index.revision == revision
            && self.page.as_ref().is_some_and(|old| {
                old.count == page.count
                    && old.width_pt == page.width_pt
                    && old.height_pt == page.height_pt
                    && old.source == page.source
            });
        let route = same.then(|| {
            (
                std::mem::take(&mut self.stack.history),
                std::mem::take(&mut self.stack.forward),
                self.stack.last_route,
            )
        });
        self.show(page, w, cx);
        if let Some((past, future, last)) = route {
            self.stack.history = past;
            self.stack.forward = future;
            self.stack.last_route = last;
        }
    }
    pub fn next_link(&self) -> Option<PreviewSite> {
        self.stack.forward.last().map(|step| step.sites.1)
    }
    pub fn can_forward(&self, cx: &App) -> bool {
        !self.stack.forward.is_empty() && self.links_ready(cx)
    }

    pub fn forward_link(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) || !self.can_forward(cx) {
            return;
        }
        if let Some(mut step) = self.stack.forward.pop() {
            let position = self.position();
            if self.reveal(step.sites.1, true, w, cx) {
                if let Some(m) = &mut self.stack.reveal {
                    m.position = std::mem::replace(&mut step.position, position);
                }
                let target = std::mem::replace(&mut step.selection, self.link_selection(cx));
                self.select_link(target, cx);
                std::mem::swap(&mut self.stack.overview, &mut step.overview);
                self.stack.restored = true;
                self.stack.last_route = Some(step.sites);
                self.stack.history.push_back(step);
                cx.emit(Action::FollowedLink);
            } else {
                self.stack.forward.push(step);
            }
        }
    }

    pub(super) fn follow_link(
        &mut self,
        index: usize,
        point: (f32, f32),
        event: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Ctrl-click bypasses object selection in the slide editor on PC.
        // Keep macOS control-click and ordinary manuscript gestures intact.
        let slide_control =
            !cfg!(target_os = "macos") && self.writing && self.slides() && event.modifiers.control;
        let slide_link =
            slide_control || (event.modifiers.platform && self.writing && self.slides());
        // Option-click is the ordinary editor gesture inside a link.
        if (event.click_count != 1 && self.stack.reveal.is_none())
            || event.modifiers.alt
            || (event.modifiers.shift
                && (self.writing || event.modifiers.platform || self.index.rows.is_empty()))
            || (event.modifiers.control && !slide_control)
            || w.has_marked_text(cx)
            || !self.links_ready(cx)
        {
            return false;
        }
        let Some(active) = &self.page else {
            return false;
        };
        let page = if active.index == index {
            active
        } else if let Some(p) = self
            .stack
            .pages
            .get(&index)
            .filter(|p| same_book(active, p))
        {
            p
        } else {
            return false;
        };
        let action = page.features.relations.hit(
            &page.features.links,
            point,
            (page.width_pt, page.height_pt),
            event.modifiers.platform && !slide_link,
            self.stack.history.back().map(|step| step.sites.0),
        );
        // PDF link destinations can be a point in the margin. For a
        // known printed use, reveal the actual glyphs in the same edition.
        let action = action.map(|a| match a {
            ReferenceAction::Go(from, to) => {
                let landing = self
                    .index
                    .nearest(from)
                    .filter(|&i| {
                        self.index.rows[i].site == from
                            && self.index.rows[i].role != crate::waypoints::Role::Body
                    })
                    .and_then(|i| self.index.target(i))
                    .map(|j| self.index.rows[j].site)
                    .filter(|s| s.page == to.page && (s.top - to.top).abs() < 24.)
                    .unwrap_or(to);
                ReferenceAction::Go(from, landing)
            }
            other => other,
        });
        if !self.index.rows.is_empty() {
            if event.modifiers.shift {
                if let Some(ReferenceAction::Go(_, to)) = &action {
                    self.first_press = None;
                    cx.emit(Action::Alongside(*to));
                    return true;
                }
                return false;
            }
            let spot = match &action {
                Some(ReferenceAction::Go(from, _)) if self.writing && !slide_link => Some(*from),
                Some(ReferenceAction::Choose(from, _)) => Some(*from),
                _ => None,
            };
            if let Some(site) = spot {
                self.first_press = None;
                cx.emit(Action::Inspect(site, self.writing));
                return true;
            }
        }
        match action {
            Some(ReferenceAction::Go(from, to)) => self.navigate_kind(from, to, true, w, cx),
            Some(ReferenceAction::Choose(from, menu)) => {
                self.first_press = None;
                self.choose_reference(from, menu, w, cx);
                true
            }
            None => false,
        }
    }

    fn navigate(
        &mut self,
        from: PreviewSite,
        to: PreviewSite,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.navigate_kind(from, to, false, w, cx)
    }

    fn navigate_kind(
        &mut self,
        from: PreviewSite,
        to: PreviewSite,
        printed: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let position = self.position();
        let citation = printed
            && self.index.nearest(from).is_some_and(|i| {
                let r = &self.index.rows[i];
                r.role == crate::waypoints::Role::Use
                    && r.site == from
                    && !r
                        .link_text
                        .as_deref()
                        .is_some_and(|s| s.starts_with(['←', '↑']) || s.ends_with('→'))
            });
        if !self.reveal(to, true, w, cx) {
            return false;
        }
        self.motion = Motion::default();
        self.remember_link(from, to, position, citation, cx);
        self.first_press = None;
        cx.emit(Action::FollowedLink);
        true
    }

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
            || self.board.tracking()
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

    // Only the page number and its two buttons explicitly move the input
    // to another sheet. Source markers and scrolling keep their own focus.
    pub fn edit_on_arrival(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if !self.writing && !self.index.rows.is_empty() {
            w.blur(cx);
            return;
        }
        self.motion = Motion::default();
        self.clicked = None;
        w.blur(cx);
        if self.page.as_ref().is_some_and(|p| p.index == index) {
            self.focus_paper(w, cx);
        } else {
            self.stack.visit = Some(index);
        }
    }

    pub fn jump(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) -> bool {
        self.stack.visit = None;
        self.stack.screen = None;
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
            position: None,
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
            smol::Timer::after(Duration::from_millis(1250)).await;
            let _ = paper.update(cx, |p, cx| {
                if p.stack.reveal.is_some_and(|m| m.shown == Some(start)) {
                    p.stack.reveal = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // Limit the extra rasters to a viewport plus a few recently seen slides.
    pub(crate) fn visible_thumbnail(&self, i: usize) {
        if !self.writing || !self.slides() {
            return;
        }
        let mut queue = self.stack.thumbnails.borrow_mut();
        queue.retain(|&n| n != i);
        queue.push_front(i);
        queue.truncate(MAX_VISIBLE);
    }
    pub(crate) fn thumbnail(&self, i: usize) -> Option<Arc<gpui_kit::RenderImage>> {
        let p = self.page.as_ref()?;
        let page = if p.index == i {
            p
        } else {
            self.stack.pages.get(&i).filter(|q| same_book(p, q))?
        };
        Some(page.raster.image.clone())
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
            .screen
            .map(|s| s.index)
            .or(self.stack.pending)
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
        if self.writing && active.features.place {
            let band = active.index.saturating_sub(PREFETCH + 1)
                ..active.count.min(active.index + PREFETCH + 2);
            for i in self.stack.thumbnails.borrow().iter().copied().chain(band) {
                if i < active.count
                    && i != active.index
                    && ready(i)
                    && !self
                        .stack
                        .pages
                        .get(&i)
                        .is_some_and(|p| same_book(p, active))
                {
                    return Some((revision, i, 420, false));
                }
            }
            return None;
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
            self.replace_image(page.raster, w, cx);
            return;
        }
        if let Some(previous) = self.stack.pages.insert(i, page) {
            cx.drop_image(previous.raster.image, Some(w));
        }
        if let Some(drag) = self.selecting.as_ref().filter(|d| d.moving) {
            self.extend_selection(drag.pointer, w, cx);
        } else if self.stack.screen.is_some_and(|s| s.index == i) {
            self.finish_screen(w, cx);
        } else if self.stack.pending == Some(i) && self.motion.turn.is_none() {
            self.activate_page(i, w, cx);
        }
        if self.writing && self.slides() {
            cx.emit(Action::Objects)
        }
        self.stack.trim(cx);
        cx.notify();
    }

    fn observed(
        &mut self,
        band: Band,
        step: f32,
        jumped: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let movement = self.stack.previous_scroll.replace(self.scroll.offset().y);
        if !jumped && movement.is_some_and(|y| (y - self.scroll.offset().y).abs() > px(0.5)) {
            cx.emit(Action::Scrolled);
        }
        let focus_changed = !jumped && self.stack.band.focus != band.focus;
        self.stack.band = band;
        self.stack.step = step;
        self.stack.trim(cx);
        if self
            .stack
            .screen
            .is_some_and(|s| s.offset != self.scroll.offset().y)
        {
            self.stack.screen = None;
        }
        if focus_changed && self.selecting.is_none() && self.stack.screen.is_none() {
            self.stack.pending = None;
            if self.motion.turn.is_none() && !self.activate_page(band.focus, w, cx) {
                self.stack.pending = Some(band.focus);
            }
        }
        cx.notify();
    }

    fn neighbour(
        &mut self,
        i: usize,
        tone: Tone,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut tile = div()
            .relative()
            .size_full()
            .bg(tone.background())
            .shadow_sm();
        let live_links = self.links_ready(cx);
        if let Some(p) = self.stack.pages.get_mut(&i) {
            p.raster.prepare(tone, w, cx);
            tile = tile.child(
                img(p.raster.image.clone())
                    .grayscale(self.reading.style == 6 && !self.writing)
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
                let input = self.input.read(cx);
                let range = input.selected_range();
                if !range.is_empty() && self.composed_text.matches(input.text(), &p.source) {
                    tile = tile.child(ink::highlights(&p.sites, false, None, &range, tone));
                }
                if live_links {
                    tile = tile.children(p.features.relations.cursors(
                        &p.features.links,
                        p.width_pt,
                        p.height_pt,
                        (!self.no_hover).then_some(&self.index),
                        cx,
                    ));
                }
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
                            w.prevent_default();
                            let (x, y) = fraction(e.position, bounds);
                            if this.follow_link(i, (x, y), e, w, cx) {
                                return;
                            }
                            if !this.linked_source.get()
                                && !this.writing
                                && !this.index.rows.is_empty()
                            {
                                return;
                            }
                            if this.stack.pages.get(&i).is_some_and(|page| {
                                mapping::press(&page.source, &page.sites, x, y).is_some()
                            }) && this.activate_page(i, w, cx)
                            {
                                this.press(e, bounds, w, cx);
                            }
                        }),
                    );
            }
        }
        // A distant sheet can be visible before its hit map arrives.
        // Distinguish that short wait from an intentionally blank page.
        if !self.stack.pages.contains_key(&i) || self.stack.visit == Some(i) {
            tile = tile.child(
                div()
                    .absolute()
                    .top_3()
                    .right_4()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(tone.color(0xf1f6f4, 0x27343b))
                    .text_sm()
                    .text_color(tone.color(0x47675e, 0xa9bdbb))
                    .child(format!("{}  {}", i + 1, tr!("v3-loading"))),
            );
        }
        tile
    }
}

impl Render for Paper {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tone = Tone::current(cx);
        if let Some(page) = &mut self.page {
            page.raster.prepare(tone, w, cx);
        }
        if let Some((_, raster)) = self.drag.as_mut().and_then(|d| d.preview.as_mut()) {
            raster.prepare(tone, w, cx);
        }
        let mark = self.stack.reveal;
        if self.writing && self.slides() {
            let index = self.page.as_ref().unwrap().index;
            if self.stack.jump.take().is_some() {
                self.scroll.set_offset(Default::default())
            }
            self.stack.band = Band::new(
                self.page.as_ref().unwrap().count,
                640.,
                index as f32 * 640.,
                1.,
            );
            return self.sheet(tone, w, cx).into_any_element();
        }
        let Some(page) = self.page.as_ref().filter(|p| p.count > 1) else {
            if let Some(mark) = mark {
                let jump = self.stack.jump.take().is_some();
                let handle = self.scroll.clone();
                let sheet = self
                    .sheet(tone, w, cx)
                    .child(mark.marker(tone))
                    .children(self.reading_layer(0, tone, cx));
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
            return self
                .sheet(tone, w, cx)
                .children(self.reading_layer(0, tone, cx))
                .into_any_element();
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
                let height = f32::from(viewport.size.height);
                let mut seen = Band::new(count, new_step, top, height);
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
                                // The last slide may not reach the top of
                                // the window. Cache the actual visible band
                                // so the next frame doesn't mistake clamping
                                // for a wheel movement to a different slide.
                                pos.y = -px((y + pad).max(0.)).min(scroll.max_offset().y);
                                scroll.set_offset(pos);
                                seen =
                                    Band::new(count, new_step, -f32::from(pos.y) - inset, height);
                            }
                            this.observed(seen, new_step, jump.is_some(), w, cx);
                        });
                    });
                }
            });
        // A rapid wheel movement can scroll the anchor sheet out of the
        // cache before the pointer's destination is ready. Still catch release.
        if self.selecting.is_some() && !band.visible(count).contains(&active) {
            stack = stack.child(capture(Area::default(), cx));
        }
        for i in band.visible(count) {
            let sheet = div()
                .absolute()
                .left_0()
                .top(px(i as f32 * step))
                .w_full()
                .h(px(step - GAP));
            let sheet = if i == active {
                sheet
                    .child(self.sheet(tone, w, cx))
                    .children(mark.filter(|m| m.site.page == i).map(|m| m.marker(tone)))
            } else {
                sheet.child(self.neighbour(i, tone, w, cx))
            };
            stack = stack.child(sheet.children(self.reading_layer(i, tone, cx)));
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
            position: None,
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
        assert_eq!(y, 312. * 1016. + 680.);
        assert_eq!(Band::new(428, 1016., y, 500.).focus, 312);
        reveal.explicit = false;
        assert_eq!(reveal.scroll(1016., y - 50., 500.), None);
        assert_eq!(reveal.scroll(1016., 0., 500.), Some(y));
    }
    #[test]
    fn restored_position_preserves_the_readers_viewport() {
        let mark = Reveal {
            position: Some((345., 800.)),
            shown: None,
            explicit: true,
            site: PreviewSite {
                page: 0,
                top: 0.8,
                bottom: 0.81,
                left: 0.,
                right: 0.3,
            },
        };
        assert_eq!(mark.scroll(800., 0., 540.), Some(345.));
        assert_eq!(mark.scroll(400., 0., 500.), Some(172.5));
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

// Exercise the GPUI event routing without opening a user's desk or using a server.
#[cfg(all(test, target_os = "macos"))]
#[test]
fn paper_link_click_and_return_leave_editor_and_history_intact() {
    use gpui_kit::{point, TestAppContext};
    use serde_json::json;
    use std::{collections::HashMap, sync::Arc};

    let mut app = TestAppContext::single();
    app.update(gpui_kit::init);
    let (paper, cx) = app.add_window_view(|w, cx| {
        let editor = cx.new(|cx| EditorState::new(w, cx).default_value("test"));
        Paper::new(editor, w, cx)
    });
    let source: Arc<str> = Arc::from("test");
    let mut canvas = super::super::Canvas::default();
    let mut draw = |i, rev| {
        let frame = json!({"patch":false,"paths":[],
            "view":json!({"first":i,"pages":[[]]}).to_string(),
            "links":[{"page":i,"left":10,"right":35,"top":10,"bottom":25,
                "to":1-i,"x":20,"y":40}]
        });
        smol::block_on(canvas.draw_shared(
            rev,
            i,
            "main.yu",
            source.clone(),
            r#"{"width":200,"height":250,"count":2}"#,
            frame,
            &HashMap::new(),
        ))
        .unwrap()
    };
    cx.update(|w, app| {
        paper.update(app, |p, cx| {
            p.show(draw(0, 1), w, cx);
            p.remember(draw(1, 1), w, cx);
        })
    });
    cx.run_until_parked();
    let at = cx.update(|_, app| {
        let b = paper.read(app).last_bounds.get().unwrap();
        point(
            b.left() + b.size.width * 0.1,
            b.top() + b.size.height * 0.07,
        )
    });
    cx.simulate_click(at, Default::default());
    cx.run_until_parked();
    cx.update(|w, app| {
        paper.update(app, |p, cx| {
            assert_eq!(p.page.as_ref().unwrap().index, 1);
            assert_eq!(p.stack.history.len(), 1);
            assert_eq!(p.stack.reveal.unwrap().site.top, 40. / 250.);
            let previous = p.link_selection(cx);
            p.input.update(cx, |e, cx| {
                e.set_selected_range_with_direction(1..3, true, cx)
            });
            p.return_to_link(w, cx);
            assert_eq!(p.link_selection(cx), previous);
            assert_eq!(p.page.as_ref().unwrap().index, 0);
            assert_eq!(p.stack.reveal.unwrap().site.top, 10. / 250.);
            assert!(!p.can_return(cx));
            assert!(p.can_forward(cx));
            p.forward_link(w, cx);
            assert_eq!(p.link_selection(cx), (1..3, true));
            assert_eq!(p.page.as_ref().unwrap().index, 1);
            assert_eq!(p.stack.reveal.unwrap().site.top, 40. / 250.);
            assert!(!p.can_forward(cx));
            p.return_to_link(w, cx);
            let heading = PreviewSite {
                page: 1,
                left: 10.,
                right: 70.,
                top: 25.,
                bottom: 40.,
            };
            assert!(p.reveal_heading(heading, w, cx));
            assert!(!p.can_forward(cx));
            assert_eq!(p.page.as_ref().unwrap().index, 1);
            p.return_to_link(w, cx);
            assert_eq!(p.page.as_ref().unwrap().index, 0);
            assert!(!p.can_return(cx));
            assert_eq!(p.input.read(cx).text().to_string(), "test");
            // Traversing several steps swaps the snapshots in order. A
            // duplicate activation must not require another Back.
            let mut source = heading;
            source.page = 0;
            for i in 0..6 {
                let mut target = source;
                target.top += 1.;
                target.bottom += 1.;
                p.input
                    .update(cx, |e, cx| e.set_selected_range(i % 4..i % 4, cx));
                assert!(p.visit(Some(source), target, w, cx));
                assert!(p.visit(Some(source), target, w, cx));
                source = target;
            }
            assert_eq!(p.steps_back().count(), 6);
            p.retrace(6, w, cx);
            assert!(!p.can_return(cx));
            assert_eq!(p.link_selection(cx).0, 0..0);
            for i in 0..6 {
                p.forward_link(w, cx);
                assert_eq!(p.steps_back().count(), i + 1);
                assert_eq!(p.route().unwrap().1.top, 26. + i as f32);
            }
            p.retrace(6, w, cx);
            let mut e = MouseDownEvent {
                click_count: 1,
                ..Default::default()
            };
            e.modifiers.alt = true;
            assert!(!p.follow_link(0, (0.1, 0.07), &e, w, cx));
            e.modifiers.alt = false;
            assert!(p.follow_link(0, (0.1, 0.07), &e, w, cx));
            p.show(draw(0, 2), w, cx);
            assert!(!p.can_return(cx));
            assert!(p.follow_link(0, (0.1, 0.07), &e, w, cx));
            assert_eq!(p.stack.pending, Some(1));
            p.remember(draw(1, 2), w, cx);
            assert_eq!(p.page.as_ref().unwrap().index, 1);
        })
    });
}

#[cfg(all(test, target_os = "macos"))]
#[test]
#[ignore = "needs a bidirectional Yumark canvas and native fonts"]
fn real_heading_returns_to_the_chosen_contents_row_and_lists_unvisited_uses() -> anyhow::Result<()>
{
    use fuzukue_v3::{layout::Composer, Files};
    use gpui_kit::{
        component::{Root, WindowExt as _},
        TestAppContext,
    };
    let mut composer = Composer::default();
    let mut canvas = super::super::Canvas::default();
    let mut source = r#"use std::mark::format::*
use std::mark::article::*
use std::mark::jlreq::*
use std::mark::ams::theorem::*
write_japanese(running="手引", manuscript::get())

...

\contents(depth=2)()

#:intro 第一章

\contents(depth=2, within="intro")()

##:section 観測

\theorem:fact {零を足しても数は変わらない。}

"#
    .to_owned();
    for i in 0..100 {
        if i % 10 == 0 {
            source.push_str(&format!("##:exam{i} 実例{i}\n\n"));
        }
        source.push_str(&format!("計算{i}で\\fact;を使う。\n\n"));
    }
    let src: Arc<str> = Arc::from(source.as_str());
    let view = composer.view("main.yu", &source, &Files::new(), 0, None)?;
    let raw = &view.frame["navigation"];
    let target = |id: &str| {
        raw["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["labels"][0] == id)
            .unwrap()
    };
    let heading = target("section");
    assert_eq!(heading["contents"].as_array().unwrap().len(), 2);
    let site = |v: &serde_json::Value| serde_json::from_value::<PreviewSite>(v.clone()).unwrap();
    let first = site(&heading["contents"][0]["site"]);
    let local = site(&heading["contents"][1]["site"]);
    let body = site(&heading["sites"][0]);
    let theorem = site(&target("fact")["sites"][0]);
    assert_eq!((local.page, body.page, theorem.page), (0, 0, 0));
    let page = smol::block_on(canvas.draw_shared(
        view.revision,
        0,
        "main.yu",
        src,
        &view.info,
        view.frame,
        &Default::default(),
    ))?;
    let size = (page.width_pt, page.height_pt);
    let position = |s: PreviewSite| ((s.left + 2.) / size.0, (s.top + 2.) / size.1);
    let hit = |s: PreviewSite, cmd| {
        page.features
            .relations
            .hit(&page.features.links, position(s), size, cmd, None)
    };
    let Some(ReferenceAction::Choose(_, rows)) = hit(first, true) else {
        panic!("no sibling contents")
    };
    assert_eq!(rows.fixed[1].site, local);
    let Some(ReferenceAction::Choose(_, m)) = hit(theorem, false) else {
        panic!("no uses")
    };
    assert_eq!(m.uses.len(), 100);
    assert!(m.uses.last().unwrap().site.page > 0);
    let mut app = TestAppContext::single();
    app.update(gpui_kit::init);
    let mut entity = None;
    let (_, cx) = app.add_window_view(|w, cx| {
        let editor = cx.new(|cx| EditorState::new(w, cx).default_value(source.clone()));
        let paper = cx.new(|cx| Paper::new(editor, w, cx));
        entity = Some(paper.clone());
        Root::new(paper, w, cx)
    });
    let paper = entity.unwrap();
    cx.update(|w, app| paper.update(app, |p, cx| p.show(page, w, cx)));
    cx.run_until_parked();
    cx.update(|w, app| {
        paper.update(app, |p, cx| {
            let click = MouseDownEvent {
                click_count: 1,
                ..Default::default()
            };
            for row in [local, first] {
                let right = ((row.right - 1.) / size.0, (row.top + 2.) / size.1);
                assert!(p.follow_link(0, right, &click, w, cx));
                assert_eq!(
                    p.stack.history.back().map(|step| &step.sites),
                    Some(&(row, body))
                );
                assert!(p.follow_link(0, position(body), &click, w, cx));
                assert_eq!(
                    p.stack.history.back().map(|step| &step.sites),
                    Some(&(body, row))
                );
            }
            assert!(p.follow_link(0, position(theorem), &click, w, cx));
            assert!(w.has_active_dialog(cx));
            assert_eq!(p.input.read(cx).text().to_string(), source);
        })
    });
    cx.run_until_parked();
    // Use the actual painted positions to select a section and its first citation.
    for _ in 0..2 {
        cx.update(|w, app| w.draw(app).clear(app));
        let bounds = chooser::FIRST_OPTION.take().expect("visible choice");
        cx.simulate_click(bounds.center(), Default::default());
        cx.run_until_parked();
    }
    cx.update(|w, app| {
        assert!(!w.has_active_dialog(app));
        let p = paper.read(app);
        assert_eq!(
            p.stack.history.back().map(|step| &step.sites),
            Some(&(theorem, m.uses[0].site))
        );
        assert_eq!(p.input.read(app).text().to_string(), source);
    });
    Ok(())
}
