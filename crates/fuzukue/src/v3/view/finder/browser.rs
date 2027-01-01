use super::*;

fn action(
    id: &str,
    title: impl Into<String>,
    active: bool,
    cx: &Cx,
    f: impl Fn(&mut Dock) + 'static,
) -> AnyElement {
    btn(id, title, active, cx, move |s, w, cx| {
        if !w.has_marked_text(cx) && !s.paper.read(cx).composing() {
            f(&mut s.navigator.dock)
        }
    })
}
fn filtered(
    id: &str,
    title: impl Into<String>,
    active: bool,
    cx: &Cx,
    f: impl Fn(&mut Picker) + 'static,
) -> AnyElement {
    action(id, title, active, cx, move |d| {
        d.list.reset();
        d.follow = false;
        f(&mut d.list)
    })
}

#[derive(Clone, Copy)]
struct Branch {
    index: usize,
    foldable: bool,
    closed: bool,
    level: i8,
    group: bool,
}
fn outline(d: &Dock, idx: &Index, here: Option<usize>) -> (Vec<Branch>, Option<usize>) {
    let here = here.and_then(|i| idx.heading(i));
    let mut rows = vec![];
    let mut skip = None;
    let mut current = None;
    let mut extra = false;
    let mut extra_parent = None;
    let long = idx.headings.len() > 160;
    let mut ancestors = Vec::new();
    if let Some(h) = here {
        let mut level = i8::MAX;
        let n = idx.headings.partition_point(|&k| k <= h);
        for &k in idx.headings[..n].iter().rev() {
            if idx.rows[k].level < level {
                ancestors.push(k);
                level = idx.rows[k].level;
            }
            if level <= 1 {
                break;
            }
        }
    }
    for (pos, &i) in idx.headings.iter().enumerate() {
        let level = idx.rows[i].level;
        if skip.is_some_and(|l| level > l) {
            continue;
        }
        skip = None;
        let child = idx
            .headings
            .get(pos + 1)
            .is_some_and(|&k| idx.rows[k].level > level);
        let on_path = ancestors.contains(&i);
        let special = idx.supplements.contains(&i);
        if !special {
            extra = false;
        }
        if special && !d.expanded {
            if !extra {
                extra_parent = Some(i);
                rows.push(Branch {
                    index: i,
                    level,
                    group: true,
                    foldable: true,
                    closed: !d.extras.contains(&i),
                });
            }
            extra = true;
            if !extra_parent.is_some_and(|k| d.extras.contains(&k)) {
                if on_path {
                    current = rows.len().checked_sub(1);
                }
                skip = Some(level);
                continue;
            }
        }
        let default_close =
            !d.expanded && (level >= 2 || idx.initially_folded.contains(&i) || (long && !on_path));
        let closed =
            child && (d.collapsed.contains(&i) || (default_close && !d.opened.contains(&i)));
        if on_path {
            current = Some(rows.len());
        }
        rows.push(Branch {
            index: i,
            level,
            group: false,
            foldable: child,
            closed,
        });
        if closed {
            skip = Some(level);
        }
    }
    (rows, current)
}
impl Desk {
    fn contents_list(&self, here: Option<usize>, cx: &Cx) -> AnyElement {
        use gpui_kit::{uniform_list, ScrollStrategy};
        let idx = self.navigator.index.clone();
        let dock = &self.navigator.dock;
        let (rows, marked) = outline(dock, &idx, here);
        if dock.follow && dock.last_heading.replace(marked) != marked {
            if let Some(n) = marked {
                dock.outline_scroll
                    .scroll_to_item(n.saturating_sub(3), ScrollStrategy::Top);
            }
        }
        let owner = cx.weak_entity();
        uniform_list("reading-order", rows.len(), move |range, _, _| {
            range
                .map(|j| {
                    let Branch {
                        index: i,
                        closed,
                        group,
                        foldable,
                        level,
                    } = rows[j];
                    let r = &idx.rows[i];
                    let action = owner.clone();
                    let edition = idx.clone();
                    let toggle =
                        move |_: &gpui_kit::ClickEvent, w: &mut Window, cx: &mut gpui_kit::App| {
                            let _ = action.update(cx, |s, cx| {
                                if !Arc::ptr_eq(&edition, &s.navigator.index)
                                    || w.has_marked_text(cx)
                                    || s.paper.read(cx).composing()
                                {
                                    return;
                                }
                                let d = &mut s.navigator.dock;
                                d.follow = false;
                                if group {
                                    if !d.extras.insert(i) {
                                        d.extras.remove(&i);
                                    }
                                } else if closed {
                                    d.collapsed.remove(&i);
                                    d.opened.insert(i);
                                } else {
                                    d.opened.remove(&i);
                                    d.collapsed.insert(i);
                                }
                                cx.notify()
                            });
                        };
                    let mut line = h_flex()
                        .id(("toc-row", j))
                        .h(px(32.))
                        .w_full()
                        .min_w_0()
                        .rounded_md()
                        .pl(px(3. + (level.clamp(1, 4) - 1) as f32 * 11.))
                        .text_size(px(13.))
                        .when(marked == Some(j), |v| {
                            v.bg(rgb(0xe8f4f1)).text_color(rgb(GREEN))
                        })
                        .when(level == 1, |v| v.font_semibold().text_color(rgb(GREEN)));
                    let arrow = div().w(px(18.)).flex_none().text_color(rgb(MUTED));
                    if foldable {
                        line = line.child(
                            arrow
                                .id(("toc-fold", j))
                                .cursor_pointer()
                                .child(if closed { "▸" } else { "▾" })
                                .on_click(toggle.clone()),
                        );
                    } else {
                        line = line.child(arrow);
                    }
                    let cell = h_flex()
                        .id(("toc-name", j))
                        .min_w_0()
                        .flex_1()
                        .h_full()
                        .cursor_pointer()
                        .hover(|v| v.bg(rgb(SOFT)));
                    if group {
                        return line.child(cell.child(tr!("nav-extra")).on_click(toggle));
                    }
                    let action = owner.clone();
                    let edition = idx.clone();
                    let title = if idx.initially_folded.contains(&i) {
                        r.caption()
                    } else {
                        r.safe_caption()
                    };
                    let display = if level > 2 {
                        title
                            .split_once('　')
                            .filter(|(n, _)| n.chars().all(|c| c.is_ascii_digit() || c == '.'))
                            .map(|(_, t)| t)
                            .unwrap_or(&title)
                    } else {
                        &title
                    };
                    let page = r.site.page + 1;
                    line = line.child(
                        cell.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(display.to_owned()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(page.to_string()),
                        )
                        .tooltip(move |w, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(title.clone()).build(w, cx)
                        })
                        .on_click(move |_, w, cx| {
                            let _ = action.update(cx, |s, cx| {
                                if Arc::ptr_eq(&edition, &s.navigator.index) {
                                    s.browser_pick(Pick::Local(i), Pane::Contents, false, w, cx);
                                }
                            });
                        }),
                    );
                    let action = owner.clone();
                    let edition = idx.clone();
                    line.child(
                        div()
                            .id(("toc-side", j))
                            .w(px(23.))
                            .pl_1()
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .child("◫")
                            .tooltip(|w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tr!("nav-open-side"))
                                    .build(w, cx)
                            })
                            .on_click(move |_, w, cx| {
                                let _ = action.update(cx, |s, cx| {
                                    if Arc::ptr_eq(&edition, &s.navigator.index) {
                                        s.browser_pick(Pick::Local(i), Pane::Contents, true, w, cx);
                                    }
                                });
                            }),
                    )
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&dock.outline_scroll)
        .min_h_0()
        .flex_1()
        .into_any_element()
    }
    pub(crate) fn follow_body(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let d = &mut self.navigator.dock;
        d.pick_tab(Pane::Contents, None);
        d.collapsed.clear();
        d.last_heading.set(None);
        d.list.query.clear();
        if let Some(input) = &d.query {
            input.update(cx, |e, cx| e.set_value("", w, cx))
        }
        self.save_columns();
        cx.notify();
    }
    fn browser_filters(&self, cx: &Cx) -> AnyElement {
        let d = &self.navigator.dock;
        let p = &d.list;
        let mut row = h_flex().flex_none().flex_wrap().gap_1();
        if p.pane == Pane::Find || (p.pane == Pane::Contents && !p.query.is_empty()) {
            for (scope, title) in [
                (Scope::Here, tr!("nav-local")),
                (Scope::Tabs, tr!("nav-tabs")),
                (Scope::Project, tr!("nav-project")),
            ] {
                row = row.child(btn(
                    &format!("scope-{title}"),
                    title,
                    p.scope == scope,
                    cx,
                    move |s, _, cx| {
                        let list = &mut s.navigator.dock.list;
                        list.reset();
                        list.scope = scope;
                        list.app = None;
                        list.scan = Default::default();
                        if scope != Scope::Here {
                            let scan = list.scan.clone();
                            s.scan(scope == Scope::Project, scan, cx);
                        }
                    },
                ));
            }
        }
        if matches!(p.pane, Pane::Trail | Pane::Marks) || p.scope != Scope::Here {
            row = row.child(filtered(
                "app-every",
                tr!("nav-allapps"),
                p.app.is_none(),
                cx,
                |p| p.app = None,
            ));
            for app in &self.apps {
                let key = app.key.clone();
                row = row.child(filtered(
                    &format!("app-{key}"),
                    app.name.clone(),
                    p.app.as_ref() == Some(&key),
                    cx,
                    move |p| p.app = Some(key.clone()),
                ));
            }
        }
        for k in Kind::ALL {
            if p.pane == Pane::Find
                && p.scope == Scope::Here
                && !self.navigator.index.kinds.contains(&k)
            {
                continue;
            }
            row = row.child(filtered(
                &format!("kind-{k:?}"),
                k.name(),
                p.kind == Some(k),
                cx,
                move |p| p.kind = (p.kind != Some(k)).then_some(k),
            ));
        }
        for (j, title) in [
            tr!("nav-today"),
            tr!("nav-yesterday"),
            tr!("nav-week"),
            tr!("nav-seen"),
            tr!("nav-new"),
        ]
        .into_iter()
        .enumerate()
        {
            row = row.child(filtered(
                &format!("time-{j}"),
                title,
                p.period == j + 1,
                cx,
                move |p| p.period = if p.period == j + 1 { 0 } else { j + 1 },
            ))
        }
        if !matches!(p.pane, Pane::Trail | Pane::Marks) && p.scope == Scope::Here {
            for (j, title) in [
                tr!("nav-section"),
                tr!("nav-chapter"),
                tr!("nav-before"),
                tr!("nav-after"),
            ]
            .into_iter()
            .enumerate()
            {
                row = row.child(filtered(
                    &format!("pos-{j}"),
                    title,
                    p.position == j + 1,
                    cx,
                    move |p| p.position = if p.position == j + 1 { 0 } else { j + 1 },
                ))
            }
        }
        row.child(action("dock-reset", tr!("nav-reset"), false, cx, |d| {
            d.pick_tab(d.list.pane, d.list.at)
        }))
        .into_any_element()
    }
    fn browser_work(&self, cx: &Cx) -> AnyElement {
        let nav = &self.navigator;
        let query = fold(&nav.dock.list.query);
        let mut list = v_flex().gap_1().child(btn(
            "dock-capture",
            tr!("nav-save-work"),
            true,
            cx,
            |s, _, cx| s.capture_workspace(true, cx),
        ));
        for (saved, marks) in [(true, &nav.ledger.work), (false, &nav.ledger.recent)] {
            list = list.child(
                label(if saved {
                    tr!("nav-marks")
                } else {
                    tr!("nav-restore")
                })
                .pt_2(),
            );
            for (i, m) in marks.iter().enumerate().rev() {
                let name = format!(
                    "{} · {} · {}",
                    m.mode,
                    fuzukue_v3::leaf(&m.body.file),
                    m.body.safe_name()
                );
                if !query.split_whitespace().all(|q| fold(&name).contains(q)) {
                    continue;
                }
                let mark = m.clone();
                let mut row = v_flex()
                    .flex_none()
                    .p_1()
                    .child(div().text_sm().child(name))
                    .child(label(format!(
                        "{}  p.{}",
                        m.body.when(),
                        m.body.site.page + 1
                    )));
                let mut buttons = h_flex().child(btn(
                    &format!("restore-{saved}-{i}"),
                    tr!("nav-restore"),
                    false,
                    cx,
                    move |s, w, cx| s.restore_work(mark.clone(), w, cx),
                ));
                if saved {
                    buttons = buttons.child(btn(
                        &format!("forget-{i}"),
                        tr!("nav-discard"),
                        false,
                        cx,
                        move |s, _, _| {
                            let list = &mut s.navigator.ledger.work;
                            if i < list.len() {
                                list.remove(i);
                                s.nav_save()
                            }
                        },
                    ));
                }
                row = row.child(buttons);
                list = list.child(row);
            }
        }
        list.into_any_element()
    }
    pub(super) fn browser(&self, cx: &Cx) -> AnyElement {
        let nav = &self.navigator;
        let d = &nav.dock;
        let idx = &nav.index;
        let here = self.nav_here(cx);
        let mut root = v_flex().size_full().min_h_0().gap_1().p_2();
        if let Some(input) = &d.query {
            root = root.child(Field::new(input).aria_label(tr!("nav-query")))
        }
        let mut tabs = h_flex().flex_none().flex_wrap();
        for pane in [Pane::Contents, Pane::Find, Pane::Trail] {
            tabs = tabs.child(btn(
                &format!("browse-{pane:?}"),
                if pane == Pane::Find {
                    tr!("nav-index")
                } else {
                    pane.title()
                },
                if pane == Pane::Trail {
                    d.work || matches!(d.list.pane, Pane::Trail | Pane::Marks)
                } else {
                    !d.work && d.list.pane == pane
                },
                cx,
                move |s, w, cx| {
                    if w.has_marked_text(cx) || s.paper.read(cx).composing() {
                        return;
                    }
                    let d = &mut s.navigator.dock;
                    d.pick_tab(pane, None);
                    if pane == Pane::Contents {
                        d.list.query.clear();
                        d.last_heading.set(None);
                        if let Some(field) = &d.query {
                            field.update(cx, |e, cx| e.set_value("", w, cx));
                        }
                    }
                },
            ));
        }
        root = root.child(tabs);
        if d.work || matches!(d.list.pane, Pane::Trail | Pane::Marks) {
            let tabs = h_flex()
                .flex_none()
                .flex_wrap()
                .child(action(
                    "trail-all",
                    tr!("nav-trail"),
                    !d.work && d.list.pane == Pane::Trail,
                    cx,
                    |d| d.pick_tab(Pane::Trail, None),
                ))
                .child(action(
                    "trail-marks",
                    tr!("nav-marks"),
                    !d.work && d.list.pane == Pane::Marks,
                    cx,
                    |d| d.pick_tab(Pane::Marks, None),
                ))
                .child(action(
                    "dock-workspaces",
                    tr!("nav-workspace"),
                    d.work,
                    cx,
                    |d| d.work = true,
                ));
            root = root.child(tabs);
        }
        let mut list = v_flex()
            .id("dock-list")
            .w_full()
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .gap_1();
        if d.work {
            return root
                .child(list.child(self.browser_work(cx)))
                .into_any_element();
        }
        let mut p = d.list.clone();
        if p.pane == Pane::Contents && !p.query.is_empty() {
            p.pane = Pane::Find;
        }
        let mut filters = h_flex().flex_none().flex_wrap();
        if p.pane == Pane::Contents {
            filters = filters
                .child(btn(
                    "dock-here",
                    tr!("nav-follow"),
                    d.follow,
                    cx,
                    Self::follow_body,
                ))
                .child(action(
                    "dock-more",
                    tr!("nav-expand"),
                    d.expanded,
                    cx,
                    |d| {
                        d.expanded ^= true;
                        d.opened.clear();
                        d.collapsed.clear();
                        d.last_heading.set(None);
                        d.list.reset()
                    },
                ));
        } else {
            filters = filters.child(action(
                "browser-filter",
                tr!("nav-filter"),
                d.filters || p.kind.is_some() || p.position > 0 || p.period > 0,
                cx,
                |d| d.filters ^= true,
            ));
            if p.pane == Pane::Marks {
                if let Some(i) = here {
                    for (pin, icon) in [(false, "★"), (true, "⚑")] {
                        let v = self.nav_visit(i, cx);
                        let set = if pin {
                            &nav.ledger.pins
                        } else {
                            &nav.ledger.stars
                        };
                        let on = set.iter().any(|a| a.same(&v));
                        filters = filters.child(btn(
                            &format!("save-{pin}"),
                            format!(
                                "{icon} {}",
                                if pin { tr!("nav-pin") } else { tr!("nav-star") }
                            ),
                            on,
                            cx,
                            move |s, _, cx| {
                                if !s.nav_live(cx) || v.revision != s.navigator.index.revision {
                                    return;
                                }
                                let l = &mut s.navigator.ledger;
                                let set = if pin { &mut l.pins } else { &mut l.stars };
                                if on {
                                    set.retain(|a| !a.same(&v))
                                } else {
                                    set.push(v.clone())
                                }
                                s.nav_save();
                            },
                        ));
                    }
                }
            }
            if p.pane == Pane::Trail {
                filters = filters.child(action("side-log", tr!("nav-side"), d.side_log, cx, |d| {
                    d.side_log ^= true;
                    d.list.reset()
                }))
            }
            if matches!(p.pane, Pane::Trail | Pane::Marks | Pane::Find) {
                let pane = p.pane;
                filters = filters.child(btn(
                    "browse-more",
                    tr!("nav-more"),
                    false,
                    cx,
                    move |s, w, cx| s.show_nav(pane, w, cx),
                ));
            }
        }
        if matches!(p.pane, Pane::Uses | Pane::Related) {
            if let Some(r) = p.at.and_then(|i| idx.rows.get(i)) {
                root = root.child(label(format!(
                    "{} · {}",
                    p.pane.title(),
                    short(&r.caption(), 40)
                )));
            }
        }
        if !p.drill.is_empty() {
            filters = filters.child(action("browse-up", tr!("nav-back-to"), true, cx, |d| {
                d.list.drill.pop();
                d.list.page(0)
            }));
        }
        root = root.child(filters);
        if p.pane == Pane::Contents {
            return root.child(self.contents_list(here, cx)).into_any_element();
        }
        if p.pane == Pane::Find && !d.filters && p.query.is_empty() {
            let mut types = h_flex().flex_wrap().flex_none();
            for &k in &idx.kinds {
                if matches!(k, Kind::Text | Kind::Heading) {
                    continue;
                }
                types = types.child(filtered(
                    &format!("type-{k:?}"),
                    k.name(),
                    p.kind == Some(k),
                    cx,
                    move |p| p.kind = (p.kind != Some(k)).then_some(k),
                ));
            }
            root = root.child(types);
        }
        if d.filters {
            list = list.child(self.browser_filters(cx));
        }
        if p.scan.borrow().pending {
            list = list.child(label(tr!("nav-loading")));
        }
        if p.scan.borrow().partial {
            list = list.child(label(tr!("nav-incomplete")));
        }
        let results = if d.side_log && p.pane == Pane::Trail {
            let side = Ledger {
                history: nav.ledger.side_history.clone(),
                ..Default::default()
            };
            p.results(idx, &side, &self.file, self.tab_app(), here, nav.origin)
        } else {
            p.results(
                idx,
                &nav.ledger,
                &self.file,
                self.tab_app(),
                here,
                nav.origin,
            )
        };
        let start = p.offset;
        let end = start + results.rows.len();
        let total = results.count;
        let mut pages = h_flex()
            .flex_none()
            .gap_1()
            .child(label(if total == 0 {
                tr!("nav-empty").into()
            } else {
                format!("{}–{} / {}", start + 1, end, total)
            }))
            .child(div().flex_1());
        for (title, offset, ok) in [
            ("‹", start.saturating_sub(LIMIT), start > 0),
            ("›", end, end < total),
        ] {
            if ok {
                pages = pages.child(action(
                    &format!("pager-{title}"),
                    title,
                    true,
                    cx,
                    move |d| {
                        d.follow = false;
                        d.list.page(offset)
                    },
                ));
            }
        }
        for (j, item) in results.rows.into_iter().enumerate() {
            let mut row = h_flex().w_full().flex_none().gap_1().py_1();
            let mut marked = false;
            if let Pick::Local(i) = &item.pick {
                let i = *i;
                marked = here == Some(i);
            }
            let pick = item.pick.clone();
            let edition = idx.clone();
            let pane = p.pane;
            let title = if matches!(item.pick, Pick::Group(_)) {
                item.title
            } else {
                short(&item.title, 74)
            };
            let cell = v_flex()
                .id(("browse-item", j))
                .min_w_0()
                .flex_1()
                .rounded_md()
                .cursor_pointer()
                .p_1()
                .when(marked, |r| r.bg(rgb(SOFT)).text_color(rgb(GREEN)))
                .hover(|r| r.bg(rgb(0xeaf4f0)))
                .child(div().text_size(px(13.)).font_semibold().child(title))
                .child(label(item.detail).truncate())
                .on_click(cx.listener(move |s, _, w, cx| {
                    if Arc::ptr_eq(&edition, &s.navigator.index) {
                        s.browser_pick(pick.clone(), pane, false, w, cx)
                    }
                }));
            row = row.child(cell);
            if !matches!(item.pick, Pick::Group(_)) {
                let pick = item.pick;
                let edition = idx.clone();
                row = row.child(btn(
                    &format!("open-side-{j}"),
                    "◫",
                    false,
                    cx,
                    move |s, w, cx| {
                        if Arc::ptr_eq(&edition, &s.navigator.index) {
                            s.browser_pick(pick.clone(), pane, true, w, cx)
                        }
                    },
                ));
            }
            list = list.child(row);
        }
        root.child(pages)
            .child(line())
            .child(list)
            .into_any_element()
    }
    fn browser_pick(&mut self, pick: Pick, pane: Pane, preview: bool, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() || !self.nav_live(cx) {
            return;
        }
        let preview = preview || w.modifiers().shift;
        match pick {
            Pick::Group(group) => {
                let d = &mut self.navigator.dock;
                d.list.page(0);
                d.list.drill.push(group);
            }
            Pick::Local(i) if preview => {
                self.open_alongside(self.navigator.index.rows[i].site, w, cx)
            }
            Pick::Local(i) => {
                let idx = &self.navigator.index;
                let site = idx.rows[i].site;
                self.navigator.dock.columns.notes[1] = false;
                self.navigate_to(None, site, w, cx);
                if pane == Pane::Contents {
                    self.navigator.dock.follow = true;
                }
            }
            Pick::Saved(v) if preview && v.file == self.file && v.app == self.tab_app() => {
                if let [i] = self.navigator.index.resolve(&v).as_slice() {
                    let k = *i;
                    self.side_open(k, cx)
                } else {
                    self.status = tr!("nav-choose").into();
                    self.show_nav(Pane::Find, w, cx)
                }
            }
            Pick::Saved(v) if preview => {
                let d = &mut self.navigator.dock;
                d.show(1);
                d.other = None;
                d.view_pin = false;
                d.page = None;
                d.reveal = false;
                d.columns.spread = false;
                d.route.push(v);
            }
            Pick::Saved(v) => self.nav_open(Destination::Saved(v), w, cx),
            Pick::Other(e) if preview => {
                let d = &mut self.navigator.dock;
                d.show(1);
                d.view_pin = false;
                d.other_source = Some(d.list.scan.clone());
                d.columns.spread = false;
                d.other = Some(e);
            }
            Pick::Other(e) => self.nav_open(Destination::External(e), w, cx),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod outline_tests {
    use super::*;
    #[test]
    fn aliases_are_explicit_and_deeper_items_can_be_reached() {
        let targets: Vec<_> = [
            ("chapter", 1, "Chapter"),
            ("main", 2, "1.1　Topic"),
            ("detail", 3, "1.1.1　Step"),
            ("aside", 2, "Notes"),
            ("ending", 1, "Appendix"),
            ("extra", 2, "1.1　Test"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (key, level, title))| {
            serde_json::json!({
            "id":i+1,"level":level,"labels":[key],"title":title,"contents":[],"uses":[],
            "sites":[{"page":i,"top":10,"bottom":30,"left":20,"right":65}]})
        })
        .collect();
        let part = serde_json::from_value(serde_json::json!({"targets":targets})).unwrap();
        let idx=Index::new(vec![part],String::new(),6,200.,250.)
            .manuscript("// nav-volume: V7\n// nav-main: main\n// nav-fold: ending\n// nav-extra: aside\n...\n// nav-main: extra");
        assert_eq!(idx.aliases.len(), 1);
        assert_eq!(idx.aliases[&1], "V7.1.1");
        assert!(idx.rows[1].rank(&[&fold("V7.1.1")]).is_some());
        assert_eq!(idx.rows[1].caption(), "1.1　Topic");
        let mut dock = Dock::default();
        let (items, current) = outline(&dock, &idx, Some(2));
        assert_eq!(items.len(), 4);
        assert_eq!(current, Some(1));
        assert!(items[2].group);
        dock.opened.insert(1);
        assert_eq!(outline(&dock, &idx, Some(2)).1, Some(2));
        dock.expanded = true;
        assert_eq!(outline(&dock, &idx, None).0.len(), 6);
    }
}
