//! The argument and the page share a single, edition-bound address space.
use super::*;
use crate::waypoints::{excerpt, OverviewState};

fn scopes() -> [&'static str; 5] {
    [
        tr!("outline-para"),
        tr!("outline-sub"),
        tr!("outline-section"),
        tr!("outline-chapter"),
        tr!("outline-all"),
    ]
}
fn densities() -> [&'static str; 4] {
    [
        tr!("outline-skeleton"),
        tr!("outline-points"),
        tr!("outline-tab"),
        tr!("outline-detail"),
    ]
}

#[derive(Clone, Copy)]
struct Item {
    i: usize,
    fold: Option<bool>,
    depth: f32,
}
fn outline_rows(idx: &Index, center: usize, state: &OverviewState, c: &Columns) -> Vec<Item> {
    let mut list = Vec::new();
    let range = idx.range_for(center, state.scope.min(4));
    let mut closed = None;
    let here = idx.path(center, true);
    for i in range.clone() {
        let r = &idx.rows[i];
        if r.role != Role::Body {
            continue;
        }
        let heading = r.kind == Kind::Heading;
        if let Some(l) = closed {
            if !heading || r.level > l {
                continue;
            }
            closed = None
        }
        if state.scope != 0 && i != center && idx.proof_members.get(&i).is_some_and(|&k| k != i) {
            continue;
        }
        if idx.guarded(i, c) && !heading {
            continue;
        }
        let Some(a) = idx.argument.get(&i) else {
            if heading {
                list.push(Item {
                    i,
                    fold: None,
                    depth: 0.,
                })
            }
            continue;
        };
        let plain =
            r.kind == Kind::Text && r.number.is_empty() && a.name.is_empty() && a.role.is_empty();
        if plain
            && (a.excerpt.is_empty() && a.point.is_empty()
                || (state.density < 2 && state.scope != 0 && i != center && a.point.is_empty()))
        {
            continue;
        }
        if state.density == 0 && r.kind == Kind::Proof && state.scope != 0 {
            continue;
        }
        let fold =
            if heading && range.len() > 1 {
                let collapsed = state
                    .folds
                    .get(&idx.address(i))
                    .copied()
                    .unwrap_or_else(|| i != range.start && !here.contains(&i));
                if collapsed {
                    closed = Some(r.level)
                }
                Some(collapsed)
            } else if r.kind == Kind::Proof && state.density >= 2 {
                Some(
                    state.folds.get(&idx.address(i)).copied().unwrap_or(
                        state.density < 3 && center != i && idx.claim(i) != Some(center),
                    ),
                )
            } else {
                None
            };
        list.push(Item {
            i,
            fold,
            depth: if r.kind == Kind::Proof {
                14.
            } else if heading {
                0.
            } else {
                6.
            },
        })
    }
    list
}

impl Desk {
    pub(super) fn show_overview(&mut self, i: usize, pin: bool, cx: &mut Cx) {
        let nav = &mut self.navigator;
        if nav.index.rows.get(i).is_none() {
            return;
        }
        let d = &mut nav.dock;
        d.show(1);
        d.right = Right::Overview;
        d.overview.pin = pin.then(|| nav.index.address(i));
        d.overview.follow = true;
        d.overview_seen.set(None);
        d.overview_selected = Some(i);
        d.overview_step = None;
        self.close_peek();
        self.save_columns();
        cx.notify()
    }
    fn outline_jump(
        &self,
        i: usize,
        key: String,
        title: String,
        bold: bool,
        cx: &Cx,
    ) -> AnyElement {
        let index = self.navigator.index.clone();
        let site = index.rows[i].site;
        let stage = (key.starts_with("overview-")
            && title
                .split_once(". ")
                .is_some_and(|(n, _)| n.parse::<usize>().is_ok())
            && index.proof_members.contains_key(&i))
        .then(|| (i, index.revision.clone(), title.clone()));
        let hover = index.clone();
        let (number, caption) = if bold && index.rows[i].kind == Kind::Heading {
            super::browser::contents_parts(&title)
        } else {
            ("", title.as_str())
        };
        let content = if number.is_empty() {
            div().child(title).into_any_element()
        } else {
            h_flex()
                .w_full()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .whitespace_nowrap()
                        .flex_none()
                        .child(number.to_owned()),
                )
                .child(div().min_w_0().flex_1().child(caption.to_owned()))
                .into_any_element()
        };
        div()
            .id(key)
            .flex_none()
            .w_full()
            .min_w_0()
            .px_1()
            .py_0p5()
            .cursor_pointer()
            .text_size(px(if bold { 14. } else { 13. }))
            .line_height(px(20.))
            .text_color(rgb(if bold { GREEN } else { INK }))
            .when(bold, |v| v.font_semibold())
            .whitespace_normal()
            .hover(|p| p.bg(rgb(SOFT)))
            .child(content)
            .on_hover(cx.listener(move |s, over: &bool, w, cx| {
                if Arc::ptr_eq(&hover, &s.navigator.index) {
                    s.peek_hover(i, None, *over, w, cx)
                }
            }))
            .on_click(cx.listener(move |s, _, w, cx| {
                if Arc::ptr_eq(&index, &s.navigator.index) && s.nav_live(cx) {
                    s.close_peek();
                    if w.modifiers().shift {
                        s.open_alongside(site, w, cx)
                    } else {
                        s.navigator.dock.overview_step = stage.clone();
                        s.navigator.dock.overview_selected = Some(i);
                        s.navigate_to(None, site, w, cx)
                    }
                }
            }))
            .into_any_element()
    }
    fn overview_actions(&self, i: usize, cx: &Cx) -> AnyElement {
        let idx = &self.navigator.index;
        let r = &idx.rows[i];
        let mut bar = h_flex().flex_none().w_full().flex_wrap();
        if idx.guarded(i, self.display_columns()) {
            return bar.into_any_element();
        }
        let index = idx.clone();
        let stage = self
            .navigator
            .dock
            .overview_step
            .as_ref()
            .filter(|(k, rev, _)| *k == i && *rev == idx.revision)
            .map(|(_, _, line)| line.clone());
        let title = if let Some(line) = stage.as_ref() {
            format!("{} · {}", idx.topic(i), line)
        } else {
            idx.topic(i)
        };
        let context = (
            title.clone(),
            r.key().to_owned(),
            r.body.to_string(),
            r.site.page,
        );
        if !r.body.trim().is_empty() && r.body.len() <= 8192 {
            bar = bar.child(btn(
                "outline-comment",
                tr!("outline-comment"),
                false,
                cx,
                move |s, w, cx| {
                    if s.nav_live(cx) && Arc::ptr_eq(&s.navigator.index, &index) {
                        s.comment_record(
                            Some(context.clone()),
                            stage.as_ref().map(|s| format!("{s}\n")).unwrap_or_default(),
                            w,
                            cx,
                        )
                    }
                },
            ));
        }
        let index = idx.clone();
        bar = bar.child(btn(
            "outline-ask",
            tr!("outline-ask"),
            false,
            cx,
            move |s, w, cx| {
                if s.nav_live(cx) && Arc::ptr_eq(&s.navigator.index, &index) {
                    let c = s.display_columns();
                    let mut parts = vec![
                        format!("{} · p.{}", title, index.rows[i].site.page + 1),
                        index.summary(i, c, 320),
                    ];
                    for &k in index
                        .sources
                        .get(&i)
                        .into_iter()
                        .flatten()
                        .filter(|&&k| !index.guarded(k, c))
                        .take(5)
                    {
                        parts.push(format!(
                            "↗ {}　{}",
                            index.topic(k),
                            index.summary(k, c, 128)
                        ));
                    }
                    parts.push(tr!("outline-request").to_owned());
                    if let Some(Node::Editor { value, .. }) =
                        find_node(&s.frame.screen, "desk-outline-question")
                    {
                        parts.push(short(value, 196));
                    }
                    s.compose_request(&parts.join("\n"), w, cx)
                }
            },
        ));
        let c = self.display_columns();
        if !c.hide_proofs && !c.hide_answers && !c.hide_clues && self.outline_ai().is_some() {
            let index = idx.clone();
            bar = bar.child(btn(
                "outline-save",
                tr!("outline-save"),
                false,
                cx,
                move |s, w, cx| {
                    if Arc::ptr_eq(&s.navigator.index, &index) {
                        s.keep_outline_ai(i, w, cx)
                    }
                },
            ));
        }
        bar.into_any_element()
    }

    pub(super) fn overview_panel(&self, cx: &Cx) -> AnyElement {
        let nav = &self.navigator;
        let idx = &nav.index;
        let d = &nav.dock;
        let c = &d.columns;
        let state = &d.overview;
        let live = self.nav_live(cx);
        let mut outer = v_flex().size_full().min_h_0().min_w_0();
        let here = self
            .nav_here(cx)
            .or(nav.current)
            .or_else(|| idx.headings.first().copied())
            .unwrap_or(0);
        if !live || idx.rows.get(here).is_none() {
            return outer.child(label(tr!("nav-stale"))).into_any_element();
        }
        let here = idx.paragraph(here);
        let pinned = state.pin.as_ref().and_then(|key| idx.address_row(key));
        let center = pinned.unwrap_or(here);
        let density = state.density.min(3);
        let mut bar = h_flex().w_full().px_1().flex_wrap().flex_none();
        for (key, title, selected) in [
            (
                1,
                scopes()[state.scope.min(4) as usize],
                tr!("outline-scope"),
            ),
            (2, densities()[density as usize], tr!("outline-density")),
        ] {
            bar = bar.child(btn(
                &format!("outline-ctrl-{key}"),
                format!("{selected} {title} ▾"),
                d.overview_menu == key,
                cx,
                move |s, _, _| {
                    let mode = &mut s.navigator.dock.overview_menu;
                    *mode = if *mode == key { 0 } else { key };
                },
            ));
        }
        let locked = state.pin.is_some();
        bar = bar.child(btn(
            "outline-pin",
            if locked {
                tr!("outline-release")
            } else {
                tr!("outline-pin")
            },
            locked,
            cx,
            move |s, _, cx| s.show_overview(here, !locked, cx),
        ));
        if !locked {
            bar = bar.child(btn(
                "outline-follow",
                if state.follow {
                    tr!("outline-follow")
                } else {
                    tr!("outline-resume")
                },
                state.follow,
                cx,
                |s, _, _| {
                    let d = &mut s.navigator.dock;
                    d.overview.follow ^= true;
                    d.overview_seen.set(None);
                },
            ));
        }
        outer = outer.child(bar);
        if d.overview_menu != 0 {
            let scope = d.overview_menu == 1;
            let mut options = h_flex().w_full().flex_none().flex_wrap().px_1();
            for (n, title) in (if scope {
                scopes().to_vec()
            } else {
                densities().to_vec()
            })
            .into_iter()
            .enumerate()
            {
                options = options.child(btn(
                    &format!("outline-choice-{n}"),
                    title,
                    (if scope { state.scope } else { density }) == n as u8,
                    cx,
                    move |s, _, cx| {
                        let d = &mut s.navigator.dock;
                        if scope {
                            d.overview.scope = n as u8
                        } else {
                            d.overview.density = n as u8
                        }
                        d.overview_menu = 0;
                        d.overview_seen.set(None);
                        s.capture_workspace(false, cx);
                        s.nav_save()
                    },
                ));
            }
            outer = outer.child(options)
        }
        if locked && pinned.is_none() {
            return outer.child(label(tr!("outline-review"))).into_any_element();
        }
        let app = self.tab_app();
        let profile = match app {
            "book" => tr!("outline-learning"),
            "studio" => tr!("outline-writing"),
            "research" => tr!("outline-plan"),
            "reading" => tr!("outline-reading"),
            _ => tr!("outline-excerpt"),
        };
        let lens = match find_node(&self.frame.screen, "desk-outline") {
            Some(Node::Editor { value, .. }) if !value.is_empty() => short(value, 60),
            _ => profile.to_owned(),
        };
        let mut banner = h_flex()
            .w_full()
            .flex_none()
            .px_2()
            .child(label(lens).min_w_0().flex_1().truncate());
        if app == "studio" {
            let index = idx.clone();
            banner = banner.child(btn(
                "outline-slides",
                tr!("outline-draft"),
                false,
                cx,
                move |s, w, cx| {
                    if !Arc::ptr_eq(&index, &s.navigator.index) || !s.nav_live(cx) {
                        return;
                    }
                    let mut lines = vec![s.navigator.dock.roles.mode.clone()];
                    if let Some(Node::Editor { value, .. }) =
                        find_node(&s.frame.screen, "desk-outline-question")
                    {
                        lines.push(short(value, 200))
                    }
                    for k in index.range_for(center, 2) {
                        let r = &index.rows[k];
                        if r.role == Role::Body
                            && !index.guarded(k, s.display_columns())
                            && matches!(
                                r.kind,
                                Kind::Heading | Kind::Definition | Kind::Statement | Kind::Exercise
                            )
                        {
                            lines.push(format!(
                                "• {}　{}",
                                index.topic(k),
                                index.summary(k, s.display_columns(), 96)
                            ))
                        }
                    }
                    s.compose_request(&lines.join("\n"), w, cx)
                },
            ))
        }
        if app == "reading" && !c.hide_proofs && !c.hide_answers && !c.hide_clues {
            banner = banner.child(btn(
                "outline-compare",
                tr!("outline-compare"),
                false,
                cx,
                |s, w, cx| s.outline_comparison(w, cx),
            ));
        }
        outer = outer.child(banner).child(line());
        if density == 3 && !c.hide_proofs && !c.hide_answers && !c.hide_clues {
            if let Some(Node::Editor { value, .. }) =
                find_node(&self.frame.screen, "desk-outline-record")
                    .filter(|n| matches!(n,Node::Editor{value,..} if !value.trim().is_empty()))
            {
                outer = outer.child(
                    div()
                        .text_xs()
                        .px_2()
                        .w_full()
                        .flex_none()
                        .text_color(rgb(MUTED))
                        .child(excerpt(value, 88)),
                )
            }
        }
        let mut list = v_flex()
            .id("argument-list")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&d.overview_scroll)
            .on_scroll(cx.listener(|s, _, _, _| s.navigator.dock.overview.follow = false));
        let items = outline_rows(idx, center, state, c);
        let active = if pinned.is_some() { center } else { here };
        let follow = state.follow && d.overview_seen.replace(Some(active)) != Some(active);
        let mut action_at = d
            .overview_selected
            .filter(|&k| pinned.is_some() && idx.range_for(center, state.scope).contains(&k))
            .unwrap_or(active);
        if !items.iter().any(|r| r.i == action_at) {
            action_at = center
        }
        let mut pos = 0;
        for (n, Item { i, fold, depth }) in items.iter().copied().enumerate() {
            let r = &idx.rows[i];
            let focused = i == active;
            let heading = r.kind == Kind::Heading;
            let mut row = v_flex()
                .flex_none()
                .w_full()
                .min_w_0()
                .pl(px(4. + depth))
                .pr_1()
                .py_1()
                .border_l_2()
                .border_color(rgb(if focused { GREEN } else { PAPER }))
                .when(focused, |e| e.bg(rgb(SOFT)));
            if focused {
                pos = n
            }
            let guard = idx.guarded(i, c);
            let a = idx.argument.get(&i);
            let plain =
                r.kind == Kind::Text && r.number.is_empty() && a.is_none_or(|a| a.name.is_empty());
            let title = if plain && !guard {
                let tag = if n <= 1 {
                    tr!("outline-aim")
                } else if n + 1 == items.len() {
                    tr!("outline-next")
                } else {
                    tr!("outline-bridge")
                };
                if density == 0 {
                    idx.topic(i)
                } else {
                    tag.to_string()
                }
            } else {
                Self::destination_title(idx, i)
            };
            let mut head = h_flex().w_full().flex_none().items_start();
            if let Some(collapsed) = fold {
                let key = idx.address(i);
                head = head.child(btn(
                    &format!("argument-fold-{i}"),
                    if collapsed { "▸" } else { "▾" },
                    false,
                    cx,
                    move |s, _, cx| {
                        let d = &mut s.navigator.dock;
                        d.overview.folds.insert(key.clone(), !collapsed);
                        s.capture_workspace(false, cx);
                        s.nav_save();
                    },
                ));
            }
            head = head.child(div().min_w_0().flex_1().child(self.outline_jump(
                i,
                format!("argument-{i}"),
                title,
                !plain,
                cx,
            )));
            if focused || heading {
                head = head.child(
                    div()
                        .text_xs()
                        .pt_1()
                        .text_color(rgb(MUTED))
                        .child(format!("p.{}", r.site.page + 1)),
                )
            }
            if !plain || density == 0 || guard || a.is_some_and(|a| !a.role.is_empty()) {
                row = row.child(head);
            }
            if !guard && density > 0 && fold != Some(true) {
                if let Some(a) = a {
                    let mut pieces = vec![];
                    if !a.role.is_empty() {
                        pieces.push(format!("{} · {}", tr!("outline-author"), a.role))
                    }
                    if r.kind == Kind::Proof && density >= 2 {
                        let (origin, steps) = if a.steps.is_empty() {
                            (tr!("outline-excerpt"), &a.sequence)
                        } else {
                            (tr!("outline-author"), &a.steps)
                        };
                        pieces.push(format!("{} · {origin}", tr!("outline-proof")));
                        for (j, step) in steps.iter().enumerate() {
                            if density == 3 || steps.len() <= 4 || j < 2 || j + 1 == steps.len() {
                                let dest = a.locations.get(j).copied().flatten().unwrap_or(i);
                                if !idx.guarded(dest, c) {
                                    pieces.push(format!("{}. {}", j + 1, step))
                                }
                            } else if j == 2 {
                                pieces.push("…".into())
                            }
                        }
                    } else if !heading || !a.point.is_empty() {
                        let content = idx.summary(
                            i,
                            c,
                            if density == 1 {
                                58
                            } else if density == 2 {
                                112
                            } else {
                                220
                            },
                        );
                        if !content.is_empty() && (plain || content != idx.topic(i)) {
                            let origin = if a.point.is_empty()
                                && (!plain || density == 3)
                                && a.math.is_empty()
                            {
                                format!("{} · ", tr!("outline-excerpt"))
                            } else {
                                String::new()
                            };
                            pieces.push(format!("{origin}{content}"))
                        }
                    }
                    if density == 3 && app == "studio" && r.kind == Kind::Statement {
                        for word in &a.missing_terms {
                            pieces.push(format!(
                                "{} · {}「{}」",
                                tr!("outline-maybe"),
                                tr!("outline-term"),
                                word
                            ));
                        }
                    }
                    if app == "research" || density == 3 {
                        if !a.status.is_empty() {
                            pieces.push(format!("{} · {}", tr!("outline-status"), a.status))
                        }
                        if app == "research" && r.kind == Kind::Statement && a.record.is_empty() {
                            pieces.push(tr!("outline-unverified").into())
                        }
                    }
                    for (key, value) in [
                        (tr!("outline-premise"), &a.premise),
                        (tr!("outline-result"), &a.conclusion),
                        (tr!("outline-source"), &a.source),
                        (tr!("outline-card"), &a.card),
                        (tr!("outline-code"), &a.code),
                        ("Lean", &a.lean),
                        (tr!("outline-record"), &a.record),
                    ] {
                        if !value.is_empty() && (density == 3 || app != "studio") {
                            pieces.push(format!("{key} · {}", excerpt(value, 150)))
                        }
                    }
                    if app == "studio"
                        && r.kind == Kind::Statement
                        && idx.sources.get(&i).is_none()
                        && idx.proof_map.get(&i).is_none()
                        && a.premise.is_empty()
                        && !c.hide_proofs
                    {
                        pieces.push(format!(
                            "{} · {}",
                            tr!("outline-maybe"),
                            tr!("outline-warning")
                        ))
                    }
                    if density >= 2 && app == "studio" && heading && r.level == 2 {
                        let range = idx.range_for(i, 2);
                        let last = range.clone().rev().find(|&k| {
                            idx.rows[k].role == Role::Body
                                && !idx.guarded(k, c)
                                && idx.argument.get(&k).is_some_and(|p| !p.excerpt.is_empty())
                        });
                        if last.is_some_and(|k| {
                            matches!(
                                idx.rows[k].kind,
                                Kind::Statement | Kind::Proof | Kind::Formula | Kind::Definition
                            )
                        }) && range.end < idx.rows.len()
                        {
                            pieces.push(format!(
                                "{} · {}",
                                tr!("outline-maybe"),
                                tr!("outline-no-ref")
                            ));
                        }
                    }
                    if app == "research"
                        && density >= 2
                        && r.kind == Kind::Statement
                        && a.status.is_empty()
                        && a.record.is_empty()
                        && idx.proof_map.get(&i).is_none()
                        && !c.hide_proofs
                    {
                        pieces.push(format!(
                            "{} · {}",
                            tr!("outline-maybe"),
                            tr!("outline-incomplete")
                        ))
                    }
                    if app == "reading"
                        && r.kind == Kind::Statement
                        && a.source.is_empty()
                        && density >= 2
                    {
                        pieces.push(tr!("outline-missing").into())
                    }
                    if c.sketch_only && r.kind == Kind::Statement {
                        if let Some(full) = &nav.complete {
                            for &k in full.proof_map.get(&i).into_iter().flatten() {
                                if !full.rows[k].concealed() && !full.rows[k].clue {
                                    pieces.push(format!(
                                        "{} · {}",
                                        tr!("outline-proof"),
                                        full.summary(k, c, 94)
                                    ))
                                }
                            }
                        }
                    }
                    for (j, part) in pieces.into_iter().enumerate() {
                        let dest = if r.kind == Kind::Proof {
                            part.split_once(". ")
                                .and_then(|(n, _)| n.parse::<usize>().ok())
                                .and_then(|n| n.checked_sub(1))
                                .and_then(|n| a.locations.get(n))
                                .copied()
                                .flatten()
                                .unwrap_or(i)
                        } else {
                            i
                        };
                        row = row.child(self.outline_jump(
                            dest,
                            format!("overview-{i}-{j}"),
                            part,
                            false,
                            cx,
                        ))
                    }
                    if density == 3
                        || (density >= 2
                            && (focused
                                || app == "research"
                                || app == "book" && r.kind == Kind::Proof))
                    {
                        for (tag, links) in [
                            (tr!("outline-use"), idx.sources.get(&i)),
                            (tr!("outline-used"), idx.consumers.get(&i)),
                            (tr!("outline-proof"), idx.proof_map.get(&i)),
                            (
                                tr!("outline-maybe"),
                                idx.claim(i).is_none().then_some(&a.candidates),
                            ),
                        ] {
                            for &k in links
                                .into_iter()
                                .flatten()
                                .filter(|&&k| !idx.guarded(k, c))
                                .take(if density == 3 { 64 } else { 3 })
                            {
                                row = row.child(self.outline_jump(
                                    k,
                                    format!("edge-{tag}-{i}-{k}"),
                                    format!("↗ {tag}　{}", short(&idx.topic(k), 54)),
                                    false,
                                    cx,
                                ));
                            }
                        }
                        if app == "book" && heading {
                            for &k in idx.peers(i) {
                                row = row.child(self.outline_jump(
                                    k,
                                    format!("exercise-{i}-{k}"),
                                    format!("↗ {}", idx.topic(k)),
                                    false,
                                    cx,
                                ))
                            }
                        }
                    }
                    if density >= 2 {
                        let mut notes = self.outline_annotations(i);
                        if !c.hide_proofs && !c.hide_answers && !c.hide_clues {
                            notes.extend(self.outline_comments(&r.body, r.key(), &idx.revision))
                        }
                        for (j, (caption, to)) in self.outline_references(i).into_iter().enumerate()
                        {
                            let index = idx.clone();
                            row = row.child(
                                div()
                                    .id(format!("source-{i}-{j}"))
                                    .px_1()
                                    .text_sm()
                                    .text_color(rgb(GREEN))
                                    .cursor_pointer()
                                    .child(caption)
                                    .on_click(cx.listener(move |s, _, w, cx| {
                                        if Arc::ptr_eq(&index, &s.navigator.index)
                                            && s.nav_live(cx)
                                            && !s.study_restricted()
                                        {
                                            if w.modifiers().shift {
                                                match &to {
                                                    Destination::External(e) => s.compare_document(
                                                        Some(e.clone()),
                                                        true,
                                                        w,
                                                        cx,
                                                    ),
                                                    Destination::Saved(v)
                                                        if v.file == s.file
                                                            && v.revision == index.revision =>
                                                    {
                                                        s.open_alongside(v.site, w, cx)
                                                    }
                                                    _ => s.status = tr!("nav-recheck").into(),
                                                }
                                            } else {
                                                s.nav_open(to.clone(), w, cx)
                                            }
                                        }
                                    })),
                            );
                        }
                        for note in notes {
                            row =
                                row.child(div().text_xs().px_1().text_color(rgb(MUTED)).child(note))
                        }
                    }
                }
            }
            if action_at == i {
                row = row.child(self.overview_actions(i, cx))
            }
            list = list.child(row);
        }
        if follow {
            d.overview_scroll.scroll_to_item(pos)
        }
        let end = idx.range_for(center, state.scope).end;
        if let Some(next) = idx.rows.get(end).filter(|r| r.kind == Kind::Heading) {
            list = list.child(self.outline_jump(
                end,
                format!("outline-next-{}", next.id),
                format!("→ {}", idx.topic(end)),
                true,
                cx,
            ))
        }
        outer.child(list).into_any_element()
    }
}
