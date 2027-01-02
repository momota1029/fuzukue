//! One navigation panel for the paper editor shared by all applications.
use super::*;
use crate::waypoints::{fold, short, Index, Kind, Ledger, Role, Row, Visit};
use fuzukue_v3::PreviewSite as Site;
use gpui_kit::component::{
    input::{Input as Field, InputState},
    WindowExt as _,
};
use std::{cell::RefCell, collections::HashSet, ops::Range, rc::Rc, sync::Arc};

mod completion;
mod files;
mod journal;
mod panel;
use completion::Format;
use files::External;
use panel::{Pane, Picker};

// Only explicit handoffs join two tabs. Ordinary activity switches keep
// each tab's own path. These snapshots contain no editable manuscript data.
#[derive(Clone)]
struct ReturnPoint {
    visit: Visit,
    selection: (Range<usize>, bool),
    position: Option<(f32, f32)>,
    trail: Rc<crate::paper::Trail>,
    origin: Option<usize>,
}
#[derive(Default)]
pub(crate) struct Navigator {
    pub(super) app_queries: HashSet<String>,
    dock: panel::Dock,
    journal: journal::Journal,
    path: Option<PathBuf>,
    ledger: Ledger,
    index: Arc<Index>,
    complete: Option<Arc<Index>>,
    pub(super) ribbon: super::ribbon::State,
    pub(super) writing: bool,
    current: Option<usize>,
    origin: Option<usize>,
    pending: Option<Destination>,
    parents: Vec<ReturnPoint>,
    next_tabs: Vec<ReturnPoint>,
    arrival: Option<ReturnPoint>,
    crossing: bool,
    snapshot: Option<ropey::Rope>,
}
#[derive(Clone)]
enum Destination {
    Saved(Visit),
    External(External),
}
impl Navigator {
    pub fn bind(&mut self, path: PathBuf) -> Result<()> {
        self.ledger = Ledger::load(&path)?;
        self.journal = journal::Journal::open(path.with_extension("reading.json"));
        self.dock.reload();
        self.path = Some(path);
        Ok(())
    }
    pub(super) fn reading(&self) -> bool {
        !self.writing && !self.index.rows.is_empty()
    }
    // History on disk is scoped to the connection. Never put a stale copy
    // of it back when reactivating an older paper.
    pub(crate) fn take_view(&mut self) -> Self {
        self.clear_peek();
        self.journal.clear_document();
        let mut view = Self::default();
        std::mem::swap(&mut view.ledger, &mut self.ledger);
        std::mem::swap(&mut view.journal, &mut self.journal);
        std::mem::swap(&mut view.path, &mut self.path);
        std::mem::replace(self, view)
    }
    pub(crate) fn restore_view(&mut self, mut view: Self) {
        view.ledger = std::mem::take(&mut self.ledger);
        view.journal = std::mem::take(&mut self.journal);
        view.path = self.path.take();
        *self = view;
    }
    pub fn clear_document(&mut self) {
        self.journal.clear_document();
        if self.ribbon.kind == Some(true) {
            self.writing = false
        }
        self.ribbon = Default::default();
        self.dock = Default::default();
        self.index = Default::default();
        self.complete = None;
        self.snapshot = None;
        self.current = None;
        self.origin = None;
        self.pending = None;
        self.app_queries.clear();
        self.parents.clear();
        self.next_tabs.clear();
        self.arrival = None;
        self.crossing = false;
    }
    fn remember(&mut self, v: Visit) {
        self.ledger.add(v)
    }
    fn save(&self) -> Result<()> {
        if let Some(p) = &self.path {
            self.ledger.save(p)?
        }
        Ok(())
    }
}

impl Desk {
    pub(crate) fn comment_context(&self, cx: &Cx) -> (String, String, String, usize) {
        let idx = &self.navigator.index;
        let selected = self
            .paper
            .read(cx)
            .selection_site(cx)
            .and_then(|site| idx.reading_at(site));
        let Some(i) = selected
            .or_else(|| self.nav_here(cx))
            .filter(|_| self.nav_live(cx))
        else {
            return (String::new(), String::new(), String::new(), self.page);
        };
        let i = idx.paragraph(i);
        let r = &idx.rows[i];
        if idx.hidden.contains(&i) {
            return (String::new(), String::new(), String::new(), r.site.page);
        }
        let title = idx
            .path(i, false)
            .iter()
            .map(|&k| idx.topic(k))
            .collect::<Vec<_>>()
            .join(" › ");
        (title, r.key().into(), r.body.to_string(), r.site.page)
    }
    pub(crate) fn comment_site(&self, label: &str, body: &str, cx: &Cx) -> Option<Site> {
        if !self.nav_live(cx) {
            return None;
        }
        let mut found = self.navigator.index.rows.iter().filter(|r| {
            r.role == Role::Body
                && (label.is_empty() || r.key() == label)
                && r.body.as_ref() == body
        });
        let site = found.next()?.site;
        found.next().is_none().then_some(site)
    }
    pub(crate) fn comment_jump(&mut self, site: Site, w: &mut Window, cx: &mut Cx) {
        self.navigate_to(None, site, w, cx)
    }
    fn nav_save(&mut self) {
        if let Err(e) = self.navigator.save() {
            self.status = e.to_string()
        }
    }
    pub(crate) fn reading_scrolled(&mut self) {
        self.navigator.current = None;
    }
    pub(crate) fn study_restricted(&self) -> bool {
        let c = self.display_columns();
        c.hide_answers || c.hide_proofs || c.hide_clues
    }
    pub(crate) fn nav_configure(&mut self, cx: &mut Cx) {
        let c = self.display_columns().clone();
        let masks = (c.hide_proofs, c.hide_answers);
        let nav = &mut self.navigator;
        let clues = c.hide_clues;
        if nav.index.masks != masks || nav.index.mask_clues != clues {
            nav.clear_peek();
            if let Some(original) = nav.complete.take() {
                nav.index = original
            }
            if masks != (false, false) || clues {
                nav.complete = Some(nav.index.clone());
                nav.index = Arc::new(nav.index.study(masks.0, masks.1, clues));
            }
        }
        let nav = &self.navigator;
        let marks = if c.hide_marks || self.comment_count() == 0 {
            vec![]
        } else {
            self.comment_ranges(&text(&self.source, cx))
        };
        self.paper.update(cx, |p, cx| {
            p.reading_settings(c, marks);
            p.configure(nav.index.clone(), nav.writing, nav.ledger.no_hover, cx)
        });
    }
    fn nav_live(&self, cx: &Cx) -> bool {
        self.navigator.snapshot.as_ref().is_some_and(|r| {
            ropey::extra::esoterica::ropes_are_instances(r, self.source.read(cx).text())
        })
    }
    fn nav_here(&self, cx: &Cx) -> Option<usize> {
        let nav = &self.navigator;
        let view = self.paper.read(cx).viewport()?;
        let paper = self.paper.read(cx);
        if nav.current.is_none() {
            if let Some(place) = paper.selection_site(cx) {
                return nav.index.reading_at(place);
            }
        }
        nav.current
            .filter(|&i| {
                nav.index
                    .rows
                    .get(i)
                    .is_some_and(|r| r.site.page == view.page)
            })
            .or_else(|| nav.index.reading_at(view))
    }
    pub(crate) fn remember_reading(&mut self, cx: &Cx) {
        if !self.foreground || !self.nav_live(cx) || self.navigator.ledger.paused || self.dialogue()
        {
            return;
        }
        if self.nav_here(cx).is_some() {
            self.capture_workspace(false, cx);
            self.nav_save();
        }
    }
    fn nav_visit(&self, i: usize, cx: &Cx) -> Visit {
        let caret = self
            .navigator
            .writing
            .then(|| self.source.read(cx).cursor());
        let mut v = Visit::new(&self.navigator.index, i, &self.file, self.tab_app(), caret);
        v.overview = Some(Box::new(self.navigator.dock.outline_state()));
        v
    }
    pub(super) fn record_arrival(&mut self, site: Site, cx: &Cx) {
        if let Some(i) = self.navigator.index.reading_at(site) {
            self.navigator.current = Some(i);
            self.navigator.origin = None;
            self.navigator.remember(self.nav_visit(i, cx));
            self.capture_workspace(false, cx);
            self.nav_save();
        }
    }
    pub(crate) fn record_route(&mut self, cx: &mut Cx) {
        let Some((a, b)) = self.paper.read(cx).route() else {
            return;
        };
        let idx = &self.navigator.index;
        let Some((from, to)) = idx.nearest(a).zip(idx.nearest(b)) else {
            return;
        };
        let outline = self.paper.update(cx, |p, _| p.take_outline());
        let restoring = outline.is_some();
        if let Some(state) = outline {
            self.navigator.dock.restore_outline(state)
        }
        self.navigator.current = Some(to);
        let route = self.paper.read(cx).return_path().next();
        self.navigator.origin = route
            .filter(|(_, target, cited)| {
                *cited
                    && idx
                        .nearest(*target)
                        .is_some_and(|k| idx.paragraph(k) == idx.paragraph(to))
            })
            .and_then(|(site, _, _)| idx.nearest(site));
        if !self.paper.read(cx).can_forward(cx) && !restoring {
            self.navigator.next_tabs.clear();
        }
        if !restoring
            && self.tab_app() == "book"
            && !self.navigator.ledger.paused
            && self.navigator.origin == Some(from)
        {
            self.study_reference(from, to, cx);
        }
        if !self.navigator.ledger.paused {
            self.navigator.remember(self.nav_visit(from, cx));
            self.navigator.remember(self.nav_visit(to, cx));
            self.capture_workspace(false, cx);
            self.nav_save();
        }
    }
    pub(crate) fn install_navigation(&mut self, index: Arc<Index>, w: &mut Window, cx: &mut Cx) {
        let slide = self.paper.read(cx).slides();
        if self.navigator.ribbon.kind != Some(slide) {
            if slide {
                self.navigator.writing = true
            } else if self.navigator.ribbon.kind == Some(true) {
                self.navigator.writing = false
            }
            self.navigator.ribbon = super::ribbon::State::default();
            self.navigator.ribbon.kind = Some(slide);
        }
        self.refresh_dock_index(&index, cx);
        let nav = &mut self.navigator;
        if nav.index.revision != index.revision {
            nav.current = None;
            nav.origin = None;
        }
        nav.snapshot = Some(self.source.read(cx).text().clone());
        nav.index = index;
        nav.complete = None;
        self.setup_dock(w, cx);
        self.nav_configure(cx);
        let work = self.restore_pending_work(w, cx);
        if let Some(dest) = self.navigator.pending.take() {
            self.arrive_nav(dest, w, cx);
            self.navigator.crossing = false;
            self.navigator.arrival = None;
            if let Some(mark) = work {
                self.restore_selection(&mark, cx);
            }
        }
    }
    fn arrive_nav(&mut self, dest: Destination, w: &mut Window, cx: &mut Cx) {
        if !self.foreground || w.has_marked_text(cx) || !self.nav_live(cx) {
            self.status = tr!("nav-stale").into();
            return;
        }
        match dest {
            Destination::External(e) => {
                let src = text(&self.source, cx);
                if e.file == self.file
                    && stamp(&src) == *e.revision
                    && src.is_char_boundary(e.offset)
                {
                    self.reveal_body();
                    if self.navigator.crossing {
                        self.paper
                            .update(cx, |paper, _| paper.restore_trail(Default::default()));
                        self.arrive_from_search(e.offset, w, cx);
                    } else {
                        self.jump_to_heading(e.offset, w, cx);
                    }
                } else {
                    self.status = tr!("nav-stale").into()
                }
            }
            Destination::Saved(v) => {
                if v.file != self.file || v.app != self.tab_app() {
                    self.status = tr!("nav-stale").into();
                    return;
                }
                let matches = self.navigator.index.resolve(&v);
                if let [i] = matches.as_slice() {
                    let site = self.navigator.index.rows[*i].site;
                    if v.revision == self.navigator.index.revision {
                        if let Some(pos) = v.caret.filter(|&p| {
                            self.source.read(cx).text().to_string().is_char_boundary(p)
                        }) {
                            self.source
                                .update(cx, |e, cx| e.set_selected_range(pos..pos, cx));
                        }
                    }
                    if self.navigator.crossing {
                        let point = self
                            .navigator
                            .arrival
                            .as_ref()
                            .filter(|_| v.revision == self.navigator.index.revision);
                        let pos = point.and_then(|p| p.position);
                        if let Some(p) = point {
                            let (range, reverse) = p.selection.clone();
                            if self
                                .source
                                .read(cx)
                                .text()
                                .to_string()
                                .get(range.clone())
                                .is_some()
                            {
                                self.source.update(cx, |e, cx| {
                                    e.set_selected_range_with_direction(range, reverse, cx)
                                });
                            }
                        }
                        let trail = point.map(|p| (*p.trail).clone()).unwrap_or_default();
                        self.navigator.current = Some(*i);
                        self.navigator.origin = point.and_then(|p| p.origin);
                        self.paper.update(cx, |paper, cx| {
                            paper.restore_trail(trail);
                            paper.restore_site(site, pos, w, cx);
                        });
                        self.navigator.remember(self.nav_visit(*i, cx));
                        self.nav_save();
                    } else {
                        self.navigate_to(None, site, w, cx);
                    }
                    if let Some(state) = v.overview {
                        self.navigator.dock.restore_outline(*state)
                    }
                } else {
                    self.status = tr!("nav-choose").into();
                    let mut picker = Picker::new(Pane::Find, None);
                    picker.unsure = true;
                    if matches.is_empty() {
                        picker.prefill = if v.label.is_empty() { v.title } else { v.label }
                    } else {
                        picker.choices = Some(matches)
                    }
                    self.open_picker(picker, w, cx);
                }
            }
        }
    }
    // Only the explicit "open this document as" action transfers position.
    // Ordinary app switching keeps the destination's own tabs and folds.
    pub(crate) fn open_same_item(&mut self, app: usize, w: &mut Window, cx: &mut Cx) {
        let row = self.nav_here(cx).filter(|&i| {
            self.nav_live(cx) && !self.navigator.index.guarded(i, self.display_columns())
        });
        if let Some(i) = row {
            let mut visit = self.nav_visit(self.navigator.index.paragraph(i), cx);
            visit.app = self.apps[app].key.clone();
            visit.overview = None;
            self.nav_open(Destination::Saved(visit), w, cx);
        } else {
            self.switch(self.file.clone(), app, w, cx)
        }
    }
    fn nav_open(&mut self, dest: Destination, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let (file, app) = match &dest {
            Destination::Saved(v) => (&v.file, &v.app),
            Destination::External(e) => (&e.file, &e.app),
        };
        let Some(i) = self.apps.iter().position(|a| a.key == *app) else {
            self.status = tr!("nav-stale").into();
            return;
        };
        if file == &self.file && self.active == i {
            self.arrive_nav(dest, w, cx);
            return;
        }
        if is_dialogue(file) || !(file.ends_with(".yu") || is_draft(file)) {
            self.status = tr!("nav-stale").into();
            return;
        }
        if (!self.live_tab() && (self.dirty(cx) || self.comments.pending(cx)))
            || self.reading_pending(cx)
        {
            if let Destination::External(e) = &dest {
                self.compare_document(Some(e.clone()), true, w, cx);
                return;
            }
        }
        let mut parents = self.navigator.parents.clone();
        if let Some(point) = self.return_point(false, cx) {
            parents.push(point);
            if parents.len() > 64 {
                parents.remove(0);
            }
        }
        self.switch(file.clone(), i, w, cx);
        if self.file == *file && self.active == i {
            self.chatting = false;
            self.panes = Panes::Paper;
            self.navigator.parents = parents;
            self.navigator.next_tabs.clear();
            self.navigator.crossing = true;
            self.navigator.pending = Some(dest);
        }
    }
    fn return_point(&self, with_future: bool, cx: &Cx) -> Option<ReturnPoint> {
        if !self.nav_live(cx) {
            return None;
        }
        let p = self.source.read(cx);
        Some(ReturnPoint {
            visit: self.nav_visit(self.nav_here(cx).or(self.navigator.current)?, cx),
            selection: (p.selected_range(), p.is_selection_reversed()),
            position: self.paper.read(cx).position(),
            trail: Rc::new(self.paper.read(cx).trail(with_future)),
            origin: self.navigator.origin,
        })
    }
    fn return_tab(&mut self, count: usize, forward: bool, w: &mut Window, cx: &mut Cx) {
        let Some(now) = self.return_point(true, cx) else {
            return;
        };
        let mut parents = self.navigator.parents.clone();
        let mut next = self.navigator.next_tabs.clone();
        let (src, dst) = if forward {
            (&mut next, &mut parents)
        } else {
            (&mut parents, &mut next)
        };
        if count == 0 || count > src.len() {
            return;
        }
        let mut to = now;
        for _ in 0..count {
            dst.push(to);
            to = src.pop().unwrap();
        }
        let key = (to.visit.file.clone(), to.visit.app.clone());
        if key.0 == self.file && key.1 == self.tab_app() {
            if w.has_marked_text(cx) || self.paper.read(cx).composing() {
                return;
            }
            let visit = to.visit.clone();
            self.navigator.arrival = Some(to);
            self.navigator.crossing = true;
            self.navigator.parents = parents;
            self.navigator.next_tabs = next;
            self.arrive_nav(Destination::Saved(visit), w, cx);
            self.navigator.arrival = None;
            self.navigator.crossing = false;
            return;
        }
        self.nav_open(Destination::Saved(to.visit.clone()), w, cx);
        if self.file == key.0 && self.tab_app() == key.1 && self.navigator.crossing {
            self.navigator.arrival = Some(to);
            self.navigator.parents = parents;
            self.navigator.next_tabs = next;
        }
    }
    fn depth(&self, cx: &Cx) -> usize {
        self.paper.read(cx).steps_back().count()
    }
    fn history_move(&mut self, forward: bool, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() || !self.nav_live(cx) {
            return;
        }
        self.reveal_body();
        if forward && self.paper.read(cx).can_forward(cx) {
            self.paper.update(cx, |p, cx| p.forward_link(w, cx));
        } else if !forward && self.depth(cx) > 0 {
            self.paper.update(cx, |p, cx| p.return_to_link(w, cx));
        } else {
            self.return_tab(1, forward, w, cx);
        }
    }
    fn navigate_to(&mut self, from: Option<Site>, to: Site, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() || !self.nav_live(cx) {
            self.status = tr!("nav-stale").into();
            return;
        }
        self.reveal_body();
        if self.navigator.current.is_some_and(|i| {
            self.navigator
                .index
                .rows
                .get(i)
                .is_some_and(|r| r.site == to)
        }) && self.paper.read(cx).route().is_some_and(|(_, b)| b == to)
        {
            self.paper.update(cx, |p, cx| p.reveal(to, true, w, cx));
            return;
        }
        if !self.panes.paper() {
            self.set_panes(Panes::Both, w, cx)
        }
        if !self.nav_live(cx) || !self.paper.update(cx, |p, cx| p.visit(from, to, w, cx)) {
            self.status = tr!("nav-stale").into();
        }
        cx.notify()
    }
    pub(crate) fn inspect_reference(
        &mut self,
        site: Site,
        write: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(i) = self.navigator.index.nearest(site) else {
            return;
        };
        let row = &self.navigator.index.rows[i];
        let pane = if write || row.role != Role::Body || row.kind == Kind::Heading {
            Pane::Related
        } else {
            Pane::Uses
        };
        self.open_picker(Picker::new(pane, Some(i)), w, cx)
    }
    fn show_nav(&self, pane: Pane, w: &mut Window, cx: &mut Cx) {
        let mut picker = Picker::new(pane, self.nav_here(cx));
        if pane == Pane::Insert {
            if let Some(word) =
                completion::prefix(&text(&self.source, cx), self.source.read(cx).cursor())
            {
                picker.prefill = word.into()
            }
        }
        self.open_picker(picker, w, cx)
    }
    pub(super) fn nav_bar(&self, cx: &Cx) -> impl IntoElement {
        let nav = &self.navigator;
        let active = !nav.index.rows.is_empty();
        let mut bar = h_flex()
            .id("paper-navigation")
            .w_full()
            .flex_none()
            .overflow_x_scroll()
            .px_2()
            .gap_1()
            .h(px(36.))
            .bg(rgb(PAPER))
            .border_b_1()
            .border_color(rgb(LINE));
        if active && !(nav.writing && self.paper.read(cx).slides()) {
            bar = bar.child(self.dock_toggle(0, cx));
        }
        for (write, title) in [(false, tr!("nav-read")), (true, tr!("nav-write"))] {
            bar = bar.child(btn(
                if write { "nav-write" } else { "nav-read" },
                title,
                nav.writing == write,
                cx,
                move |s, w, cx| {
                    if w.has_marked_text(cx) || s.paper.read(cx).composing() {
                        return;
                    }
                    s.navigator.writing = write;
                    s.paper.update(cx, |p, cx| p.focus_source(cx));
                    w.blur(cx);
                    s.nav_configure(cx);
                },
            ));
        }
        bar = bar.child(btn(
            "linked-source",
            ".yu",
            self.panes.code(),
            cx,
            |s, w, cx| s.set_panes(s.panes.toggle_code(), w, cx),
        ));
        if self.panes == Panes::Both {
            bar = bar.child(btn(
                "click-sync",
                tr!("nav-click-sync"),
                self.editor_options.click_sync,
                cx,
                |s, _, cx| {
                    s.change_editor_options(|o| o.click_sync = !o.click_sync);
                    s.source_jump = None;
                    s.source_press = None;
                    cx.notify()
                },
            ));
        }
        let p = self.paper.read(cx);
        if nav.writing && p.slides() {
            return bar.child(self.slide_tabs(cx));
        }
        let history_title = |site: Site| {
            nav.index
                .reading_at(site)
                .map(|k| {
                    let i = nav.index.paragraph(k);
                    if nav.index.rows[i].kind == Kind::Text {
                        nav.index.nearby(i)
                    } else {
                        nav.index.topic(i)
                    }
                })
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| format!("p.{}", site.page + 1))
        };
        if !self.columns_active() && p.can_return(cx) {
            bar = bar.child(btn(
                "nav-back",
                p.steps_back()
                    .next()
                    .map(history_title)
                    .map(|name| format!("↩ {}{}", short(&name, 14), tr!("nav-return-here")))
                    .unwrap_or_else(|| tr!("nav-trail").into()),
                false,
                cx,
                |s, w, cx| s.paper.update(cx, |p, cx| p.return_to_link(w, cx)),
            ))
        }
        if !self.columns_active() && p.steps_back().nth(1).is_some() {
            bar = bar.child(self.route_button(cx));
        }
        if !self.columns_active() && p.can_forward(cx) {
            bar = bar.child(btn(
                "nav-forward",
                format!(
                    "{} ↪ {}",
                    tr!("nav-trail"),
                    short(&p.next_link().map(history_title).unwrap_or_default(), 14)
                ),
                false,
                cx,
                |s, w, cx| s.paper.update(cx, |p, cx| p.forward_link(w, cx)),
            ))
        }
        if !active {
            if self.pages > 0 {
                bar = bar
                    .child(btn(
                        "nav-fallback",
                        tr!("v3-paper-contents"),
                        false,
                        cx,
                        |s, w, cx| s.choose_heading(w, cx),
                    ))
                    .child(label(tr!("nav-inactive")))
            }
            return bar;
        }
        bar = bar.child(div().flex_1());
        if nav.writing && !self.paper.read(cx).composing() && self.nav_live(cx) {
            let editor = self.source.read(cx);
            let end = editor.cursor();
            let text = editor.text();
            let start = text.floor_char_boundary(end.saturating_sub(15));
            let tail = text.slice(start..end).to_string();
            if let Some(prefix) =
                completion::prefix(&tail, tail.len()).filter(|_| editor.selected_range().is_empty())
            {
                for (i, r) in nav
                    .index
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| {
                        r.role == Role::Body && !r.key().is_empty() && r.title.starts_with(prefix)
                    })
                    .take(3)
                {
                    let snapshot = text.clone();
                    bar = bar.child(btn(
                        &format!("suggest{i}"),
                        short(&r.title, 14),
                        true,
                        cx,
                        move |s, w, cx| {
                            if ropey::extra::esoterica::ropes_are_instances(
                                &snapshot,
                                s.source.read(cx).text(),
                            ) && s.source.read(cx).cursor() == end
                            {
                                s.insert_nav(i, Format::Number, "", None, w, cx);
                            }
                        },
                    ));
                }
            }
        }
        if nav.writing {
            bar = bar.child(btn("nav-insert", tr!("nav-add"), false, cx, |s, w, cx| {
                s.show_nav(Pane::Insert, w, cx)
            }));
        }
        bar = bar
            .child(self.dock_options(cx))
            .child(self.dock_toggle(1, cx));
        bar
    }
}
