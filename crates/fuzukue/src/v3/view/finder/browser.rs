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

// Only split a complete section number. A year, ordinary digits inside
// a title or an unnumbered heading must not disappear into a narrow column.
pub(super) fn contents_parts(title: &str) -> (&str, &str) {
    let Some((prefix, rest)) = title.split_once(char::is_whitespace) else {
        return ("", title);
    };
    let n = prefix.trim_end_matches('.');
    let numeric = n.len() <= 10
        && n.split('.').all(|part| {
            !part.is_empty() && part.len() <= 3 && part.bytes().all(|b| b.is_ascii_digit())
        });
    let chapter = prefix
        .strip_prefix('第')
        .and_then(|s| s.strip_suffix('章'))
        .is_some_and(|s| !s.is_empty() && s.len() <= 3 && s.bytes().all(|b| b.is_ascii_digit()));
    if (numeric || chapter) && !rest.trim().is_empty() {
        (prefix, rest.trim_start())
    } else {
        ("", title)
    }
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
        let mut widths = [0f32; 4];
        for item in rows.iter().filter(|item| !item.group) {
            let title = idx.topic(item.index);
            let (num, _) = contents_parts(&title);
            let col = &mut widths[(item.level.clamp(1, 4) - 1) as usize];
            if !num.is_empty() {
                let units = num
                    .chars()
                    .map(|c| {
                        if c == '.' {
                            4.5
                        } else if c.is_ascii() {
                            8.5
                        } else {
                            13.
                        }
                    })
                    .sum::<f32>();
                *col = col.max(units + 6.);
            }
        }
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
                        .h(px(38.))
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
                    let title = idx.topic(i);
                    let (number, display) = contents_parts(&title);
                    let caption = h_flex()
                        .items_start()
                        .flex_1()
                        .min_w_0()
                        .line_height(px(16.))
                        .when(!number.is_empty(), |v| {
                            v.child(
                                div()
                                    .w(px(widths[(level.clamp(1, 4) - 1) as usize]))
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .child(number.to_owned()),
                            )
                        });
                    let hover = idx.clone();
                    let popup = owner.clone();
                    let page = r.site.page + 1;
                    line = line.child(
                        cell.child(
                            caption.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .line_height(px(16.))
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .overflow_hidden()
                                    .child(display.to_owned()),
                            ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .child(page.to_string()),
                        )
                        .on_hover(move |over, w, cx| {
                            let _ = popup.update(cx, |s, cx| {
                                if Arc::ptr_eq(&s.navigator.index, &hover) {
                                    s.peek_hover(i, None, *over, w, cx)
                                }
                            });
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
            let query = std::mem::take(&mut d.list.query);
            d.list = Picker::new(d.list.pane, d.list.at);
            d.list.query = query;
            d.filters = false;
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
                if self.study_restricted() && (m.body.protected() || m.body.destination.is_empty())
                {
                    continue;
                }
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
    pub(crate) fn toggle_search(&mut self, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let d = &mut self.navigator.dock;
        if let Some(before) = d.saved_list.take() {
            let query = std::mem::replace(&mut d.list, before.list);
            d.search = Some((query, d.filters));
            d.filters = before.filters;
            d.work = before.work;
            d.side_log = before.side;
            d.columns.visible[0] = before.visible;
            d.last_side = before.last;
            d.native[0] = before.native;
            d.columns.notes[0] = before.notes;
            d.follow = before.follow;
            if d.query
                .as_ref()
                .is_some_and(|q| q.read(cx).focus_handle(cx).is_focused(w))
            {
                w.blur(cx);
            }
        } else {
            let (search, filters) = d
                .search
                .take()
                .unwrap_or_else(|| (Picker::new(Pane::Find, None), false));
            let prior = std::mem::replace(&mut d.list, search);
            d.saved_list = Some(SearchReturn {
                list: prior,
                filters: d.filters,
                work: d.work,
                side: d.side_log,
                visible: d.columns.visible[0],
                last: d.last_side,
                native: d.native[0],
                notes: d.columns.notes[0],
                follow: d.follow,
            });
            d.show(0);
            let rescan = if d.list.scope != Scope::Here
                && d.list.scan.borrow().rows.is_empty()
                && !d.list.scan.borrow().pending
            {
                Some((d.list.scope == Scope::Project, d.list.scan.clone()))
            } else {
                None
            };
            d.filters = filters;
            d.work = false;
            d.side_log = false;
            d.follow = false;
            if let Some(q) = &d.query {
                let text = d.list.query.clone();
                q.update(cx, |e, cx| {
                    if e.value().as_str() != text {
                        e.set_value(text, w, cx);
                    }
                    e.focus(w, cx)
                });
            }
            if let Some((project, scan)) = rescan {
                self.scan(project, scan, cx);
            }
        }
        cx.notify();
    }
    pub(crate) fn reading_key(
        &mut self,
        e: &gpui_kit::Keystroke,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        if !self.columns_active()
            || !self.nav_live(cx)
            || w.has_active_dialog(cx)
            || w.has_marked_text(cx)
            || self.paper.read(cx).composing()
            || self.dialogue()
            || self.paper.read(cx).slides()
        {
            return false;
        }
        let key = e.key.as_str();
        let m = e.modifiers;
        let d = &self.navigator.dock;
        let open = d.saved_list.is_some();
        let focused = d
            .query
            .as_ref()
            .is_some_and(|q| q.read(cx).focus_handle(cx).is_focused(w));
        if key == "escape" && open {
            self.toggle_search(w, cx);
            return true;
        }
        if (if cfg!(target_os = "macos") {
            m.platform && !m.control
        } else {
            m.control && !m.platform
        }) && !m.alt
            && !m.shift
        {
            if key == "f" {
                if !open {
                    self.toggle_search(w, cx)
                } else if let Some(q) = &d.query {
                    q.update(cx, |e, cx| e.focus(w, cx));
                }
                return true;
            }
            if matches!(key, "[" | "]")
                && (w.focused(cx).is_none()
                    || self.source.read(cx).focus_handle(cx).is_focused(w)
                        && !self.navigator.writing)
            {
                self.history_move(key == "]", w, cx);
                return true;
            }
        }
        if !open
            || !focused
            || m.alt
            || m.control
            || m.platform
            || !matches!(key, "up" | "down" | "enter")
        {
            return false;
        }
        let nav = &self.navigator;
        let rows = d
            .list
            .results(
                &nav.index,
                &nav.ledger,
                &self.file,
                self.tab_app(),
                self.nav_here(cx),
                nav.origin,
            )
            .rows;
        let n = d.list.selected.min(rows.len().saturating_sub(1));
        if key == "enter" {
            if let Some(row) = rows.get(n) {
                self.browser_pick(row.pick.clone(), Pane::Find, m.shift, w, cx)
            }
        } else {
            let next = if key == "up" {
                n.saturating_sub(1)
            } else {
                (n + 1).min(rows.len().saturating_sub(1))
            };
            let d = &mut self.navigator.dock;
            d.list.selected = next;
            if next > 0 {
                d.list.expanded = true;
            }
            d.search_scroll.scroll_to_item(next);
        }
        cx.notify();
        true
    }
    pub(super) fn browser(&self, cx: &Cx) -> AnyElement {
        let nav = &self.navigator;
        let d = &nav.dock;
        let idx = &nav.index;
        let here = self.nav_here(cx);
        let mut root = v_flex().size_full().min_h_0().gap_1().p_2();
        let searching = d.saved_list.is_some();
        let mut tabs = h_flex().flex_none().flex_wrap();
        if searching {
            if let Some(input) = &d.query {
                tabs = tabs.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Field::new(input).aria_label(tr!("nav-query"))),
                );
            }
            tabs = tabs.child(btn("close-search", "×", false, cx, Self::toggle_search));
        } else {
            for (pane, title, key) in [
                (Pane::Trail, tr!("nav-trail"), "history"),
                (Pane::Contents, tr!("v3-paper-contents"), "contents"),
                (Pane::Find, tr!("nav-index"), "index"),
            ] {
                let on = d.list.pane == pane || pane == Pane::Trail && d.list.pane == Pane::Marks;
                tabs = tabs.child(btn(
                    &format!("browse-{pane:?}"),
                    title,
                    on,
                    cx,
                    move |s, w, cx| {
                        if w.has_marked_text(cx) || s.paper.read(cx).composing() {
                            return;
                        }
                        let d = &mut s.navigator.dock;
                        d.pick_tab(pane, None);
                        d.last_heading.set(None);
                        d.columns.start_pane = key.into();
                        s.save_columns();
                    },
                ));
            }
            tabs = tabs.child(btn("open-search", "🔍", false, cx, Self::toggle_search));
        }
        root = root.child(tabs);
        if !searching && d.list.pane == Pane::Trail && !d.past && !d.work {
            return root.child(self.current_path(cx)).into_any_element();
        }
        if !searching && (d.work || matches!(d.list.pane, Pane::Trail | Pane::Marks)) {
            let title = if d.work {
                tr!("route-work")
            } else if d.list.pane == Pane::Marks {
                tr!("route-saved")
            } else {
                tr!("route-past")
            };
            root = root.child(action(
                "close-archive",
                format!("⌄  {title}"),
                true,
                cx,
                |d| d.pick_tab(Pane::Trail, None),
            ));
        }
        let mut list = v_flex()
            .id(if searching {
                "search-list"
            } else {
                "dock-list"
            })
            .when(searching, |list| list.track_scroll(&d.search_scroll))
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
                    short(&r.safe_caption(), 40)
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
        if !searching && p.pane == Pane::Find && !d.filters && p.query.is_empty() {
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
            if p.pane == Pane::Trail {
                list = list
                    .child(btn(
                        "session-trail",
                        if nav.ledger.session_only {
                            tr!("route-session")
                        } else {
                            tr!("route-device")
                        },
                        nav.ledger.session_only,
                        cx,
                        |s, _, _| {
                            let nav = &mut s.navigator;
                            if let Some(path) = nav.path.as_deref() {
                                if let Err(err) = nav.ledger.toggle_retention(path) {
                                    s.status = err.to_string();
                                }
                            }
                        },
                    ))
                    .child(btn(
                        "pause-trail",
                        if nav.ledger.paused {
                            tr!("nav-resume")
                        } else {
                            tr!("nav-pause")
                        },
                        nav.ledger.paused,
                        cx,
                        |s, _, _| {
                            s.navigator.ledger.paused ^= true;
                            s.nav_save()
                        },
                    ));
            }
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
        // A number usually names one destination. Keep all other matches
        // accessible without repeating each use below its group.
        let numbered=searching && !d.filters && start==0 && total>1 && p.drill.is_empty()
            && results.rows.first().is_some_and(|r|matches!(r.pick,Pick::Local(k)
                if idx.rows[k].numbered_match(&fold(&p.query).split_whitespace().collect::<String>())));
        let compact = numbered && !p.expanded && p.selected == 0;
        if !compact && results.adjacent.iter().any(Option::is_some) {
            let mut matches = h_flex().flex_none().flex_wrap().gap_1();
            for (j, item) in results.adjacent.iter().enumerate() {
                if let Some((n, k)) = *item {
                    let heading = if j == 0 {
                        tr!("step-prev", unit = tr!("step-match"))
                    } else {
                        tr!("step-next", unit = tr!("step-match"))
                    };
                    let edition = idx.clone();
                    matches = matches.child(btn(
                        &format!("match-{j}"),
                        format!("{heading} {n}/{total}"),
                        false,
                        cx,
                        move |s, w, cx| {
                            if Arc::ptr_eq(&edition, &s.navigator.index) {
                                s.navigate_to(None, edition.rows[k].site, w, cx)
                            }
                        },
                    ));
                }
            }
            list = list.child(matches);
        }
        let mut pages = h_flex()
            .flex_wrap()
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
                    format!("{title} {}–{}", offset + 1, (offset + LIMIT).min(total)),
                    true,
                    cx,
                    move |d| {
                        d.follow = false;
                        d.list.page(offset)
                    },
                ));
            }
        }
        if compact {
            pages = h_flex().flex_none();
        }
        for (j, item) in results.rows.into_iter().enumerate() {
            if j == 1 && numbered {
                list = list.child(action(
                    "more-found",
                    format!(
                        "{} {} · {}",
                        if compact { "›" } else { "⌄" },
                        tr!("route-more"),
                        total - 1
                    ),
                    false,
                    cx,
                    |d| {
                        d.list.expanded = !(d.list.expanded || d.list.selected > 0);
                        d.list.selected = 0;
                    },
                ));
                if compact {
                    break;
                }
            }
            let mut row = h_flex().w_full().flex_none().gap_1().py_1();
            let mut marked = searching && p.selected == j;
            if let Pick::Local(i) = &item.pick {
                let i = *i;
                marked |= !searching && here == Some(i);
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
                        if searching {
                            s.navigator.dock.list.selected = j;
                        }
                        s.browser_pick(pick.clone(), pane, false, w, cx)
                    }
                }));
            let cell = if let Pick::Local(i) = &item.pick {
                let i = *i;
                let hover = idx.clone();
                cell.on_hover(cx.listener(move |s, over: &bool, w, cx| {
                    if Arc::ptr_eq(&hover, &s.navigator.index) {
                        s.peek_hover(i, None, *over, w, cx)
                    }
                }))
            } else {
                cell
            };
            row = row.child(cell);
            if let Pick::Saved(v) = &item.pick {
                if pane == Pane::Trail {
                    let v = v.clone();
                    let side = d.side_log;
                    row = row.child(btn(
                        &format!("remove-visit-{j}"),
                        "×",
                        false,
                        cx,
                        move |s, _, _| {
                            let l = &mut s.navigator.ledger;
                            if l.session_only {
                                l.forgotten.push((
                                    v.app.clone(),
                                    v.file.clone(),
                                    v.revision.clone(),
                                    v.index,
                                    v.time,
                                ));
                            }
                            let log = if side {
                                &mut l.side_history
                            } else {
                                &mut l.history
                            };
                            if let Some(n) = log
                                .iter()
                                .rposition(|a| a.same(&v) && a.time == v.time && a.app == v.app)
                            {
                                log.remove(n);
                            }
                            s.navigator.dock.list.reset();
                            s.nav_save();
                        },
                    ));
                }
            }
            let first =
                if searching && j == 0 && start == 0 && !p.query.is_empty() && p.drill.is_empty() {
                    match &item.pick {
                        Pick::Local(k) => Some(*k),
                        _ => None,
                    }
                } else {
                    None
                };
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
            if let Some(k) = first {
                let uses = idx
                    .uses(k)
                    .filter(|j| !idx.hidden.contains(j))
                    .collect::<Vec<_>>();
                let proofs = idx
                    .proof_map
                    .get(&k)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|j| !idx.hidden.contains(j))
                    .collect::<Vec<_>>();
                for (id, title, group) in [
                    ("found-uses", tr!("nav-uses"), uses),
                    ("found-proofs", tr!("nav-proof"), proofs),
                ] {
                    if !group.is_empty() {
                        list = list.child(action(
                            id,
                            format!("› {title} · {}", group.len()),
                            false,
                            cx,
                            move |d| {
                                d.list.page(0);
                                d.list.drill.push(group.clone());
                            },
                        ));
                    }
                }
            }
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
    fn contents_columns_keep_titles_intact() {
        assert_eq!(contents_parts("1.2.3　短い見出し"), ("1.2.3", "短い見出し"));
        assert_eq!(contents_parts("第12章　まとめ"), ("第12章", "まとめ"));
        assert_eq!(
            contents_parts("2.10. A longer heading"),
            ("2.10.", "A longer heading")
        );
        for name in ["2027 年の計画", "2つの条件", "付録 A", "1.2.3", "1..2 X"] {
            assert_eq!(contents_parts(name), ("", name));
        }
    }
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
