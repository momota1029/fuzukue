//! The two existing rails may display the browser, references or live app
//! editors. The editor and the two routes never share a selection or stack.
use super::*;
use crate::waypoints::{Columns, WorkspaceMark};
use fuzukue_v3::layout::source_labels;
use gpui_kit::{img, RenderImage};
use std::collections::VecDeque;

#[path = "browser.rs"]
mod browser;
#[path = "directions.rs"]
mod directions;
#[path = "history.rs"]
mod history;
#[path = "overview.rs"]
mod overview;
#[path = "peek.rs"]
mod peek;
#[path = "reader.rs"]
mod reader;

#[derive(Default, Clone)]
struct Roles {
    mode: String,
    titles: [String; 3],
}
fn find_node<'a>(nodes: &'a [Node], key: &str) -> Option<&'a Node> {
    for node in nodes {
        if matches!(node,Node::Editor{id,..} | Node::Button{id,..} if id==key) {
            return Some(node);
        }
        if let Some(r) = find_node(node.children(), key) {
            return Some(r);
        }
    }
    None
}
impl Roles {
    fn from_nodes(nodes: &[Node]) -> Option<Self> {
        let Node::Editor { value, .. } = find_node(nodes, "desk-labels")? else {
            return None;
        };
        let (mode, roles) = value.split_once('　')?;
        let titles: [String; 3] = roles
            .split('｜')
            .map(|s| short(s.trim(), 56))
            .collect::<Vec<_>>()
            .try_into()
            .ok()?;
        if mode.trim().is_empty() || titles.iter().any(String::is_empty) {
            return None;
        }
        Some(Self {
            mode: short(mode, 48),
            titles,
        })
    }
    fn key(&self, app: &str) -> String {
        format!("{app}/{}", self.mode)
    }
}

fn mode_action<'a>(
    nodes: &'a [Node],
    roles: &Roles,
    mark: &WorkspaceMark,
    app: &str,
) -> Option<&'a str> {
    let button = |key| match find_node(nodes, key)? {
        Node::Button { id, title } => Some((id.as_str(), title.as_str())),
        _ => None,
    };
    if roles.key(app) != mark.mode {
        return ["desk-mode-0", "desk-mode-1", "desk-mode-2", "desk-mode-3"]
            .into_iter()
            .filter_map(button)
            .find(|(_, name)| format!("{app}/{name}") == mark.mode)
            .map(|(id, _)| id);
    }
    let mut current = roles.titles.clone();
    current.sort();
    let mut goal = mark.roles.clone();
    goal.sort();
    if current != goal || goal[0] == goal[1] || goal[1] == goal[2] {
        return None;
    }
    let key = if roles.titles[0] != mark.roles[0] && roles.titles[1] == mark.roles[0] {
        "desk-swap-left"
    } else {
        "desk-swap-right"
    };
    button(key).map(|(id, _)| id)
}

#[derive(Default)]
struct Route {
    past: VecDeque<Visit>,
    at: Option<Visit>,
    future: Vec<Visit>,
}
impl Route {
    fn push(&mut self, v: Visit) {
        if self.at.as_ref().is_some_and(|a| a.same(&v)) {
            return;
        }
        if let Some(old) = self.at.replace(v) {
            self.past.push_back(old)
        }
        if self.past.len() > 128 {
            self.past.pop_front();
        }
        self.future.clear();
    }
    fn step(&mut self, next: bool) {
        if next {
            if let Some(v) = self.future.pop() {
                if let Some(old) = self.at.replace(v) {
                    self.past.push_back(old)
                }
            }
        } else if let Some(v) = self.past.pop_back() {
            if let Some(old) = self.at.replace(v) {
                self.future.push(old)
            }
        }
    }
}
struct Plate {
    revision: u64,
    page: usize,
    image: Option<Arc<RenderImage>>,
}
struct SearchReturn {
    list: Picker,
    filters: bool,
    work: bool,
    side: bool,
    visible: bool,
    native: bool,
    notes: bool,
    last: usize,
    follow: bool,
}
pub(crate) struct Dock {
    overview: crate::waypoints::OverviewState,
    overview_scroll: gpui_kit::ScrollHandle,
    overview_seen: std::cell::Cell<Option<usize>>,
    overview_selected: Option<usize>,
    overview_step: Option<(usize, String, String)>,
    overview_menu: u8,
    right: Right,
    comparison: Option<(String, Entity<reader::Detached>)>,
    comparing: Option<u64>,
    compared: Option<External>,
    correspondences: Vec<(usize, Site)>,
    linked: bool,
    last_pair: Option<usize>,
    foreground_tab: bool,
    see_changes: bool,
    undo_confirm: bool,
    details: bool,
    outline_here: bool,
    more_links: bool,
    mode: String,
    roles: Roles,
    columns: Columns,
    native: [bool; 2],
    last_side: usize,
    active: bool,
    menu: bool,
    routes: bool,
    unit: directions::Unit,
    units: bool,
    peek: peek::Peek,
    audit_open: bool,
    step_press: Option<(usize, Instant)>,
    paper_view: bool,
    surroundings: bool,
    graph: bool,
    journal_open: bool,
    narrow: bool,
    search_inline: bool,
    outline_scroll: gpui_kit::UniformListScrollHandle,
    last_heading: std::cell::Cell<Option<usize>>,
    query: Option<Entity<InputState>>,
    list: Picker,
    saved_list: Option<SearchReturn>,
    search: Option<(Picker, bool)>,
    search_scroll: gpui_kit::ScrollHandle,
    past: bool,
    review: bool,
    visits: std::collections::HashMap<usize, usize>,
    filters: bool,
    follow: bool,
    expanded: bool,
    collapsed: HashSet<usize>,
    opened: HashSet<usize>,
    extras: HashSet<usize>,
    work: bool,
    side_log: bool,
    route: Route,
    pinned: Option<Visit>,
    view_pin: bool,
    other: Option<External>,
    other_source: Option<Rc<RefCell<Scan>>>,
    restore_mode: Option<(WorkspaceMark, u64)>,
    restore_steps: u8,
    plate: Option<Plate>,
    page: Option<usize>,
    reveal: bool,
    pending_work: Option<WorkspaceMark>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Right {
    Overview,
    Related,
    Reader,
    Comments,
    Comparison,
}
impl Default for Dock {
    fn default() -> Self {
        Self {
            mode: String::new(),
            roles: Default::default(),
            columns: Default::default(),
            native: [false; 2],
            last_side: 0,
            active: false,
            menu: false,
            routes: false,
            unit: Default::default(),
            units: false,
            peek: Default::default(),
            audit_open: false,
            step_press: None,
            journal_open: false,
            comparison: None,
            comparing: None,
            compared: None,
            correspondences: vec![],
            linked: false,
            last_pair: None,
            foreground_tab: false,
            see_changes: false,
            undo_confirm: false,
            right: Right::Overview,
            overview: Default::default(),
            overview_seen: Default::default(),
            overview_scroll: gpui_kit::ScrollHandle::new(),
            overview_selected: None,
            overview_step: None,
            overview_menu: 0,
            details: false,
            outline_here: false,
            more_links: false,
            narrow: false,
            search_inline: false,
            paper_view: false,
            surroundings: false,
            graph: false,
            outline_scroll: Default::default(),
            last_heading: Default::default(),
            query: None,
            list: Picker::new(Pane::Trail, None),
            saved_list: None,
            search: None,
            search_scroll: gpui_kit::ScrollHandle::new(),
            past: false,
            review: false,
            visits: Default::default(),
            filters: false,
            follow: false,
            expanded: false,
            collapsed: Default::default(),
            opened: Default::default(),
            extras: Default::default(),
            work: false,
            side_log: false,
            route: Default::default(),
            pinned: None,
            view_pin: false,
            other: None,
            other_source: None,
            restore_mode: None,
            restore_steps: 0,
            plate: None,
            page: None,
            reveal: false,
            pending_work: None,
        }
    }
}
impl Dock {
    pub(in crate::view::finder) fn outline_state(&self) -> crate::waypoints::OverviewState {
        self.overview.clone()
    }
    pub(in crate::view::finder) fn restore_outline(
        &mut self,
        overview: crate::waypoints::OverviewState,
    ) {
        self.overview = overview;
        self.overview_selected = None;
        self.overview_step = None;
        self.overview_seen.set(None);
    }
    fn browser_state(&self, idx: &Index) -> crate::waypoints::BrowserState {
        let keys = |set: &HashSet<usize>| {
            let mut labels: Vec<_> = set
                .iter()
                .filter_map(|&i| idx.rows.get(i))
                .map(Row::key)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect();
            labels.sort();
            labels
        };
        let current = self.saved_list.as_ref().map_or(&self.list, |r| &r.list);
        let search = if self.saved_list.is_some() {
            Some((&self.list, self.filters))
        } else {
            self.search.as_ref().map(|(p, filters)| (p, *filters))
        };
        crate::waypoints::BrowserState {
            search: search.map(|(p, filters)| crate::waypoints::SavedSearch {
                query: p.query.clone(),
                kind: p.kind,
                position: p.position,
                period: p.period,
                scope: match p.scope {
                    Scope::Here => 0,
                    Scope::Tabs => 1,
                    Scope::Project => 2,
                },
                app: p.app.clone(),
                offset: p.offset,
                selected: p.selected,
                expanded: p.expanded,
                filters,
                scroll: f32::from(self.search_scroll.offset().y),
            }),
            overview: self.overview.clone(),
            right: match self.right {
                Right::Overview => "overview",
                Right::Reader => "reference",
                Right::Comments => "comments",
                _ => "related",
            }
            .into(),
            comparison: self.compared.as_ref().map(|e| {
                (
                    e.file.clone(),
                    e.app.clone(),
                    e.revision.to_string(),
                    e.offset,
                    e.kind,
                )
            }),
            collapsed: keys(&self.collapsed),
            opened: keys(&self.opened),
            extras: keys(&self.extras),
            expanded: self.expanded,
            query: current.query.clone(),
            kind: current.kind,
            position: current.position,
            period: current.period,
            list: match current.pane {
                Pane::Find => "index",
                Pane::Marks => "marks",
                Pane::Trail => "history",
                _ => "contents",
            }
            .into(),
            paper: self.paper_view,
            surroundings: self.surroundings,
            graph: self.graph,
        }
    }
    fn unfold(&mut self, idx: &Index, saved: &crate::waypoints::BrowserState) {
        let restore = |labels: &Vec<String>| {
            let keys: HashSet<_> = labels.iter().map(String::as_str).collect();
            idx.headings
                .iter()
                .copied()
                .filter(|&i| !idx.rows[i].key().is_empty() && keys.contains(idx.rows[i].key()))
                .collect::<HashSet<_>>()
        };
        self.overview = saved.overview.clone();
        self.overview_selected = None;
        self.overview_step = None;
        self.overview_seen.set(None);
        self.collapsed = restore(&saved.collapsed);
        self.opened = restore(&saved.opened);
        self.extras = restore(&saved.extras);
        self.expanded = saved.expanded;
        self.last_heading.set(None);
    }
    pub(crate) fn reload(&mut self) {
        self.mode.clear()
    }
    fn at(&self) -> Option<&Visit> {
        if self.view_pin {
            self.pinned.as_ref()
        } else if self.other.is_some() {
            None
        } else {
            self.route.at.as_ref()
        }
    }
    fn show(&mut self, side: usize) {
        self.columns.visible[side] = true;
        self.last_side = side;
        self.native[side] = false;
        self.columns.notes[side * 2] = false;
        if side == 1 {
            self.foreground_tab = false;
            self.journal_open = false;
            self.right = Right::Reader;
            self.details = false;
        }
    }
    fn pick_tab(&mut self, pane: Pane, at: Option<usize>) {
        if self.saved_list.take().is_some() {
            self.search = Some((self.list.clone(), self.filters));
        }
        self.past = false;
        self.list = Picker::new(pane, at);

        self.show(0);
        self.work = false;
        self.side_log = false;
        self.filters = false;
        self.follow = pane == Pane::Contents;
    }
    fn clear_page(&mut self, cx: &mut Cx) {
        if let Some(image) = self.plate.take().and_then(|p| p.image) {
            cx.defer(move |cx| cx.drop_image(image, None));
        }
    }
    fn shift(&mut self, forward: bool) {
        self.other = None;
        self.view_pin = false;
        self.page = None;
        self.reveal = false;
        self.route.step(forward)
    }
}

fn widths(columns: &Columns, window: f32, last: usize) -> [f32; 2] {
    let mut widths = [0.; 2];
    let mut space = (window - 430.).max(0.);
    for side in [last, 1 - last] {
        if !columns.visible[side] {
            continue;
        }
        let min = [180., 220.][side];
        if space < min {
            continue;
        }
        let reserve = if columns.visible[1 - side] && space >= 400. && widths[1 - side] == 0. {
            400. - min
        } else {
            0.
        };
        widths[side] = columns.widths[side].clamp(min, (space - reserve).clamp(min, 650.));
        space -= widths[side];
    }
    widths
}

impl Desk {
    pub(in crate::view::finder) fn display_columns(&self) -> &Columns {
        &self.navigator.dock.columns
    }
    pub(crate) fn ribbon_pinned(&self) -> bool {
        let d = &self.navigator.dock;
        d.view_pin || d.pinned.is_some() || d.journal_open
    }
    pub(crate) fn ribbon_reference(&mut self, cx: &mut Cx) {
        self.navigator.ribbon.reference ^= true;
        if self.navigator.ribbon.reference {
            self.navigator.dock.show(1)
        }
        cx.notify()
    }
    pub(crate) fn ribbon_searching(&self) -> bool {
        self.navigator.dock.saved_list.is_some()
    }
    pub(crate) fn columns_active(&self) -> bool {
        self.navigator.dock.active && !self.office.open
    }
    pub(crate) fn column_widths(&self, active: bool, w: &Window) -> (f32, f32) {
        if !active {
            return self.layout.fit(self.desk_width(w));
        }
        let d = &self.navigator.dock;
        let [a, b] = widths(&d.columns, self.desk_width(w), d.last_side);
        (a, b)
    }
    pub(crate) fn set_column_width(&mut self, side: usize, width: f32, finish: bool) {
        self.navigator.dock.columns.widths[side] = width;
        if finish {
            self.save_columns()
        }
    }
    fn save_columns(&mut self) {
        let nav = &mut self.navigator;
        if nav.dock.mode.is_empty() {
            return;
        }
        nav.ledger
            .columns
            .insert(nav.dock.mode.clone(), nav.dock.columns.clone());
        self.nav_save()
    }
    pub(crate) fn setup_dock(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.frame.screen.is_empty() && !self.navigator.dock.mode.is_empty() {
            return;
        }
        let width = self.desk_width(w);
        let roles = Roles::from_nodes(&self.frame.screen).unwrap_or_default();
        let key = roles.key(self.tab_app());
        let nav = &mut self.navigator;
        let d = &mut nav.dock;
        if d.mode != key {
            d.columns = nav.ledger.columns.get(&key).cloned().unwrap_or_else(|| {
                let [left, right] = match roles.mode.as_str() {
                    source_labels::METHOD => [0.33, 0.33],
                    source_labels::COMPARISON => [0.16, 0.42],
                    source_labels::PRACTICE => [0.16, 0.38],
                    source_labels::ILLUSTRATION
                    | source_labels::TALK
                    | source_labels::REHEARSAL => [0.18, 0.25],
                    _ => [0.19, 0.21],
                };
                Columns {
                    widths: [
                        (width * left).clamp(196., 550.),
                        (width * right).clamp(234., 640.),
                    ],
                    ..Default::default()
                }
            });
            d.unit = directions::Unit::load(&d.columns.step_unit);
            let start = match d.columns.start_pane.as_str() {
                "contents" => Pane::Contents,
                "index" => Pane::Find,
                _ => Pane::Trail,
            };
            if d.saved_list.is_none() {
                d.list = Picker::new(start, None);
                d.work = false;
                d.past = false;
                d.follow = start == Pane::Contents;
            }
            if d.roles.mode != roles.mode {
                d.right = Right::Overview
            }
            if d.columns.spread {
                d.right = Right::Reader
            }
            d.mode = key;
            d.native = [false; 2];
            d.menu = false;
        }
        d.roles = roles;
        if d.query.is_none() {
            let input = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("nav-query")));
            cx.subscribe_in(&input, w, |s, input, event, _, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let d = &mut s.navigator.dock;
                if d.query.as_ref().map(|a| a.entity_id()) != Some(input.entity_id()) {
                    return;
                }
                if d.saved_list.is_none() {
                    return;
                }
                let query = input.read(cx).value().to_string();
                if query == d.list.query {
                    return;
                }
                d.list.reset();
                d.search_scroll.set_offset(Default::default());
                d.list.query = query;
                d.follow = d.list.query.is_empty() && d.list.pane == Pane::Contents;
                cx.notify();
            })
            .detach();
            d.query = Some(input);
        }
    }
    pub(crate) fn prepare_columns(&mut self, w: &mut Window, cx: &mut Cx) -> bool {
        let active = !self.special()
            && !is_dialogue(&self.file)
            && self.archive.is_none()
            && self.article.is_none()
            && self.panes.paper()
            && !self.file.is_empty()
            && self.layout_error.is_none()
            && !self.navigator.index.rows.is_empty();
        self.navigator.dock.active = active;
        self.navigator.dock.narrow = f32::from(w.viewport_size().width) < 650.;
        if active {
            self.navigator.dock.search_inline = self.column_widths(true, w).0 == 0.;
            let previous = self.navigator.dock.mode.clone();
            self.setup_dock(w, cx);
            // set_value (restoration and some input methods) need not emit
            // an edit event. Reconcile before computing the candidate list.
            let d = &mut self.navigator.dock;
            if d.saved_list.is_some() {
                if let Some(q) = &d.query {
                    let value = q.read(cx).value();
                    if value.as_str() != d.list.query {
                        d.list.reset();
                        d.list.query = value.to_string();
                        d.search_scroll.set_offset(Default::default());
                    }
                }
            }
            self.follow_registered_pair(cx);
            let state = &self.navigator.dock.overview;
            self.paper.update(cx, |p, _| p.remember_outline(state));
            if previous != self.navigator.dock.mode {
                self.nav_configure(cx);
            }
            if !self.app_error.is_empty() {
                self.navigator.dock.restore_mode = None;
            }
            let ready = self
                .navigator
                .dock
                .restore_mode
                .as_ref()
                .is_some_and(|(_, rev)| *rev != self.frame.revision)
                && self.app_event.is_none()
                && self.app_reply.is_none()
                && !w.has_marked_text(cx);
            if ready {
                if let Some((mark, _)) = self.navigator.dock.restore_mode.take() {
                    if mark.body.app == self.tab_app() && mark.body.file == self.file {
                        self.apply_workspace(&mark, w, cx);
                        self.restore_selection(&mark, cx);
                    }
                }
            }
        }
        active
    }
    pub(crate) fn refresh_dock_index(&mut self, idx: &Arc<Index>, cx: &mut Cx) {
        if self.navigator.index.revision == idx.revision {
            return;
        }
        let d = &mut self.navigator.dock;
        d.clear_page(cx);
        d.peek.reset(cx);
        d.audit_open = false;
        d.linked = false;
        d.correspondences.clear();
        d.last_pair = None;
        d.page = None;
        d.reveal = false;
        let branches = d.browser_state(&self.navigator.index);
        d.unfold(idx, &branches);
        d.list.reset();
        d.visits.clear();
        if let Some((p, _)) = &mut d.search {
            p.reset();
            p.at = None;
            p.choices = None;
        }
        if let Some(before) = &mut d.saved_list {
            before.list.reset();
            before.list.at = None;
            before.list.choices = None;
        }
        d.list.at = None;
        d.list.choices = None;
        if matches!(d.list.pane, Pane::Uses | Pane::Related) {
            d.pick_tab(Pane::Trail, None);
        }
        // Visits retain only persistent addresses. Never reuse old row indices.
        for v in [&mut d.route.at, &mut d.pinned].into_iter().flatten() {
            if v.file != self.file {
                continue;
            }
            if let [i] = idx.resolve(v).as_slice() {
                *v = Visit::new(idx, *i, &v.file, &v.app, None);
            }
        }
    }
    pub(crate) fn open_changes(&mut self) {
        let d = &mut self.navigator.dock;
        d.foreground_tab = false;
        d.see_changes = true;
        d.undo_confirm = false;
    }
    pub(crate) fn open_comments(&mut self, cx: &mut Cx) {
        self.navigator.ribbon.reference = true;
        self.inbox = "@comments".into();
        let d = &mut self.navigator.dock;
        d.show(1);
        d.right = Right::Comments;
        cx.notify();
    }
    pub(crate) fn show_reading_note(&mut self, cx: &mut Cx) {
        let d = &mut self.navigator.dock;
        d.show(1);
        d.journal_open = true;
        d.columns.spread = false;
        cx.notify();
    }
    pub(in crate::view::finder) fn note_external(&self) -> Option<&External> {
        let d = &self.navigator.dock;
        d.other
            .as_ref()
            .filter(|_| !d.view_pin && !d.columns.spread)
    }
    pub(crate) fn note_reference(&self) -> Option<Visit> {
        self.navigator.dock.at().cloned()
    }
    pub(crate) fn release_reference(&mut self, cx: &mut Cx) {
        self.navigator.dock.clear_page(cx)
    }
    pub(crate) fn capture_workspace(&mut self, explicit: bool, cx: &Cx) {
        let Some(i) = self
            .nav_here(cx)
            .or(self.navigator.current)
            .or_else(|| self.navigator.index.headings.first().copied())
        else {
            return;
        };
        if !self.nav_live(cx) || self.navigator.index.rows.get(i).is_none() {
            return;
        }
        let body = self.nav_visit(i, cx);
        let nav = &mut self.navigator;
        let d = &nav.dock;
        if !explicit && nav.ledger.paused {
            return;
        }
        let mark = WorkspaceMark {
            mode: d.mode.clone(),
            browser: d.browser_state(&nav.index),
            layout: d.columns.clone(),
            body,
            selection: nav.writing.then(|| self.source.read(cx).selected_range()),
            show_pin: d.view_pin,
            roles: d.roles.titles.clone(),
            native: d.native,
            reference: d.route.at.clone(),
            pinned: d.pinned.clone(),
            writing: nav.writing,
        };
        let items = if explicit {
            &mut nav.ledger.work
        } else {
            &mut nav.ledger.recent
        };
        if !explicit {
            items.retain(|v| {
                !(v.body.app == mark.body.app
                    && v.body.file == mark.body.file
                    && v.mode == mark.mode)
            });
            if items.len() >= 64 {
                items.remove(0);
            }
        }
        items.push(mark);
        if explicit {
            self.nav_save();
        }
    }
    fn restore_work(&mut self, mark: WorkspaceMark, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        self.navigator.dock.restore_steps = 0;
        self.navigator.dock.restore_mode = None;
        if mark.body.app != self.tab_app() || mark.body.file != self.file {
            self.nav_open(Destination::Saved(mark.body.clone()), w, cx);
            if self.file == mark.body.file && self.tab_app() == mark.body.app {
                self.navigator.dock.pending_work = Some(mark);
            }
            return;
        }
        self.arrive_nav(Destination::Saved(mark.body.clone()), w, cx);
        self.apply_workspace(&mark, w, cx);
        self.restore_selection(&mark, cx);
    }
    pub(crate) fn apply_workspace(&mut self, mark: &WorkspaceMark, w: &mut Window, cx: &mut Cx) {
        if !self.nav_live(cx) || self.navigator.index.resolve(&mark.body).len() != 1 {
            return;
        }
        // Restore only registered mode and swap buttons after an explicit
        // workspace selection. Never replay text edits or arbitrary commands.
        let d = &self.navigator.dock;
        if d.mode != mark.mode || (!mark.roles[0].is_empty() && d.roles.titles != mark.roles) {
            // One mode switch and at most three adjacent swaps. Stop if
            // an older application ignores an action or changes its contract.
            if d.restore_steps >= 5 {
                self.status = tr!("nav-stale").into();
                return;
            }
            self.navigator.dock.restore_steps += 1;
            let action = mode_action(
                &self.frame.screen,
                &self.navigator.dock.roles,
                mark,
                self.tab_app(),
            );
            if let Some(id) = action.filter(|_| {
                self.app_event.is_none()
                    && self.app_reply.is_none()
                    && self.app_error.is_empty()
                    && self.vm.is_some()
                    && self.app_dirty(cx).is_none()
            }) {
                self.navigator.dock.restore_mode = Some((mark.clone(), self.frame.revision));
                self.app_event = Some(json!({"op":"click","id":id,"revision":self.frame.revision}));
            } else if self.frame.screen.is_empty() && !mark.roles[0].is_empty() {
                self.navigator.dock.restore_mode = Some((mark.clone(), self.frame.revision));
            } else {
                self.status = format!("{} · {}", tr!("nav-switch"), mark.mode);
            }
            return;
        }
        let d = &mut self.navigator.dock;
        let state = &mark.browser;
        d.unfold(&self.navigator.index, state);
        d.work = false;
        d.list = Picker::new(
            match state.list.as_str() {
                "index" => Pane::Find,
                "history" => Pane::Trail,
                "marks" => Pane::Marks,
                _ => Pane::Contents,
            },
            None,
        );
        d.list.query = state.query.clone();
        d.list.kind = state.kind;
        d.list.position = state.position.min(4);
        d.list.period = state.period.min(5);
        d.follow = d.list.pane == Pane::Contents && d.list.query.is_empty();
        if let Some(field) = &d.query {
            field.update(cx, |e, cx| e.set_value(state.query.clone(), w, cx));
        }
        d.paper_view = state.paper;
        d.surroundings = state.surroundings;
        d.graph = state.graph;
        d.columns = mark.layout.clone();
        d.unit = directions::Unit::load(&d.columns.step_unit);
        d.saved_list = None;
        d.past = d.list.pane == Pane::Marks;
        if !d.list.query.is_empty() {
            d.search = Some((d.list.clone(), false));
            d.list = Picker::new(Pane::Trail, None);
        }
        if let Some(q) = &state.search {
            let mut p = Picker::new(Pane::Find, None);
            p.query = q.query.clone();
            p.kind = q.kind;
            p.position = q.position.min(4);
            p.period = q.period.min(5);
            p.scope = match q.scope {
                1 => Scope::Tabs,
                2 => Scope::Project,
                _ => Scope::Here,
            };
            p.app = q.app.clone();
            if mark.body.revision == self.navigator.index.revision {
                p.offset = q.offset.min(1_000_000);
                p.selected = q.selected.min(LIMIT - 1);
                p.expanded = q.expanded;
                d.search_scroll
                    .set_offset(gpui_kit::point(px(0.), px(q.scroll.clamp(-1_000_000., 0.))));
            }
            d.search = Some((p, q.filters));
        }
        d.native = mark.native;
        d.view_pin = false;
        d.other = None;
        d.page = None;
        d.reveal = false;
        d.pinned = mark.pinned.clone();
        d.view_pin = mark.show_pin && d.pinned.is_some();
        d.route = Route {
            at: mark.reference.clone(),
            ..Default::default()
        };
        d.right = match state.right.as_str() {
            "overview" => Right::Overview,
            "comments" => Right::Comments,
            "related" => Right::Related,
            _ if d.route.at.is_some() || d.view_pin || d.columns.spread => Right::Reader,
            _ => Right::Related,
        };
        if d.comparison.is_none() {
            d.compared = state
                .comparison
                .as_ref()
                .filter(|(file, _, hash, _, _)| file.ends_with(".yu") && hash.len() == 64)
                .map(|(file, app, rev, offset, kind)| External {
                    file: file.clone(),
                    app: app.clone(),
                    revision: Arc::new(rev.clone()),
                    offset: *offset,
                    kind: *kind,
                    title: fuzukue_v3::leaf(file).into(),
                    context: String::new(),
                    search: String::new(),
                });
        }
        self.navigator.writing = mark.writing;
        self.nav_configure(cx);
        self.save_columns();
    }
    pub(crate) fn restore_selection(&mut self, mark: &WorkspaceMark, cx: &mut Cx) {
        if mark.mode != self.navigator.dock.mode
            || !mark.writing
            || mark.body.app != self.tab_app()
            || mark.body.file != self.file
            || mark.body.revision != self.navigator.index.revision
            || !self.nav_live(cx)
        {
            return;
        }
        if let Some(selection) = &mark.selection {
            let code = self.source.read(cx).text().to_string();
            if code.get(selection.clone()).is_some() {
                self.source
                    .update(cx, |e, cx| e.set_selected_range(selection.clone(), cx));
            }
        }
    }
    pub(crate) fn restore_pending_work(
        &mut self,
        w: &mut Window,
        cx: &mut Cx,
    ) -> Option<WorkspaceMark> {
        let mark = self.navigator.dock.pending_work.take()?;
        if mark.body.app != self.tab_app() || mark.body.file != self.file {
            return None;
        }
        self.apply_workspace(&mark, w, cx);
        Some(mark)
    }
    #[cfg(test)]
    pub(crate) fn test_split(&mut self, visible: [bool; 2], cx: &mut Cx) {
        let d = &mut self.navigator.dock;
        d.columns.visible = visible;
        d.columns.beside = true;
        self.nav_configure(cx);
        cx.notify();
    }
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn test_search(&self) -> bool {
        self.navigator.dock.saved_list.is_some()
    }
    #[cfg(test)]
    pub(crate) fn test_reference(&self) -> Option<Site> {
        self.navigator.dock.at().map(|v| v.site)
    }
    pub(in crate::view::finder) fn toggle_column(
        &mut self,
        side: usize,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let width = self.desk_width(w);
        let d = &mut self.navigator.dock;
        let actual = widths(&d.columns, width, d.last_side);
        if actual[side] == 0. && f32::from(w.viewport_size().width) < [610., 650.][side] {
            self.show_nav(
                if side == 0 {
                    Pane::Trail
                } else {
                    Pane::Related
                },
                w,
                cx,
            );
            return;
        }
        if actual[side] > 0. && !d.native[side] && !d.columns.notes[2 * side] {
            d.columns.visible[side] = false;
        } else {
            d.show(side);
        }
        self.save_columns();
    }
    fn destination_title(idx: &Index, k: usize) -> String {
        let title = idx.topic(k);
        if idx.rows[k].kind == Kind::Heading && idx.rows[k].level == 1 {
            let number = title.split_whitespace().next().unwrap_or_default();
            if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()) {
                let chapter = tr!("nav-chapter-n", number = number.to_owned());
                return title.replacen(number, &chapter, 1);
            }
        }
        title
    }
    fn location_button(&self, k: usize, id: &str, cx: &Cx) -> AnyElement {
        let idx = self.navigator.index.clone();
        let hover = idx.clone();
        let title = Self::destination_title(&idx, k);
        let site = idx.rows[k].site;
        div()
            .id(id.to_owned())
            .min_w_0()
            .truncate()
            .px_1()
            .cursor_pointer()
            .text_color(rgb(GREEN))
            .hover(|d| d.bg(rgb(SOFT)))
            .child(title)
            .on_hover(cx.listener(move |s, over: &bool, w, cx| {
                if Arc::ptr_eq(&hover, &s.navigator.index) {
                    s.peek_hover(k, None, *over, w, cx)
                }
            }))
            .on_click(cx.listener(move |s, _, w, cx| {
                if Arc::ptr_eq(&idx, &s.navigator.index) {
                    if w.modifiers().shift {
                        s.open_alongside(site, w, cx)
                    } else {
                        s.navigate_to(None, site, w, cx)
                    }
                }
            }))
            .into_any_element()
    }
    pub(crate) fn dock_location(&self, cx: &Cx) -> AnyElement {
        let idx = &self.navigator.index;
        let mut path = h_flex()
            .id("dock-location")
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .text_size(px(13.));
        // The full path can include a numbered paragraph or an entire
        // theorem. Keep those in the contents pane, even on wide screens.
        if let Some(k) = self.nav_here(cx).and_then(|i| toolbar_heading(idx, i)) {
            path = path.child(
                h_flex()
                    .min_w_0()
                    .max_w(px(280.))
                    .overflow_hidden()
                    .child(self.location_button(k, "compact-chapter", cx)),
            );
        } else {
            path = path.child(
                div()
                    .min_w_0()
                    .truncate()
                    .id("all-contents")
                    .cursor_pointer()
                    .child(tr!("v3-paper-contents"))
                    .on_click(cx.listener(|s, _, w, cx| s.show_nav(Pane::Contents, w, cx))),
            );
        }
        path.child(btn("within", "▾", false, cx, |s, w, cx| {
            s.show_nav(Pane::Contents, w, cx)
        }))
        .into_any_element()
    }
    fn related(&self, cx: &Cx) -> AnyElement {
        let idx = &self.navigator.index;
        let mut list = v_flex()
            .id("related-here")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .gap_2();
        let Some(i) = self.nav_here(cx) else {
            return list.into_any_element();
        };
        let i = idx.paragraph(i);
        let r = &idx.rows[i];
        let title = if r.kind == Kind::Text {
            idx.section_name(i)
        } else {
            idx.topic(i)
        };
        list = list.child(div().font_semibold().text_color(rgb(GREEN)).child(title));
        let mut links = idx.peers(i).to_vec();
        for j in idx.targets(i) {
            if !links.contains(&j) {
                links.push(j)
            }
        }

        let all = self.navigator.dock.more_links;
        links.retain(|k| !idx.hidden.contains(k));
        if links.is_empty() {
            list = list.child(label(tr!("nav-no-links")).whitespace_normal())
        } else {
            list = list.child(btn(
                "related-all",
                format!(
                    "{} {} · {}",
                    if all { "⌄" } else { "›" },
                    tr!("nav-outgoing"),
                    links.len()
                ),
                all,
                cx,
                |s, _, _| s.navigator.dock.more_links ^= true,
            ))
        }
        for &j in links.iter().take(if all { links.len() } else { 0 }) {
            let site = idx.rows[j].site;
            list = list.child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(self.location_button(j, &format!("related-{j}"), cx))
                            .child(label(idx.short_section(j))),
                    )
                    .child(btn(
                        &format!("related-side-{j}"),
                        "◫",
                        false,
                        cx,
                        move |s, w, cx| s.open_alongside(site, w, cx),
                    )),
            );
        }
        let target = idx.claim(i).unwrap_or(i);
        let uses = idx
            .uses(target)
            .filter(|k| !idx.hidden.contains(k) && Some(*k) != self.navigator.origin)
            .count();
        if uses > 0 {
            list = list.child(btn(
                "related-uses",
                format!("› {}  {uses}", tr!("nav-uses")),
                false,
                cx,
                move |s, w, cx| s.show_uses(target, w, cx),
            ))
        }
        list.child(btn(
            "open-records",
            format!("› {}", tr!("nav-records")),
            false,
            cx,
            |s, _, cx| s.show_reading_note(cx),
        ))
        .into_any_element()
    }
    fn style_menu(&self, cx: &Cx) -> AnyElement {
        let c = &self.navigator.dock.columns;
        let mut bar = h_flex().flex_none().flex_wrap().p_1().gap_1();
        for (j, t) in [
            tr!("nav-normal"),
            tr!("nav-math-book"),
            tr!("nav-article"),
            tr!("nav-study"),
            tr!("nav-checking"),
            tr!("nav-focus"),
            tr!("nav-mono"),
            tr!("nav-verbatim"),
        ]
        .into_iter()
        .enumerate()
        {
            bar = bar.child(btn(
                &format!("style-{j}"),
                t,
                c.style == j as u8,
                cx,
                move |s, _, cx| {
                    let d = &mut s.navigator.dock;
                    let c = &mut d.columns;
                    c.style = j as u8;
                    c.sketch_only = false;
                    c.hide_proofs = j == 3;
                    c.hide_answers = j == 3;
                    c.hide_clues = j == 3;
                    c.review_answers = false;
                    c.hide_marks = j == 7;
                    c.detail = match j {
                        1 | 4 => 3,
                        2 | 5 => 1,
                        7 => 0,
                        _ => 2,
                    };
                    if j == 5 {
                        c.visible = [false; 2]
                    }
                    if j == 4 {
                        d.show(1);
                        d.right = Right::Comments;
                    }
                    s.save_columns();
                    s.nav_configure(cx)
                },
            ));
        }
        bar = bar.child(label(tr!("nav-where")));
        for (j, t) in [
            tr!("nav-verbatim"),
            tr!("nav-minimal"),
            tr!("nav-normal"),
            tr!("nav-expanded"),
        ]
        .into_iter()
        .enumerate()
        {
            bar = bar.child(btn(
                &format!("detail-{j}"),
                t,
                c.detail == j as u8,
                cx,
                move |s, _, cx| {
                    s.navigator.dock.columns.detail = j as u8;
                    s.save_columns();
                    s.nav_configure(cx)
                },
            ));
        }
        for (j, t, b) in [
            (0, tr!("nav-indicators"), !c.hide_marks),
            (1, tr!("nav-proof"), c.hide_proofs),
            (2, tr!("nav-answer-kind"), c.hide_answers),
        ] {
            bar = bar.child(btn(
                &format!("mask-{j}"),
                if j > 0 {
                    format!("{} · {t}", tr!("nav-mask"))
                } else {
                    t.into()
                },
                b,
                cx,
                move |s, _, cx| {
                    let c = &mut s.navigator.dock.columns;
                    match j {
                        0 => c.hide_marks ^= true,
                        1 => {
                            c.sketch_only = false;
                            c.hide_proofs ^= true
                        }
                        _ => {
                            c.hide_answers ^= true;
                            c.review_answers = false;
                        }
                    }
                    s.save_columns();
                    s.nav_configure(cx)
                },
            ));
        }
        bar.child(self.peek_controls(cx)).into_any_element()
    }
    pub(in crate::view::finder) fn layout_options(&mut self) {
        self.navigator.dock.menu ^= true;
    }
    pub(in crate::view::finder) fn local_history(&mut self) {
        self.navigator.dock.routes ^= true;
    }
    pub(in crate::view::finder) fn local_outline(&mut self) {
        self.navigator.dock.outline_here ^= true;
    }
    fn draft(&self, i: usize, _cx: &Cx) -> Option<AnyElement> {
        let key = ["desk-left", "desk-center", "desk-right"][i];
        let field = self.app_inputs.get(key)?;
        Some(
            v_flex()
                .size_full()
                .min_h_0()
                .p_2()
                .gap_2()
                .child(label(self.navigator.dock.roles.titles[i].clone()))
                .child(
                    div().flex_1().min_h_0().child(
                        Editor::new(field)
                            .w_full()
                            .h_full()
                            .bordered(false)
                            .aria_label(key),
                    ),
                )
                .into_any_element(),
        )
    }
    pub(crate) fn reveal_body(&mut self) {
        let d = &mut self.navigator.dock;
        d.columns.notes[1] = false;
        d.foreground_tab = false;
        d.outline_here = false;
        d.routes = false;
    }
    pub(crate) fn dock_center(&self, canvas: AnyElement, cx: &Cx) -> AnyElement {
        let d = &self.navigator.dock;
        if !d.active {
            return canvas;
        }
        let mut body = v_flex().flex_1().min_h_0().w_full();
        if d.saved_list.is_some() && d.search_inline {
            body = body.child(div().h(px(220.)).child(self.browser(cx)));
        } else if d.journal_open && d.columns.visible[1] && d.narrow {
            body = body.child(div().h(px(248.)).child(self.journal_panel(cx)));
        }
        if d.saved_list.is_none()
            && d.right == Right::Comments
            && d.columns.visible[1]
            && d.narrow
            && !d.journal_open
        {
            body = body.child(div().h(px(240.)).child(self.comment_panel(cx)));
        }
        if d.outline_here {
            let mut list = v_flex()
                .id("within-section")
                .max_h(px(205.))
                .overflow_y_scroll()
                .p_1();
            list = list.child(btn("close-local", tr!("v3-close"), false, cx, |s, _, _| {
                s.local_outline()
            }));
            let idx = &self.navigator.index;
            if let Some(i) = self.nav_here(cx).and_then(|i| idx.major_heading(i)) {
                let level = idx.rows[i].level;
                for (k, r) in idx.rows.iter().enumerate().skip(i) {
                    if k != i && r.role == Role::Body && r.kind == Kind::Heading && r.level <= level
                    {
                        break;
                    }
                    if r.role == Role::Body && r.kind != Kind::Text {
                        list = list.child(self.location_button(k, &format!("local-{k}"), cx));
                    }
                }
            }
            body = body.child(list);
        }
        if d.foreground_tab && d.comparison.is_some() {
            return self.full_comparison(true, cx);
        }
        if d.see_changes {
            body = body.child(self.change_panel(cx));
        }
        if d.routes {
            let mut trail = v_flex()
                .id("back-list")
                .max_h(px(186.))
                .overflow_y_scroll()
                .p_1();
            trail = trail.child(btn(
                "close-history",
                tr!("v3-close"),
                false,
                cx,
                |s, _, _| s.local_history(),
            ));
            let steps: Vec<_> = self.paper.read(cx).steps_back().collect();
            for (j, site) in steps.iter().enumerate() {
                let idx = &self.navigator.index;
                let title = idx
                    .nearest(*site)
                    .map(|i| {
                        idx.hint(idx.paragraph(i))
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_owned()
                    })
                    .unwrap_or_default();
                let edition = idx.clone();
                let site = *site;
                let label = if j + 1 == steps.len() {
                    tr!("nav-first-step")
                } else {
                    ""
                };
                trail = trail.child(btn(
                    &format!("step-{j}"),
                    format!("{label}  p.{}  {}", site.page + 1, short(&title, 48)),
                    false,
                    cx,
                    move |s, w, cx| {
                        if Arc::ptr_eq(&edition, &s.navigator.index)
                            && s.paper.read(cx).steps_back().nth(j) == Some(site)
                            && !w.has_marked_text(cx)
                        {
                            s.reveal_body();
                            s.paper.update(cx, |p, cx| p.retrace(j + 1, w, cx));
                        }
                    },
                ));
            }
            body = body.child(trail);
        }
        if d.menu {
            let mut bar = h_flex()
                .w_full()
                .flex_none()
                .flex_wrap()
                .px_2()
                .py_1()
                .gap_1()
                .bg(rgb(SOFT));
            bar = bar.child(btn("close-layout", "×", false, cx, |s, _, _| {
                s.layout_options()
            }));
            for (key, title, vis) in [
                ("one", tr!("nav-only"), [false, false]),
                ("left", tr!("nav-left"), [true, false]),
                ("right", tr!("nav-right"), [false, true]),
                ("three", tr!("nav-three"), [true, true]),
            ] {
                bar = bar.child(btn(
                    &format!("cols-{key}"),
                    title,
                    d.columns.visible == vis,
                    cx,
                    move |s, _, _| {
                        let d = &mut s.navigator.dock;
                        d.columns.visible = vis;
                        d.menu = false;
                        s.save_columns();
                    },
                ));
            }
            bar = bar
                .child(btn(
                    "dock-journal",
                    tr!("nav-records"),
                    d.journal_open,
                    cx,
                    |s, w, cx| {
                        if !w.has_marked_text(cx) {
                            s.show_reading_note(cx);
                            s.navigator.dock.menu = false;
                        }
                    },
                ))
                .child(btn(
                    "dock-work",
                    tr!("nav-save-work"),
                    false,
                    cx,
                    |s, _, cx| s.capture_workspace(true, cx),
                ))
                .child(btn(
                    "dock-advanced",
                    tr!("nav-more"),
                    false,
                    cx,
                    |s, w, cx| s.show_nav(Pane::Find, w, cx),
                ));
            if !d.roles.mode.is_empty() {
                bar = bar.child(btn(
                    "desk-drafts",
                    format!("{} · {}", d.roles.mode, tr!("nav-note")),
                    d.columns.notes[1],
                    cx,
                    |s, w, cx| {
                        if w.has_marked_text(cx) || s.paper.read(cx).composing() {
                            return;
                        }
                        let d = &mut s.navigator.dock;
                        d.native = [false; 2];
                        d.columns.visible = [true; 2];
                        d.columns.notes = [!d.columns.notes[1]; 3];
                        s.save_columns();
                    },
                ));
                for id in [
                    "desk-mode-0",
                    "desk-mode-1",
                    "desk-mode-2",
                    "desk-mode-3",
                    "desk-swap-left",
                    "desk-swap-right",
                ] {
                    if !d.native[1] {
                        if let Some(node) = find_node(&self.frame.screen, id) {
                            bar = bar.child(self.node(node, cx));
                        }
                    }
                }
            }
            bar = bar
                .child(btn(
                    "layout-inbox",
                    tr!("nav-inbox"),
                    d.native[1],
                    cx,
                    |s, _, _| {
                        let d = &mut s.navigator.dock;
                        d.show(1);
                        d.native[1] = true;
                        d.menu = false;
                    },
                ))
                .child(btn(
                    "layout-files",
                    tr!("nav-files"),
                    d.native[0],
                    cx,
                    |s, _, _| {
                        let d = &mut s.navigator.dock;
                        d.show(0);
                        d.native[0] = true;
                        d.menu = false;
                    },
                ));
            if self.previous_source.is_some() {
                bar = bar
                    .child(btn(
                        "prior",
                        tr!("nav-previous-edition"),
                        false,
                        cx,
                        |s, w, cx| s.compare_document(None, false, w, cx),
                    ))
                    .child(btn(
                        "changes",
                        tr!("nav-old-diff"),
                        d.see_changes,
                        cx,
                        |s, _, _| {
                            let d = &mut s.navigator.dock;
                            d.see_changes ^= true;
                            d.menu = false;
                            d.undo_confirm = false;
                        },
                    ));
            }
            if d.comparison.is_some() {
                bar = bar.child(btn(
                    "compare-again",
                    tr!("nav-pin-compare"),
                    false,
                    cx,
                    |s, _, _| {
                        let d = &mut s.navigator.dock;
                        d.show(1);
                        d.right = Right::Comparison;
                        d.menu = false;
                    },
                ));
            }
            if let Some(e) = d.compared.clone().filter(|_| d.comparison.is_none()) {
                bar = bar.child(btn(
                    "restore-comparison",
                    format!(
                        "{} · {}",
                        tr!("nav-compare-text"),
                        fuzukue_v3::leaf(&e.file)
                    ),
                    false,
                    cx,
                    move |s, w, cx| s.compare_document(Some(e.clone()), false, w, cx),
                ));
            }
            body = body.child(bar).child(self.style_menu(cx));
        }
        if d.columns.notes[1] && !d.native[1] {
            if let Some(note) = self.draft(1, cx) {
                return body
                    .child(btn(
                        "back-paper",
                        tr!("nav-preview-page"),
                        true,
                        cx,
                        |s, _, _| {
                            s.navigator.dock.columns.notes[1] = false;
                            s.save_columns()
                        },
                    ))
                    .child(div().flex_1().min_h_0().child(note))
                    .into_any_element();
            }
        }
        body.child(canvas)
            .when(
                !d.menu && !d.outline_here && !d.routes && !d.see_changes,
                |b| b.children(self.directions(true, cx)),
            )
            .into_any_element()
    }
    pub(crate) fn dock_side(
        &self,
        side: usize,
        width: f32,
        w: &mut Window,
        cx: &mut Cx,
    ) -> AnyElement {
        let d = &self.navigator.dock;
        let left = side == 0;
        let mut tabs = h_flex().w_full().flex_none().flex_wrap().p_1();
        if !left {
            for (k, tab, t) in [
                (3, Right::Overview, tr!("outline-tab").to_string()),
                (0, Right::Related, tr!("nav-related").to_string()),
                (1, Right::Reader, tr!("nav-side").to_string()),
                (
                    2,
                    Right::Comments,
                    format!("{} {}", tr!("v3-comments"), self.comment_count()),
                ),
            ] {
                tabs = tabs.child(btn(
                    &format!("right-{k}"),
                    t,
                    d.right == tab && !d.journal_open && !d.native[1] && !d.columns.notes[2],
                    cx,
                    move |s, w, cx| {
                        if w.has_marked_text(cx) {
                            return;
                        }
                        let d = &mut s.navigator.dock;
                        if tab == Right::Reader
                            && d.at().is_none()
                            && d.other.is_none()
                            && !d.columns.spread
                        {
                            if let Some(i) = s.nav_here(cx) {
                                s.side_open(s.navigator.index.paragraph(i), cx);
                                return;
                            }
                        }
                        let d = &mut s.navigator.dock;
                        d.show(1);
                        d.right = tab;
                        s.save_columns()
                    },
                ));
            }
        } else if d.native[0] || d.columns.notes[0] {
            tabs = tabs.child(btn(
                "back-outline",
                tr!("v3-paper-contents"),
                false,
                cx,
                |s, _, _| {
                    s.navigator.dock.show(0);
                    s.save_columns()
                },
            ));
        }
        let contents = if d.native[side] {
            if left {
                self.rail(width, cx)
            } else {
                self.inbox(width, w, cx)
            }
        } else if let Some(note) = d.columns.notes[2 * side]
            .then(|| self.draft(2 * side, cx))
            .flatten()
        {
            note
        } else if !left
            && d.journal_open
            && (d.columns.hide_proofs || d.columns.hide_answers || d.columns.hide_clues)
        {
            label(tr!("outline-private"))
                .whitespace_normal()
                .into_any_element()
        } else if !left && d.journal_open {
            self.journal_panel(cx)
        } else if left {
            self.browser(cx)
        } else {
            match d.right {
                Right::Overview => self.overview_panel(cx),
                Right::Comments => self.comment_panel(cx),
                Right::Related => self.related(cx),
                Right::Reader => self.reader(width, cx),
                Right::Comparison => self.full_comparison(false, cx),
            }
        };
        v_flex()
            .h_full()
            .w(px(width))
            .flex_none()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(PAPER))
            .when(left, |p| p.border_r_1())
            .when(!left, |p| p.border_l_1())
            .border_color(rgb(LINE))
            .child(tabs)
            .child(line())
            .child(div().flex_1().min_h_0().w_full().child(contents))
            .into_any_element()
    }
}

fn toolbar_heading(index: &Index, here: usize) -> Option<usize> {
    index
        .path(here, false)
        .into_iter()
        .find(|&k| index.rows[k].kind == Kind::Heading)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn index() -> Index {
        let site = |n: usize| json!({"page":n,"left":7,"right":80,"top":40,"bottom":52});
        let part=serde_json::from_value(json!({"targets":[
           {"id":1,"level":1,"sites":[site(1)],"labels":["abc"],"title":"3.1　観察","contents":[{"site":site(0)},{"site":site(0)}],"uses":[]},
           {"id":2,"level":2,"sites":[site(2)],"labels":["next"],"title":"13.10　記録","contents":[],"uses":[]},
           {"id":3,"level":2,"sites":[site(3)],"labels":["later"],"title":"3.2　解答","contents":[],"uses":[]}
        ]})).unwrap();
        Index::new(vec![part], "rev".into(), 4, 500., 700.)
    }
    #[test]
    fn toolbar_shows_one_chapter_even_inside_a_section() {
        let idx = index();
        let chapter = idx.headings[0];
        assert_eq!(toolbar_heading(&idx, chapter), Some(chapter));
        assert_eq!(toolbar_heading(&idx, idx.headings[1]), Some(chapter));
    }
    #[test]
    fn layouts_keep_the_body_readable_and_restore_original_widths() {
        for rails in [[false, false], [true, false], [false, true], [true, true]] {
            let cols = Columns {
                visible: rails,
                widths: [300., 320.],
                ..Default::default()
            };
            let wide = widths(&cols, 1450., 0);
            for last in [0, 1] {
                for window in [380., 600., 720., 810., 830., 950., 1260.] {
                    let [l, r] = widths(&cols, window, last);
                    assert!(l + r <= f32::max(window - 430., 0.));
                    assert_eq!(wide, widths(&cols, 1450., last));
                }
            }
            assert_eq!(
                wide,
                [
                    if rails[0] { 300. } else { 0. },
                    if rails[1] { 320. } else { 0. }
                ]
            );
        }
    }
    #[test]
    fn repeated_outlines_show_names_and_numeric_search_ranks_whole_numbers() {
        let idx = index();
        assert!(idx.rows[0].title.contains("3.1") && idx.rows[0].title.contains("観察"));
        assert_ne!(idx.rows[0].title, idx.rows[1].title);
        assert!(idx.rows[2].rank(&["3.1"]) < idx.rows[3].rank(&["3.1"]));
        assert!(idx.rows[4].concealed());
        let mut v = Visit::new(&idx, 0, "m.yu", "book", None);
        v.revision.clear();
        assert_eq!(idx.resolve(&v), vec![0, 1]);
    }
    #[test]
    fn workspace_replays_only_matching_controls_in_a_bounded_permutation() {
        let nodes: Vec<Node> = serde_json::from_value(json!([
            {"kind":"button","id":"desk-mode-1","title":"比較"},
            {"kind":"button","id":"desk-swap-left","title":"Left"},
            {"kind":"button","id":"desk-swap-right","title":"Right"}
        ]))
        .unwrap();
        let m = WorkspaceMark {
            mode: "book/比較".into(),
            browser: Default::default(),
            roles: ["A".into(), "B".into(), "C".into()],
            selection: None,
            show_pin: false,
            native: [false; 2],
            layout: Columns::default(),
            body: Visit::new(&index(), 2, "sample.yu", "book", None),
            reference: None,
            pinned: None,
            writing: false,
        };
        let mut roles = Roles::default();
        assert_eq!(mode_action(&nodes, &roles, &m, "book"), Some("desk-mode-1"));
        assert_eq!(mode_action(&nodes, &roles, &m, "reading"), None);
        roles.mode = "比較".into();
        for order in [
            [0, 1, 2],
            [1, 0, 2],
            [2, 0, 1],
            [2, 1, 0],
            [1, 2, 0],
            [0, 2, 1],
        ] {
            roles.titles = order.map(|j| m.roles[j].clone());
            for _ in 0..3 {
                if roles.titles == m.roles {
                    break;
                }
                match mode_action(&nodes, &roles, &m, "book") {
                    Some("desk-swap-left") => roles.titles.swap(0, 1),
                    Some("desk-swap-right") => roles.titles.swap(1, 2),
                    _ => panic!(),
                }
            }
            assert_eq!(roles.titles, m.roles);
        }
        roles.titles[1] = "unknown".into();
        assert!(mode_action(&nodes, &roles, &m, "book").is_none());
    }
    #[test]
    fn independent_side_stack_and_pin_survive_branches() {
        let idx = index();
        let v = |i| Visit::new(&idx, i, "sample.yu", "book", None);
        let mut d = Dock::default();
        d.route.push(v(2));
        d.pinned = d.route.at.clone();
        d.route.push(v(3));
        d.shift(false);
        assert!(d.at().unwrap().same(&v(2)));
        d.shift(true);
        assert!(d.at().unwrap().same(&v(3)));
        d.shift(false);
        d.route.push(v(4));
        assert!(d.route.future.is_empty());
        d.view_pin = true;
        assert!(d.at().unwrap().same(&v(2)));
        d.view_pin = false;
        assert!(d.at().unwrap().same(&v(4)));
    }
    #[test]
    fn default_history_and_explicit_step_preferences() {
        use directions::Unit;
        let d = Dock::default();
        assert_eq!(d.unit, Unit::History);
        assert_eq!(d.list.pane, Pane::Trail);
        assert!(d.saved_list.is_none() && !d.past);
        for unit in [
            Unit::Chapter,
            Unit::Subsection,
            Unit::Practice,
            Unit::Section,
            Unit::Core,
            Unit::Item(Kind::Proof),
        ] {
            assert_eq!(Unit::load(&format!("{unit:?}")), unit);
        }
        assert_eq!(Unit::load(""), Unit::History);
    }

    #[test]
    fn restore_old_ledger_and_mode_scoped_layout_without_saving_drafts() {
        let mut l: Ledger = serde_json::from_str(r#"{"history":[],"paused":true}"#).unwrap();
        assert!(l.paused && l.work.is_empty());
        let node:Node=serde_json::from_value(json!({"kind":"column","children":[{"kind":"editor","id":"desk-labels","value":"比較　資料 ｜ 原文 ｜ 対応"}]})).unwrap();
        let roles = Roles::from_nodes(&[node]).unwrap();
        assert_eq!(roles.titles, ["資料", "原文", "対応"]);
        l.columns.insert(
            roles.key("reading"),
            Columns {
                visible: [false, true],
                ..Default::default()
            },
        );
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("nav.json");
        l.save(&file).unwrap();
        let other = Ledger::load(&file).unwrap();
        assert_eq!(other.columns["reading/比較"].visible, [false, true]);
        assert!(!other.columns.contains_key("book/比較"));
    }
}
