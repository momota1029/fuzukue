use super::*;
use files::Scan;
#[path = "dock.rs"]
mod dock;
pub(super) use dock::Dock;

const LIMIT: usize = 10;
#[cfg(all(test, target_os = "macos"))]
thread_local! {static FIRST:std::cell::Cell<Option<Bounds<gpui_kit::Pixels>>>=const{std::cell::Cell::new(None)};}
#[cfg(all(test, target_os = "macos"))]
use gpui_kit::base::ElementExt as _;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pane {
    Contents,
    Find,
    Uses,
    Related,
    Trail,
    Marks,
    Insert,
}
impl Pane {
    pub fn title(self) -> &'static str {
        match self {
            Self::Contents => tr!("v3-paper-contents"),
            Self::Find => tr!("nav-find"),
            Self::Uses => tr!("nav-uses"),
            Self::Trail => tr!("nav-trail"),
            Self::Marks => tr!("nav-marks"),
            Self::Insert => tr!("nav-add"),
            Self::Related => tr!("nav-related"),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Here,
    Tabs,
    Project,
}
#[derive(Clone)]
enum Pick {
    Local(usize),
    Saved(Visit),
    Other(External),
    Group(Vec<usize>),
}
#[derive(Clone)]
struct Item {
    pick: Pick,
    title: String,
    detail: String,
}
// Count every match for the pager, but allocate titles and clone source
// excerpts only for the visible page, including when a project scan finishes.
#[derive(Default)]
struct Results {
    // Physical order stays stable as the relevance list is re-ranked.
    adjacent: [Option<(usize, usize)>; 2],
    rows: Vec<Item>,
    count: usize,
}
impl Results {
    fn visible(&mut self, offset: usize) -> bool {
        let i = self.count;
        self.count += 1;
        (offset..offset.saturating_add(LIMIT)).contains(&i)
    }
}
#[derive(Clone)]
pub(super) struct Picker {
    pane: Pane,
    at: Option<usize>,
    kind: Option<Kind>,
    position: usize,
    period: usize,
    scope: Scope,
    app: Option<String>,
    offset: usize,
    query: String,
    pub prefill: String,
    style: Format,
    pub choices: Option<Vec<usize>>,
    pub unsure: bool,
    confirm: bool,
    drill: Vec<Vec<usize>>,
    scan: Rc<RefCell<Scan>>,
    preview: Option<usize>,
    selected: usize,
    expanded: bool,
    rel: usize,
    replace: Option<Range<usize>>,
}
impl Picker {
    pub fn new(pane: Pane, at: Option<usize>) -> Self {
        Self {
            pane,
            at,
            kind: None,
            position: 0,
            period: 0,
            scope: Scope::Here,
            app: None,
            offset: 0,
            query: String::new(),
            prefill: String::new(),
            style: Format::Number,
            choices: None,
            unsure: false,
            confirm: false,
            drill: vec![],
            scan: Default::default(),
            preview: None,
            selected: 0,
            expanded: false,
            rel: 0,
            replace: None,
        }
    }
    fn reset(&mut self) {
        self.offset = 0;
        self.drill.clear();
        self.expanded = false;
        self.preview = None;
        self.selected = 0;
        self.confirm = false
    }
    fn page(&mut self, n: usize) {
        self.offset = n;
        self.preview = None;
        self.selected = 0
    }
    fn matches_time(&self, time: Option<i64>) -> bool {
        if self.period == 0 {
            return true;
        }
        if self.period == 4 {
            return time.is_some();
        }
        if self.period == 5 {
            return time.is_none();
        }
        let Some(t) = time.and_then(|t| chrono::DateTime::from_timestamp(t, 0)) else {
            return false;
        };
        let days = (chrono::Local::now().date_naive()
            - t.with_timezone(&chrono::Local).date_naive())
        .num_days();
        match self.period {
            1 => days == 0,
            2 => days == 1,
            _ => (0..7).contains(&days),
        }
    }
    fn results(
        &self,
        idx: &Index,
        ledger: &Ledger,
        file: &str,
        active: &str,
        here: Option<usize>,
        origin: Option<usize>,
    ) -> Results {
        let query = fold(&self.query);
        let words: Vec<_> = query.split_whitespace().collect();
        let matches = |s: &str| words.iter().all(|q| s.contains(q));
        let app = |s: &str| self.app.as_deref().is_none_or(|a| a == s);
        let kind = |k| self.kind.is_none_or(|f| f == k);
        let mut items = Results::default();
        if matches!(self.pane, Pane::Trail | Pane::Marks) {
            let (first, second): (&[_], &[_]) = if self.pane == Pane::Trail {
                (&ledger.history, &[])
            } else {
                (&ledger.stars, &ledger.pins)
            };
            for (rows, icon) in [
                (first, if self.pane == Pane::Trail { "" } else { "★ " }),
                (second, "⚑ "),
            ] {
                for v in rows.iter().rev() {
                    if (idx.masks.0 || idx.masks.1 || idx.mask_clues)
                        && (v.protected()
                            || v.destination.is_empty()
                            || v.kind == Kind::Proof
                            || v.file == file
                                && v.revision == idx.revision
                                && idx.hidden.contains(&v.index))
                    {
                        continue;
                    }
                    if kind(v.kind)
                        && app(&v.app)
                        && self.matches_time(Some(v.time))
                        && matches(&fold(&format!(
                            "{} {} {} {} {} {} {}",
                            v.safe_name(),
                            if v.protected() { "" } else { &v.section },
                            v.file,
                            if !v.protected() { &v.context } else { "" },
                            v.note,
                            v.app,
                            v.label
                        )))
                    {
                        if !items.visible(self.offset) {
                            continue;
                        }
                        items.rows.push(Item {
                            pick: Pick::Saved(v.clone()),
                            title: format!("{icon}{}  {}", v.safe_name(), v.note),
                            detail: format!(
                                "{}  ·  {}  ·  {}   p.{}   {}",
                                v.when(),
                                v.app,
                                v.file,
                                v.site.page + 1,
                                if !v.protected() {
                                    v.section.as_str()
                                } else {
                                    ""
                                }
                            ),
                        })
                    }
                }
            }
            return items;
        }
        let center = here.and_then(|i| idx.rows.get(i));
        let target = self.at.and_then(|i| idx.target(i));
        let mut visited = HashMap::new();
        for v in ledger
            .history
            .iter()
            .filter(|v| v.file == file && v.revision == idx.revision)
        {
            visited.insert(v.index, v.time);
        }
        let mut source_owners = HashSet::new();
        let mut related = HashSet::new();
        if self.pane == Pane::Related {
            if let Some(t) = target {
                let id = idx.rows[t].id;
                let level = idx.rows[t].level;
                if level > 0 && self.rel == 0 {
                    let peer = |r: &&Row| r.role == Role::Body && r.level == level;
                    for r in [
                        idx.rows[..t].iter().rev().find(peer),
                        idx.rows[t + 1..].iter().find(peer),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        related.insert(r.id);
                    }
                }
                for i in idx.uses(t) {
                    if let Some(owner) = idx.rows[i].owner {
                        source_owners.insert(owner);
                    }
                }
                for &k in idx.references.get(&id).into_iter().flatten() {
                    related.insert(idx.rows[k].id);
                }
            }
        }
        let allowed = self
            .choices
            .as_ref()
            .map(|a| a.iter().copied().collect::<HashSet<_>>());
        let mut hits = Vec::new();
        if let Some(slice) = self.drill.last() {
            hits = slice
                .iter()
                .copied()
                .filter(|k| *k < idx.rows.len() && !idx.hidden.contains(k))
                .collect()
        } else {
            for (i, r) in idx.rows.iter().enumerate() {
                if idx.hidden.contains(&i) {
                    continue;
                }
                if let Some(ref set) = allowed {
                    if !set.contains(&i) {
                        continue;
                    }
                } else {
                    let wanted = match self.pane {
                        Pane::Find => {
                            r.role == Role::Body
                                && (!words.is_empty()
                                    || self.kind.is_some()
                                    || r.kind != Kind::Text
                                    || !r.key().is_empty())
                        }
                        Pane::Contents => r.role == Role::Body && r.kind == Kind::Heading,
                        Pane::Uses => {
                            r.role == Role::Use && idx.target(i) == target && origin != Some(i)
                        }
                        Pane::Related => {
                            let same = target.is_some_and(|t| idx.rows[t].id == r.id);
                            match self.rel {
                                1 => r.role == Role::Body && related.contains(&r.id),
                                2 => r.role == Role::Body && source_owners.contains(&r.id),
                                _ => {
                                    same && r.role != Role::Use
                                        || r.role == Role::Body
                                            && (related.contains(&r.id)
                                                || source_owners.contains(&r.id))
                                }
                            }
                        }
                        Pane::Insert => r.role == Role::Body && !r.key().is_empty(),
                        _ => false,
                    };
                    if !wanted {
                        continue;
                    }
                }
                if !kind(r.kind) || !self.matches_time(visited.get(&i).copied()) {
                    continue;
                }
                if let Some(c) = center {
                    match self.position {
                        1 if c.group != r.group => continue,
                        2 if c.chapter != r.chapter => continue,
                        3 if i >= here.unwrap() => continue,
                        4 if i <= here.unwrap() => continue,
                        _ => {}
                    }
                }
                if (r.concealed() || r.clue)
                    && !words.is_empty()
                    && !matches(&fold(&format!("{} {}", idx.topic(i), r.key())))
                {
                    continue;
                }
                if r.rank(&words).is_some() {
                    hits.push(i)
                }
            }
            if self.pane == Pane::Find && self.scope == Scope::Here && !words.is_empty() {
                let before = here.map_or(0, |i| hits.partition_point(|&k| k < i));
                let after = here.map_or(0, |i| hits.partition_point(|&k| k <= i));
                items.adjacent = [before.checked_sub(1), Some(after)]
                    .map(|pos| pos.and_then(|j| hits.get(j).map(|&k| (j + 1, k))));
            }
            if !words.is_empty() || self.pane == Pane::Insert {
                let number = words.join("");
                hits.sort_by_cached_key(|i| {
                    let r = &idx.rows[*i];
                    (
                        self.pane == Pane::Uses && origin != Some(*i),
                        self.pane == Pane::Find && !r.numbered_match(&number),
                        r.rank(&words),
                        center.is_some_and(|c| c.group != r.group),
                        std::cmp::Reverse(visited.get(i).copied()),
                        i.abs_diff(here.unwrap_or(0)),
                    )
                })
            }
        }
        if self.pane == Pane::Uses && hits.len() > LIMIT && words.is_empty() {
            let mut groups = std::collections::BTreeMap::new();
            for &i in &hits {
                let r = &idx.rows[i];
                let key = if hits.len() > 50 && self.drill.is_empty() {
                    r.chapter
                } else {
                    r.group
                };
                groups.entry(key).or_insert_with(Vec::new).push(i);
            }
            let groups: Vec<_> = if (2..=LIMIT).contains(&groups.len()) {
                groups.into_values().collect()
            } else {
                hits.chunks(LIMIT.max(hits.len().div_ceil(LIMIT)))
                    .map(|s| s.to_vec())
                    .collect()
            };
            let mut lo = 1;
            for g in groups {
                let first = &idx.rows[g[0]];
                let last = &idx.rows[*g.last().unwrap()];
                let n = g.len();
                if !items.visible(self.offset) {
                    continue;
                }
                items.rows.push(Item {
                    pick: Pick::Group(g),
                    title: format!("› {}   ({})", first.section, n),
                    detail: format!(
                        "p.{}–{}   #{}–{}",
                        first.site.page + 1,
                        last.site.page + 1,
                        lo,
                        lo + n - 1
                    ),
                });
                lo += n;
            }
            return items;
        }
        let mut serial = 0;
        let show_local = self.app.as_deref().is_none_or(|a| a == "" || a == active);
        if show_local || self.pane != Pane::Find {
            for i in hits {
                let r = &idx.rows[i];
                if r.role == Role::Use {
                    serial += 1;
                }
                if !items.visible(self.offset) {
                    continue;
                }
                let tag = match r.role {
                    Role::Use => {
                        format!("#{}  ", serial)
                    }
                    Role::Contents => String::new(),
                    Role::Body => {
                        if r.level > 1 {
                            "　".repeat((r.level as usize).min(5) - 1)
                        } else {
                            String::new()
                        }
                    }
                };
                items.rows.push(Item {
                    pick: Pick::Local(i),
                    title: format!("{tag}{}", idx.topic(i)),
                    detail: format!(
                        "p.{}  ·  {}   {}",
                        r.site.page + 1,
                        r.kind.name(),
                        if r.concealed() {
                            String::new()
                        } else {
                            idx.section_name(i)
                        }
                    ),
                });
            }
        }
        if self.pane == Pane::Find && self.scope != Scope::Here {
            for e in &self.scan.borrow().rows {
                // In uncomposed files a body line may continue a proof on the previous line.
                if idx.masks.0 || idx.masks.1 || idx.mask_clues {
                    continue;
                }
                if self.matches_time(None) && kind(e.kind) && app(&e.app) && matches(&e.search) {
                    if !items.visible(self.offset) {
                        continue;
                    }
                    items.rows.push(Item {
                        pick: Pick::Other(e.clone()),
                        title: e.title.clone(),
                        detail: format!("{} · {}", e.app, e.file),
                    })
                }
            }
        }
        items
    }
}

type State = Rc<RefCell<Picker>>;
fn chip(
    id: impl Into<String>,
    title: impl Into<String>,
    active: bool,
    f: impl Fn(&mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    div()
        .id(id.into())
        .cursor_pointer()
        .flex_none()
        .whitespace_nowrap()
        .px_2()
        .py_1()
        .rounded_md()
        .text_size(px(13.))
        .when(active, |d| {
            d.bg(rgb(SOFT)).text_color(rgb(GREEN)).font_semibold()
        })
        .hover(|d| d.bg(rgb(0xe8f1ee)).text_color(rgb(GREEN)))
        .child(title.into())
        .on_click(move |_, w, cx| {
            if !w.has_marked_text(cx) {
                f(w, cx);
                w.refresh()
            }
        })
        .into_any_element()
}
fn control(
    state: &State,
    id: impl Into<String>,
    title: impl Into<String>,
    active: bool,
    f: impl Fn(&mut Picker) + 'static,
) -> AnyElement {
    let model = state.clone();
    chip(id, title, active, move |_, _| {
        let mut m = model.borrow_mut();
        m.reset();
        f(&mut m)
    })
}

impl Desk {
    fn pick(&mut self, state: &State, item: Pick, custom: &str, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let mut m = state.borrow_mut();
        if let Pick::Group(g) = item {
            m.page(0);
            m.drill.push(g);
            w.refresh();
            return;
        }
        w.close_dialog(cx);
        match item {
            Pick::Local(i) if m.pane == Pane::Insert => {
                self.insert_nav(i, m.style, custom, m.replace.clone(), w, cx)
            }
            Pick::Local(i) => {
                let idx = &self.navigator.index;
                let from =
                    m.at.filter(|_| matches!(m.pane, Pane::Uses | Pane::Related))
                        .and_then(|k| idx.rows.get(k))
                        .map(|r| r.site);
                self.navigate_to(from, idx.rows[i].site, w, cx);
            }
            Pick::Saved(v) => self.nav_open(Destination::Saved(v), w, cx),
            Pick::Other(e) => self.nav_open(Destination::External(e), w, cx),
            Pick::Group(_) => unreachable!(),
        }
        cx.notify();
    }
    pub(super) fn open_picker(&self, mut picker: Picker, w: &mut Window, cx: &mut Cx) {
        if w.has_active_dialog(cx) || w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let idx = self.navigator.index.clone();
        let snapshot = self.source.read(cx).text().clone();
        let file = self.file.clone();
        let app = self.tab_app().to_owned();
        let here = self.nav_here(cx);
        let origin = self.navigator.origin;
        let target = picker.at.and_then(|i| idx.target(i));
        let selected = self.source.read(cx).selected_range();
        if picker.pane == Pane::Insert && !selected.is_empty() {
            picker.style = Format::Custom;
        }
        let editable = self.navigator.writing && self.can_insert(cx);
        let span = picker.at.and_then(|i| {
            let row = &idx.rows[i];
            if row.role != Role::Use || !editable {
                return None;
            }
            let span = self.paper.read(cx).reference_span(row.site, cx)?;
            let code = snapshot.to_string();
            let part = code.get(span.clone())?;
            completion::replaceable(part, row.key()).then_some(span)
        });
        let search = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr!("nav-query"))
                .default_value(picker.prefill.clone())
        });
        let custom = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("nav-custom")));
        let note = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("nav-memo")));
        let owner = cx.weak_entity();
        let state = Rc::new(RefCell::new(picker));
        let chosen = Rc::new(RefCell::new(None::<Pick>));
        let model = state.clone();
        let key = chosen.clone();
        let input = custom.clone();
        let valid = {
            let file = file.clone();
            let snapshot = snapshot.clone();
            let idx = idx.clone();
            let app = app.clone();
            move |s: &Desk, cx: &gpui_kit::App| {
                s.foreground
                    && s.file == file
                    && s.tab_app() == app
                    && Arc::ptr_eq(&s.navigator.index, &idx)
                    && ropey::extra::esoterica::ropes_are_instances(
                        s.source.read(cx).text(),
                        &snapshot,
                    )
            }
        };
        let current = valid.clone();
        cx.subscribe_in(&search, w, move |s, _, event, w, cx| {
            if matches!(event, InputEvent::Change) {
                w.refresh()
            }
            if matches!(event, InputEvent::PressEnter { .. })
                && !w.has_marked_text(cx)
                && w.has_active_dialog(cx)
                && current(s, cx)
            {
                if let Some(pick) = key.borrow().clone() {
                    let value = input.read(cx).value().to_string();
                    s.pick(&model, pick, &value, w, cx)
                }
            }
        })
        .detach();
        let focus = search.clone();
        let buttons = state.clone();
        w.open_dialog(cx, move |dialog, w, cx| {
            let Some(desk) = owner.upgrade() else {
                return dialog;
            };
            let s = desk.read(cx);
            if !valid(s, cx) {
                return dialog.title(tr!("nav-stale"));
            }
            let nav = &s.navigator;
            let ledger = &nav.ledger;
            let m = &mut *state.borrow_mut();
            let query = search.read(cx).value().to_string();
            if m.query != query {
                m.reset();
                m.query = query;
            }
            let mut results = m.results(&idx, ledger, &file, &app, here, origin);
            if m.offset > 0 && m.offset >= results.count {
                m.page(0);
                results = m.results(&idx, ledger, &file, &app, here, origin);
            }
            let n = results.count;
            let end = (m.offset + LIMIT).min(n);
            m.selected = m.selected.min((end - m.offset).saturating_sub(1));
            *chosen.borrow_mut() = results.rows.get(m.selected).map(|r| r.pick.clone());
            let mut tabs = h_flex().flex_wrap().gap_1();
            for pane in [
                Pane::Contents,
                Pane::Find,
                Pane::Uses,
                Pane::Related,
                Pane::Trail,
                Pane::Marks,
                Pane::Insert,
            ] {
                if pane == Pane::Insert && !editable
                    || matches!(pane, Pane::Uses | Pane::Related) && target.is_none()
                {
                    continue;
                }
                let title = if pane == Pane::Uses {
                    format!("{} {}", pane.title(), idx.uses(target.unwrap()).count())
                } else {
                    pane.title().into()
                };
                tabs = tabs.child(control(
                    &state,
                    format!("nav-{pane:?}"),
                    title,
                    m.pane == pane,
                    move |m| {
                        m.pane = pane;
                        m.replace = None;
                        m.kind = None;
                        m.position = 0;
                        m.period = 0;
                        m.choices = None;
                        m.unsure = false;
                        m.app = None;
                        m.rel = 0;
                    },
                ));
            }
            let mut filters = v_flex().gap_1();
            let mut options = h_flex().flex_wrap().gap_1();
            if m.pane == Pane::Find {
                for (id, name, scope) in [
                    ("local", tr!("nav-local"), Scope::Here),
                    ("tabs", tr!("nav-tabs"), Scope::Tabs),
                    ("project", tr!("nav-project"), Scope::Project),
                ] {
                    let state = state.clone();
                    let owner = owner.clone();
                    options = options.child(chip(
                        format!("nav-{id}"),
                        name,
                        m.scope == scope,
                        move |_, cx| {
                            let mut m = state.borrow_mut();
                            m.reset();
                            m.scope = scope;
                            m.period = 0;
                            m.app = None;
                            m.position = 0;
                            if scope != Scope::Here {
                                m.scan = Default::default();
                                let _ = owner.update(cx, |s, cx| {
                                    s.scan(scope == Scope::Project, m.scan.clone(), cx)
                                });
                            }
                        },
                    ))
                }
                if m.scope != Scope::Here {
                    let scan = m.scan.borrow();
                    if scan.pending {
                        options = options.child(label(tr!("nav-loading")))
                    }
                    if scan.partial {
                        options = options.child(label(tr!("nav-incomplete")))
                    }
                }
            }
            if m.pane == Pane::Trail
                || m.pane == Pane::Marks
                || m.pane == Pane::Find && m.scope != Scope::Here
            {
                options = options.child(control(
                    &state,
                    "all-apps",
                    tr!("nav-allapps"),
                    m.app.is_none(),
                    |m| m.app = None,
                ));
                for a in &s.apps {
                    let key = a.key.clone();
                    options = options.child(control(
                        &state,
                        format!("app-{key}"),
                        a.name.clone(),
                        m.app.as_ref() == Some(&key),
                        move |m| m.app = Some(key.clone()),
                    ));
                }
            }
            if m.pane == Pane::Insert {
                for (i, (style, name)) in [
                    (Format::Number, tr!("nav-num")),
                    (Format::Name, tr!("nav-name")),
                    (Format::Both, tr!("nav-both")),
                    (Format::Custom, tr!("nav-custom")),
                ]
                .into_iter()
                .enumerate()
                {
                    options = options.child(control(
                        &state,
                        format!("style{i}"),
                        name,
                        m.style == style,
                        move |m| m.style = style,
                    ));
                }
                if m.style == Format::Custom {
                    filters = filters.child(Field::new(&custom).aria_label(tr!("nav-custom")))
                }
            }
            if m.pane == Pane::Related {
                for (i, name) in [tr!("nav-all"), tr!("nav-deps"), tr!("nav-dependents")]
                    .into_iter()
                    .enumerate()
                {
                    options = options.child(control(
                        &state,
                        format!("rel{i}"),
                        name,
                        m.rel == i,
                        move |m| m.rel = i,
                    ))
                }
                if let Some(span) = span.clone() {
                    let range = span.clone();
                    options = options.child(control(
                        &state,
                        "nav-replace",
                        tr!("nav-replace"),
                        false,
                        move |m| {
                            m.pane = Pane::Insert;
                            m.replace = Some(range.clone())
                        },
                    ));
                    let owner = owner.clone();
                    let current = valid.clone();
                    options =
                        options.child(chip("nav-edit", tr!("nav-caret"), false, move |w, cx| {
                            w.close_dialog(cx);
                            let _ = owner.update(cx, |s, cx| {
                                if current(s, cx) {
                                    s.set_panes(Panes::Both, w, cx);
                                    s.paper.update(cx, |p, cx| p.focus_source(cx));
                                    s.source.update(cx, |e, cx| {
                                        e.set_selected_range(span.clone(), cx);
                                        e.focus(w, cx)
                                    });
                                }
                            });
                        }));
                }
            }
            filters = filters.child(options);
            if !matches!(m.pane, Pane::Contents | Pane::Marks) {
                let mut kinds = h_flex().flex_wrap().gap_1().child(control(
                    &state,
                    "kind-any",
                    tr!("nav-all"),
                    m.kind.is_none(),
                    |m| m.kind = None,
                ));
                for k in Kind::ALL {
                    kinds = kinds.child(control(
                        &state,
                        format!("kind-{k:?}"),
                        k.name(),
                        m.kind == Some(k),
                        move |m| m.kind = if m.kind == Some(k) { None } else { Some(k) },
                    ));
                }
                filters = filters.child(kinds);
            }
            let mut range = h_flex().flex_wrap().gap_1();
            if !matches!(m.pane, Pane::Trail | Pane::Marks)
                && !(m.pane == Pane::Find && m.scope != Scope::Here)
            {
                for (i, name) in [
                    tr!("nav-section"),
                    tr!("nav-chapter"),
                    tr!("nav-before"),
                    tr!("nav-after"),
                ]
                .into_iter()
                .enumerate()
                {
                    range = range.child(control(
                        &state,
                        format!("pos{i}"),
                        name,
                        m.position == i + 1,
                        move |m| m.position = if m.position == i + 1 { 0 } else { i + 1 },
                    ));
                }
            }
            for (i, name) in [
                tr!("nav-today"),
                tr!("nav-yesterday"),
                tr!("nav-week"),
                tr!("nav-seen"),
                tr!("nav-new"),
            ]
            .into_iter()
            .enumerate()
            {
                // Raw lines in other files don't share a layout with this edition.
                if m.pane == Pane::Find && m.scope != Scope::Here {
                    break;
                }
                if i >= 3 && matches!(m.pane, Pane::Trail | Pane::Marks) {
                    continue;
                }
                range = range.child(control(
                    &state,
                    format!("period{i}"),
                    name,
                    m.period == i + 1,
                    move |m| m.period = if m.period == i + 1 { 0 } else { i + 1 },
                ));
            }
            range = range.child(control(&state, "reset", tr!("nav-reset"), false, |m| {
                m.kind = None;
                m.period = 0;
                m.position = 0;
                m.app = None;
                m.choices = None;
                m.unsure = false;
            }));
            filters = filters.child(range);
            if m.pane == Pane::Marks {
                if let Some(i) = m.at {
                    let v = Visit::new(
                        &idx,
                        i,
                        &file,
                        &app,
                        nav.writing.then(|| s.source.read(cx).cursor()),
                    );
                    let mut row = h_flex().gap_2();
                    for (pin, title) in [(false, tr!("nav-star")), (true, tr!("nav-pin"))] {
                        let owner = owner.clone();
                        let note = note.clone();
                        let v = v.clone();
                        let marked = if pin { &ledger.pins } else { &ledger.stars }
                            .iter()
                            .any(|b| b.same(&v));
                        row = row.child(chip(
                            format!("mark-{pin}"),
                            format!("{} {}", if marked { "−" } else { "+" }, title),
                            marked,
                            move |_, cx| {
                                let mut v = v.clone();
                                v.note = short(&note.read(cx).value(), 120);
                                let _ = owner.update(cx, |s, cx| {
                                    let log = &mut s.navigator.ledger;
                                    let set = if pin { &mut log.pins } else { &mut log.stars };
                                    if let Some(i) = set.iter().position(|b| b.same(&v)) {
                                        set.remove(i);
                                    } else {
                                        set.push(v)
                                    }
                                    s.nav_save();
                                    cx.notify();
                                });
                            },
                        ))
                    }
                    filters =
                        filters.child(row.child(Field::new(&note).aria_label(tr!("nav-memo"))));
                }
            }
            if m.pane == Pane::Trail {
                let mut prefs = h_flex().gap_2();
                for (id, title, on) in [
                    (
                        0,
                        if ledger.paused {
                            tr!("nav-resume")
                        } else {
                            tr!("nav-pause")
                        },
                        ledger.paused,
                    ),
                    (1, tr!("nav-hover"), !ledger.no_hover),
                    (
                        2,
                        if m.confirm {
                            tr!("nav-confirm")
                        } else {
                            tr!("nav-clear")
                        },
                        m.confirm,
                    ),
                ] {
                    let owner = owner.clone();
                    let state = state.clone();
                    prefs = prefs.child(chip(format!("pref{id}"), title, on, move |_, cx| {
                        let mut m = state.borrow_mut();
                        if id == 2 && !m.confirm {
                            m.confirm = true;
                            return;
                        }
                        m.confirm = false;
                        let _ = owner.update(cx, |s, cx| {
                            let log = &mut s.navigator.ledger;
                            match id {
                                0 => log.paused = !log.paused,
                                1 => log.no_hover = !log.no_hover,
                                _ => {
                                    log.cleared = log.session_only;
                                    log.history.clear();
                                    log.side_history.clear();
                                    log.recent.clear();
                                }
                            }
                            s.nav_configure(cx);
                            s.nav_save();
                            cx.notify()
                        });
                    }));
                }
                filters = filters.child(prefs);
            }
            let mut paging = h_flex().gap_2();
            if !m.drill.is_empty() {
                let state = state.clone();
                paging = paging.child(chip("up", tr!("v3-back-list"), false, move |_, _| {
                    let mut m = state.borrow_mut();
                    m.drill.pop();
                    m.page(0)
                }))
            }
            if let Some(i) = origin.filter(|&i| {
                m.pane == Pane::Uses && idx.target(i) == target && idx.rows[i].role == Role::Use
            }) {
                let site = idx.rows[i].site;
                let owner = owner.clone();
                let current = valid.clone();
                paging = paging.child(chip("origin", tr!("nav-origin"), true, move |w, cx| {
                    w.close_dialog(cx);
                    let _ = owner.update(cx, |s, cx| {
                        if current(s, cx) {
                            s.navigate_to(None, site, w, cx)
                        }
                    });
                }));
            }
            paging = paging.child(div().flex_1()).child(label(if n == 0 {
                tr!("nav-empty").into()
            } else {
                format!("{}–{} / {}", m.offset + 1, end, n)
            }));
            for (id, to, ok) in [
                ("‹", m.offset.saturating_sub(LIMIT), m.offset > 0),
                ("›", end, end < n),
            ] {
                if ok {
                    let state = state.clone();
                    paging =
                        paging.child(chip(id, id, true, move |_, _| state.borrow_mut().page(to)))
                }
            }
            let mut list = v_flex().gap_1();
            if m.unsure {
                list = list.child(label(tr!("nav-choose")))
            }
            for i in m.offset..end {
                let item = &results.rows[i - m.offset];
                let state = state.clone();
                let owner = owner.clone();
                let current = valid.clone();
                let pick = item.pick.clone();
                let input = custom.clone();
                let preview = state.clone();
                let pick_row = v_flex().id(("nav-item", i));
                #[cfg(all(test, target_os = "macos"))]
                let pick_row = pick_row.when(i == m.offset, |r| {
                    r.on_prepaint(|b, _, _| FIRST.set(Some(b)))
                });
                let mut row = h_flex().gap_1().child(
                    pick_row
                        .flex_1()
                        .min_w_0()
                        .py_1()
                        .px_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(i == m.offset + m.selected, |d| {
                            d.bg(gpui_kit::rgba(0x16877318))
                        })
                        .hover(|d| d.bg(gpui_kit::rgba(0x16877328)))
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .truncate()
                                .child(item.title.clone()),
                        )
                        .child(label(item.detail.clone()).truncate())
                        .on_click(move |_, w, cx| {
                            let value = input.read(cx).value().to_string();
                            let _ = owner.update(cx, |s, cx| {
                                if current(s, cx) {
                                    s.pick(&state, pick.clone(), &value, w, cx)
                                }
                            });
                        }),
                );
                row = row.child(chip(
                    format!("preview{i}"),
                    "⋯",
                    m.preview == Some(i),
                    move |_, _| {
                        let mut m = preview.borrow_mut();
                        m.preview = if m.preview == Some(i) { None } else { Some(i) }
                    },
                ));
                list = list.child(row);
                if m.preview == Some(i) {
                    let body = match &item.pick {
                        Pick::Local(k) if idx.hidden.contains(k) => idx.topic(*k),
                        Pick::Local(k) => idx.hint(*k),
                        Pick::Saved(v) if v.protected() => v.safe_name().to_owned(),
                        Pick::Saved(v) => v.context.clone(),
                        _ => item.title.clone(),
                    };
                    list = list.child(div().text_sm().px_3().py_2().child(body));
                }
            }
            let title = if matches!(m.pane, Pane::Uses | Pane::Related | Pane::Marks) {
                target.map(|i| short(&idx.topic(i), 44)).unwrap_or_default()
            } else {
                tr!("nav-title").into()
            };
            let model = buttons.clone();
            let top = h_flex()
                .child(
                    div()
                        .flex_1()
                        .child(Field::new(&search).aria_label(tr!("nav-query"))),
                )
                .on_key_down(move |e: &KeyDownEvent, w, cx| {
                    if w.has_marked_text(cx) {
                        return;
                    }
                    let mut m = model.borrow_mut();
                    match e.keystroke.key.as_str() {
                        "down" => {
                            m.selected = (m.selected + 1).min(end.saturating_sub(m.offset + 1))
                        }
                        "up" => m.selected = m.selected.saturating_sub(1),
                        _ => return,
                    }
                    w.refresh();
                    cx.stop_propagation();
                });
            dialog
                .title(title)
                .w((w.viewport_size().width - px(36.)).min(px(720.)))
                .child(top)
                .child(tabs)
                .child(
                    v_flex()
                        .id("nav-scroll")
                        .max_h(w.viewport_size().height * 0.57)
                        .overflow_y_scroll()
                        .gap_1()
                        .child(filters)
                        .child(paging)
                        .child(list),
                )
        });
        focus.update(cx, |e, cx| {
            e.focus(w, cx);
            e.select_all(w, cx);
        });
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
#[ignore = "requires native canvas and fonts"]
fn desk_routes_printed_clicks_and_search_results() -> Result<()> {
    use gpui_kit::{component::Root, TestAppContext};
    let profile = tempfile::tempdir()?;
    let endpoint = Endpoint::new("127.0.0.1:9".parse()?, None)?;
    let config = Settings {
        launch: Default::default(),
        servers: file_dialog::Servers {
            current: 0,
            items: vec![("local".into(), endpoint.clone())],
        },
        addr: endpoint.address(),
        endpoint: endpoint.clone(),
        profile: profile.path().to_owned(),
        app: None,
        file: "main.yu".into(),
        local: true,
    };
    let source = r#"use std::mark::format::*
use std::mark::article::*
use std::mark::jlreq::*
use std::mark::ams::theorem::*
write_japanese(running="案内", manuscript::get())

...

\contents(depth=2)()

#:start 観察

##:detail 結果

\theorem:fact {和　和は順序によらない。}

\proof{\fact;から第一項を得て、再び\fact;より第二項を得る。}

\lemma:unused {補足　例。}
"#;
    let mut renderer = Renderer::new(endpoint.connection());
    let page = renderer.draw(&engine::Draw {
        file: "main.yu".into(),
        source: source.into(),
        width_px: None,
        tone: paper::Tone::Original,
        page: 0,
        inputs: Default::default(),
        remote: false,
        revision: String::new(),
    })?;
    let index = renderer.index.clone();
    let pos = |key: &str, role| {
        index
            .rows
            .iter()
            .find(|r| r.role == role && r.key() == key)
            .unwrap()
            .site
    };
    let toc = pos("detail", Role::Contents);
    let heading = pos("detail", Role::Body);
    let theorem = pos("fact", Role::Body);
    let uses: Vec<_> = index
        .rows
        .iter()
        .filter(|r| r.role == Role::Use && r.key() == "fact")
        .map(|r| r.site)
        .collect();
    assert_eq!(uses.len(), 2);
    for site in &uses {
        assert!(index
            .page_links(site.page)
            .any(|(r, dest)| r == *site && index.rows[dest].site == theorem));
    }
    assert_ne!(uses[0], uses[1]);
    let mut reverse = Picker::new(Pane::Uses, index.nearest(theorem));
    reverse.query = "第二項".into();
    reverse.kind = Some(Kind::Proof);
    let hits = reverse.results(&index, &Ledger::default(), "main.yu", "book", None, None);
    assert_eq!(hits.count, 1);
    assert!(matches!(hits.rows[0].pick, Pick::Local(i) if index.rows[i].site == uses[1]));
    assert!(index.rows.iter().any(|r| r.key() == "unused"));
    let mut app = TestAppContext::single();
    app.update(|cx| {
        gpui_kit::init(cx);
        math_render::init(cx)
    });
    let mut d = None;
    let (_, cx) = app.add_window_view(|w, cx| {
        let style = appearance::Style::load(profile.path(), w, cx);
        let desk = cx.new(|cx| {
            Desk::new(
                config,
                gpui_kit::WeakEntity::new_invalid(),
                true,
                style,
                w,
                cx,
            )
        });
        d = Some(desk.clone());
        Root::new(desk, w, cx)
    });
    let desk = d.unwrap();
    cx.update(|w, app| {
        desk.update(app, |s, cx| {
            s.panes = Panes::Paper;
            s.online = true;
            s.chatting = false;
            s.known.source = stamp(source);
            s.set_base(source.into());
            replace(&s.source, source, w, cx);
            s.pages = page.count;
            s.sheet = (page.width_pt, page.height_pt);
            s.paper.update(cx, |p, cx| p.show(page, w, cx));
            s.navigator.bind(profile.path().join("nav.json")).unwrap();
            s.install_navigation(index, w, cx);
            s.redraw = false;
            s.render = Some(renderer);
            cx.notify()
        })
    });
    cx.run_until_parked();
    // Exercise real paper hit regions and all three timing boundaries.
    let at = cx.update(|w, app| {
        w.draw(app).clear(app);
        let p = desk.read(app).paper.read(app);
        [p.test_position(toc), p.test_position(uses[0])]
    });
    cx.simulate_mouse_move(at[0], None, Default::default());
    cx.run_until_parked();
    for (millis, expected) in [(149, None), (1, Some(heading))] {
        cx.dispatcher.advance_clock(Duration::from_millis(millis));
        cx.run_until_parked();
        cx.update(|_, app| assert_eq!(desk.read(app).test_peek(), expected));
    }
    cx.simulate_mouse_move(at[1], None, Default::default());
    cx.run_until_parked();
    cx.dispatcher.advance_clock(Duration::from_millis(50));
    cx.run_until_parked();
    cx.update(|_, app| assert_eq!(desk.read(app).test_peek(), Some(theorem)));
    cx.simulate_mouse_move(gpui_kit::point(px(1.), px(1.)), None, Default::default());
    cx.run_until_parked();
    for (millis, expected) in [(249, Some(theorem)), (1, None)] {
        cx.dispatcher.advance_clock(Duration::from_millis(millis));
        cx.run_until_parked();
        cx.update(|_, app| assert_eq!(desk.read(app).test_peek(), expected));
    }
    for (from, to) in [
        (toc, Some(heading)),
        (heading, Some(toc)),
        (uses[1], Some(theorem)),
        (theorem, None),
    ] {
        let at = cx.update(|w, app| {
            w.draw(app).clear(app);
            desk.read(app).paper.read(app).test_position(from)
        });
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
        cx.update(|w, app| {
            let s = desk.read(app);
            let p = s.paper.read(app);
            if let Some(expected) = to {
                let (start, arrived) = p.route().expect("no click on paper");
                assert_eq!(start, from);
                assert_eq!(arrived.page, expected.page);
                assert!((arrived.top - expected.top).abs() < 12.);
            } else {
                assert!(w.has_active_dialog(app))
            }
        });
    }
    cx.update(|w, app| w.draw(app).clear(app));
    let b = FIRST.take().expect("reverse search result");
    cx.simulate_click(b.center(), Default::default());
    cx.run_until_parked();
    cx.update(|w, app| {
        assert!(!w.has_active_dialog(app));
        let s = desk.read(app);
        assert_eq!(s.paper.read(app).route(), Some((theorem, uses[0])));
        assert_eq!(s.source.read(app).text(), source);
        let stored = Ledger::load(&profile.path().join("nav.json")).unwrap();
        assert_eq!(stored.history.last().unwrap().site, uses[0]);
    });
    // Read the same printed reference in all four rail combinations.
    for rails in [[false, false], [true, false], [false, true], [true, true]] {
        cx.update(|_, app| desk.update(app, |s, cx| s.test_split(rails, cx)));
        cx.run_until_parked();
        let (at, before, caret) = cx.update(|w, app| {
            w.draw(app).clear(app);
            let s = desk.read(app);
            let p = s.paper.read(app);
            (
                p.test_position(uses[1]),
                p.route(),
                s.source.read(app).selected_range(),
            )
        });
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
        cx.update(|w, app| {
            w.draw(app).clear(app);
            desk.update(app, |s, cx| {
                assert_ne!(before, s.paper.read(cx).route());
                assert_eq!(s.paper.read(cx).route(), Some((uses[1], theorem)));
                assert!(s.paper.read(cx).return_path().next().unwrap().2);
                assert_eq!(s.navigator.origin, s.navigator.index.nearest(uses[1]));
                s.paper.update(cx, |p, cx| p.return_to_link(w, cx));
                assert_eq!(s.paper.read(cx).route(), Some((theorem, uses[1])));
            });
        });
        cx.run_until_parked();
        let at = cx.update(|w, app| {
            w.draw(app).clear(app);
            desk.read(app).paper.read(app).test_position(uses[1])
        });
        cx.simulate_click(
            at,
            gpui_kit::Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        cx.run_until_parked();
        cx.update(|w, app| {
            w.draw(app).clear(app);
            desk.update(app, |s, cx| {
                assert_eq!(s.test_reference(), Some(theorem));
                assert_eq!(s.paper.read(cx).route(), Some((theorem, uses[1])));
                assert_eq!(s.source.read(cx).selected_range(), caret);
                assert_eq!(s.source.read(cx).text(), source);
                s.capture_workspace(true, cx);
                let log = Ledger::load(&profile.path().join("nav.json")).unwrap();
                assert_eq!(
                    log.work.last().unwrap().reference.as_ref().unwrap().site,
                    theorem
                );
                assert_eq!(log.side_history.last().unwrap().site, theorem);
                assert!(!log.history.is_empty());
            });
        });
    }
    // The closed search must give its space back without jumping in the paper.
    let before = cx.update(|w, app| {
        w.blur(app);
        w.draw(app).clear(app);
        let s = desk.read(app);
        assert!(!s.test_search());
        s.paper.read(app).route()
    });
    for (key, open) in [("cmd-f", true), ("escape", false)] {
        cx.update(|w, app| {
            w.dispatch_keystroke(gpui_kit::Keystroke::parse(key).unwrap(), app);
        });
        cx.run_until_parked();
        cx.update(|_, app| {
            let s = desk.read(app);
            assert_eq!(s.test_search(), open, "{key}");
            assert_eq!(s.paper.read(app).route(), before);
        });
    }
    for (key, route) in [("cmd-]", (uses[1], theorem)), ("cmd-[", (theorem, uses[1]))] {
        cx.update(|w, app| {
            w.dispatch_keystroke(gpui_kit::Keystroke::parse(key).unwrap(), app);
        });
        cx.run_until_parked();
        cx.update(|_, app| {
            assert_eq!(desk.read(app).paper.read(app).route(), Some(route), "{key}")
        });
    }
    // Switch the live document through chat and another app, including a
    // fresh renderer allocation for the same printed edition.
    let mut other = Renderer::new(endpoint.connection());
    let refreshed = other.draw(&engine::Draw {
        file: "main.yu".into(),
        source: source.into(),
        width_px: None,
        tone: paper::Tone::Original,
        page: 0,
        inputs: Default::default(),
        remote: false,
        revision: String::new(),
    })?;
    cx.update(|w, app| {
        desk.update(app, |s, cx| {
            s.tabs.initialized = true;
            s.tabs.activate("studio", "main.yu");
            s.threads.push(
                serde_json::from_value(serde_json::json!({"key":DIALOGUE,"title":"Example"}))
                    .unwrap(),
            );
            s.test_split([false, false], cx);
            cx.notify();
        });
        w.draw(app).clear(app);
    });
    let chat = crate::view::activity::CHAT_ICON
        .take()
        .expect("chat without side panes");
    cx.simulate_click(chat.center(), Default::default());
    cx.run_until_parked();
    cx.update(|w, app| {
        desk.update(app, |s, cx| {
            assert!(is_dialogue(&s.file));
            s.switch("main.yu".into(), 0, w, cx);
            s.test_split([true, true], cx);
            let editor = s.source.clone();
            let paper = s.paper.clone();
            let previous = s.paper.read(cx).route();
            let side = s.test_reference();
            let range = 0..3;
            editor.update(cx, |e, cx| e.set_selected_range(range.clone(), cx));
            s.prompt.update(cx, |e, cx| e.set_value("A draft", w, cx));
            s.open_dialogue(w, cx);
            assert!(is_dialogue(&s.file));
            assert_eq!(s.prompt.read(cx).text().to_string(), "");
            s.prompt.update(cx, |e, cx| e.set_value("A chat", w, cx));
            s.switch("main.yu".into(), 2, w, cx);
            assert_eq!(s.source, editor);
            assert_ne!(s.paper, paper);
            assert_eq!(s.prompt.read(cx).text().to_string(), "");
            s.source.update(cx, |e, cx| e.set_selected_range(4..6, cx));
            s.switch("main.yu".into(), 0, w, cx);
            assert_eq!(s.source, editor);
            assert_eq!(s.paper, paper);
            assert_eq!(s.source.read(cx).selected_range(), range);
            assert_eq!(s.test_reference(), side);
            assert_eq!(s.prompt.read(cx).text().to_string(), "A draft");
            s.paper.update(cx, |p, cx| {
                p.show_edition(refreshed, &other.index.revision, w, cx)
            });
            s.install_navigation(other.index.clone(), w, cx);
            assert_eq!(s.paper.read(cx).route(), previous);
            assert!(previous.is_some());
            s.open_dialogue(w, cx);
            assert_eq!(s.prompt.read(cx).text().to_string(), "A chat");
            s.switch("main.yu".into(), 0, w, cx);
        })
    });
    cx.run_until_parked();
    let book_page = other.draw(&engine::Draw {
        file: "main.yu".into(),
        source: source.into(),
        width_px: None,
        tone: paper::Tone::Original,
        page: 0,
        inputs: Default::default(),
        remote: false,
        revision: String::new(),
    })?;
    // Only explicit handoffs connect two existing app views.
    cx.update(|w, app| {
        desk.update(app, |s, cx| {
            let editor = s.source.clone();
            let selection = s.source.read(cx).selected_range();
            assert!(s.navigator.parents.is_empty());
            s.navigate_to(Some(uses[0]), theorem, w, cx);
            assert!(s.depth(cx) > 0);
            s.open_same_item(2, w, cx);
            assert_eq!(s.active, 2);
            assert_eq!(s.navigator.parents.len(), 1);
            s.paper.update(cx, |p, cx| p.show(book_page, w, cx));
            s.install_navigation(other.index.clone(), w, cx);
            s.history_move(false, w, cx);
            assert_eq!(s.active, 0);
            s.install_navigation(other.index.clone(), w, cx);
            assert_eq!(s.source, editor);
            assert_eq!(s.source.read(cx).selected_range(), selection);
            assert_eq!(s.navigator.next_tabs.len(), 1);
            s.history_move(false, w, cx);
            assert_eq!(s.active, 0);
            assert!(s.paper.read(cx).can_forward(cx));
            s.history_move(true, w, cx);
            assert_eq!(s.active, 0);
            assert_eq!(s.paper.read(cx).route(), Some((uses[0], theorem)));
            s.history_move(true, w, cx);
            assert_eq!(s.active, 2);
            s.install_navigation(other.index.clone(), w, cx);
            s.history_move(false, w, cx);
            assert_eq!(s.active, 0);
            s.install_navigation(other.index.clone(), w, cx);
        })
    });
    cx.update(|w, app| desk.update(app, |s, cx| s.check_comment_workflow(w, cx)));
    cx.update(|w, app| {
        desk.update(app, |s, cx| {
            let base = s.known.source.clone();
            let local = format!("{source}\n\nAn unfinished paragraph");
            replace(&s.source, &local, w, cx);
            assert!(s.dirty(cx));
            s.switch("other.yu".into(), 0, w, cx);
            assert_eq!(s.file, "other.yu");
            assert!(s.parked_edit("main.yu", cx));
            s.close_in("studio", "main.yu", w, cx);
            assert!(!s.tabs.closed("studio", "main.yu"));
            s.known.source = stamp("Other");
            s.set_base("Other".into());
            replace(&s.source, "Other draft", w, cx);
            s.switch("main.yu".into(), 2, w, cx);
            assert_eq!(text(&s.source, cx), local);
            assert_eq!(s.known.source, base);
            assert!(s.dirty(cx));
            assert!(s.parked_edit("other.yu", cx));
            s.switch("other.yu".into(), 0, w, cx);
            assert_eq!(text(&s.source, cx), "Other draft");
            assert_eq!(s.base, "Other");
        })
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample(n: usize, shift: usize) -> Index {
        let place = |i: usize| json!({"page":i+shift,"left":32,"right":78,"top":40,"bottom":52});
        let uses:Vec<_>=(0..n).map(|i| json!({"site":place(i+2),"group":1,"source":i+2,"section":"第4章","excerpt":format!("証明　条件付き期待値を調べる。第{i}回の計算")})).collect();
        let part=serde_json::from_value(json!({"targets":[
            {"id":1,"level":1,"sites":[place(0)],"labels":["chapter"],"contents":[],"uses":[],"title":"第4章　積分"},
            {"id":9_000,"level":null,"sites":[place(1)],"labels":["mean"],"contents":[],"uses":uses,"family":"theorem","number":"定理4.2","title":"定理4.2　収束　条件を仮定する。"}
        ]})).unwrap();
        Index::new(vec![part], shift.to_string(), n + shift + 2, 500., 800.)
    }

    #[test]
    fn old_history_and_masked_saved_searches() {
        let idx = sample(2, 0);
        let mut ledger: Ledger = serde_json::from_str("{}").unwrap();
        let mut v = Visit::new(&idx, 1, "sample.yu", "book", None);
        v.kind = Kind::Proof;
        v.note = "private conclusion".into();
        ledger.add(v.clone());
        let p = Picker::new(Pane::Trail, None);
        let log = |idx: &Index| {
            p.results(idx, &ledger, "sample.yu", "book", None, None)
                .count
        };
        assert_eq!(log(&idx), 1);
        assert_eq!(log(&idx.study(true, true, true)), 0);
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nav");
        ledger.save(&path).unwrap();
        ledger.session_only = true;
        ledger.add(Visit::new(&idx, 2, "sample.yu", "book", None));
        ledger.save(&path).unwrap();
        let restored = Ledger::load(&path).unwrap();
        assert_eq!(restored.history.len(), 1);
        assert!(restored.history[0].same(&v));
        ledger.toggle_retention(&path).unwrap();
        assert!(!ledger.session_only);
        ledger.save(&path).unwrap();
        let durable = Ledger::load(&path).unwrap();
        assert_eq!(durable.history.len(), 1);
        assert!(durable.history[0].same(&v));
    }
    #[test]
    fn only_the_actual_use_is_removed_from_the_other_uses() {
        let idx = sample(3, 0);
        let p = Picker::new(Pane::Uses, Some(1));
        let rows = p.results(&idx, &Ledger::default(), "sample.yu", "book", None, Some(3));
        assert_eq!(rows.count, 2);
        assert!(rows.rows.iter().all(|x| !matches!(x.pick, Pick::Local(3))));
    }

    #[test]
    fn definition_text_is_not_used_as_a_title() {
        let idx = sample(1, 0);
        let mut row = idx.rows[1].clone();
        row.body = "定理4.2　収束　条件を仮定する。".into();
        assert_eq!(
            row.reading_parts(),
            ("定理4.2　収束".into(), "条件を仮定する。")
        );
        row.body = "定理4.2　条件を仮定する。　次に進む。".into();
        assert_eq!(
            row.reading_parts(),
            ("定理4.2".into(), "条件を仮定する。　次に進む。")
        );
        row.labels = vec!["point-task_sol".into()];
        assert!(row.concealed());
    }

    #[test]
    fn thousands_of_visits_are_bounded_and_reachable() {
        let start = Instant::now();
        let idx = sample(2300, 0);
        let built = start.elapsed();
        let log = Ledger::default();
        let mut picker = Picker::new(Pane::Uses, Some(1));
        let mut seen = HashSet::new();
        fn walk(model: &mut Picker, idx: &Index, log: &Ledger, seen: &mut HashSet<usize>) {
            let choices = model.results(idx, log, "a.yu", "book", None, None);
            assert!(choices.count <= LIMIT);
            for x in choices.rows {
                match x.pick {
                    Pick::Group(group) => {
                        model.drill.push(group);
                        walk(model, idx, log, seen);
                        model.drill.pop();
                    }
                    Pick::Local(i) => assert!(seen.insert(i)),
                    _ => unreachable!(),
                }
            }
        }
        walk(&mut picker, &idx, &log, &mut seen);
        assert_eq!(seen.len(), 2300);
        picker.query = "期待値".into();
        picker.page(2290);
        let last = picker.results(&idx, &log, "a.yu", "book", None, None);
        assert_eq!(last.count, 2300);
        assert_eq!(last.rows.len(), 10);
        assert!(matches!(last.rows[9].pick, Pick::Local(2301)));
        picker.reset();
        picker.query = "積分 期待値 第２２８７回".into();
        picker.kind = Some(Kind::Proof);
        let start = Instant::now();
        for _ in 0..100 {
            let rows = picker.results(&idx, &log, "a.yu", "book", None, None);
            assert_eq!(rows.count, 1);
            assert!(matches!(rows.rows[0].pick, Pick::Local(2289)));
        }
        eprintln!(
            "{} pages, build {:?}, mean query {:?}",
            idx.rows.len(),
            built,
            start.elapsed() / 100
        );
    }
    #[test]
    fn bookmarks_survive_reflow_and_ambiguous_uses_do_not_auto_jump() {
        let a = sample(3, 0);
        let mut b = sample(3, 1);
        let v = Visit::new(&a, 4, "a.yu", "book", Some(21));
        assert_eq!(b.resolve(&v), vec![4]);
        b.rows[3].body = b.rows[4].body.clone();
        assert_eq!(b.resolve(&v), vec![3, 4]);
        b.rows[3].labels.clear();
        b.rows[4].labels.clear();
        assert!(b.resolve(&v).is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("marks.json");
        let mut log = Ledger::default();
        log.add(v.clone());
        log.stars.push(v.clone());
        log.pins.push(v.clone());
        log.paused = true;
        log.add(Visit::new(&a, 2, "a.yu", "book", None));
        log.save(&path).unwrap();
        let stored = Ledger::load(&path).unwrap();
        assert_eq!(stored.history.len(), 1);
        assert!(stored.pins.is_empty());
        assert_eq!(stored.stars.len(), 1);
        assert!(stored.history[0].same(&v));
        assert!(stored.paused);
    }
    #[test]
    fn use_filters_combine_kind_visit_and_query() {
        let a = sample(3, 0);
        let mut log = Ledger::default();
        log.add(Visit::new(&a, 3, "a.yu", "book", None));
        let mut m = Picker::new(Pane::Uses, Some(1));
        m.period = 4;
        m.kind = Some(Kind::Proof);
        m.query = "期待値".into();
        let r = m.results(&a, &log, "a.yu", "book", None, None);
        assert_eq!(r.count, 1);
        assert!(matches!(r.rows[0].pick, Pick::Local(3)));
        m.period = 5;
        assert_eq!(m.results(&a, &log, "a.yu", "book", None, None).count, 2);
    }
}
