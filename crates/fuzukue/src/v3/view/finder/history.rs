//! Browsing within a page stack, explicit handoffs and study bookmarks have
//! distinct lifetimes. Resolve captions against today's restricted index.
use super::*;

impl Desk {
    pub(super) fn tab_title(&self, v: &Visit) -> String {
        let name = if self.study_restricted() || v.protected() {
            format!("p.{}", v.site.page + 1)
        } else {
            short(v.safe_name(), 32)
        };
        let app = self
            .apps
            .iter()
            .find(|a| a.key == v.app)
            .map(|a| a.name.as_str())
            .unwrap_or(&v.app);
        format!("{} · {} · {}", app, fuzukue_v3::leaf(&v.file), name)
    }

    fn set_study(&mut self, i: usize, cx: &Cx) {
        let v = self.nav_visit(i, cx);
        let nav = &mut self.navigator;
        nav.ledger.study.retain(|p| p.file != v.file);
        if nav.ledger.study.len() >= 64 {
            nav.ledger.study.remove(0);
        }
        nav.ledger.study.push(v);
        nav.dock.visits.clear();
        self.nav_save();
    }

    pub(in crate::view::finder) fn study_reference(&mut self, from: usize, to: usize, cx: &Cx) {
        let idx = &self.navigator.index;
        let k = idx.paragraph(from);
        let target = idx.paragraph(to);
        let root = idx.study_root(k);
        if idx.guarded(k, self.display_columns()) {
            return;
        }
        let current = self
            .navigator
            .ledger
            .study
            .iter()
            .find(|p| p.file == self.file);
        if current.is_none()
            || (idx.practice.contains(&root) && current.is_some_and(|v| v.index != root))
        {
            self.set_study(
                if idx.practice.contains(&root) {
                    root
                } else {
                    k
                },
                cx,
            )
        }
        *self.navigator.dock.visits.entry(target).or_default() += 1;
    }

    pub(super) fn study_start(&self, cx: &Cx) -> Option<Visit> {
        if self.tab_app() != "book" {
            return None;
        }
        let idx = &self.navigator.index;
        let mut v = self
            .navigator
            .ledger
            .study
            .iter()
            .find(|v| v.file == self.file)?
            .clone();
        let [i] = idx.resolve(&v)[..] else {
            return None;
        };
        if idx.guarded(i, self.display_columns())
            || self.nav_here(cx).is_some_and(|k| {
                idx.paragraph(k) == i || idx.practice.contains(&i) && idx.study_root(k) == i
            })
        {
            return None;
        }
        v.index = i;
        Some(v)
    }
    pub(super) fn resume_study(&mut self, v: Visit, w: &mut Window, cx: &mut Cx) {
        let idx = &self.navigator.index;
        let n = self
            .paper
            .read(cx)
            .steps_back()
            .take(self.depth(cx))
            .position(|site| {
                idx.nearest(site).is_some_and(|k| {
                    idx.paragraph(k) == v.index
                        || idx.practice.contains(&v.index) && idx.study_root(k) == v.index
                })
            });
        if let Some(n) = n {
            self.paper.update(cx, |p, cx| p.retrace(n + 1, w, cx));
        } else {
            self.nav_open(Destination::Saved(v), w, cx)
        }
    }
    fn book_route(&self, here: usize, cx: &Cx) -> AnyElement {
        let nav = &self.navigator;
        let idx = &nav.index;
        let i = idx.paragraph(here);
        let mut area = v_flex().gap_1().flex_none();
        if let Some(start) = self.study_start(cx) {
            area = area
                .child(label(tr!("route-study")))
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .child(idx.topic(start.index)),
                )
                .child(btn(
                    "study-resume",
                    tr!("route-continue"),
                    true,
                    cx,
                    move |s, w, cx| s.resume_study(start.clone(), w, cx),
                ));
        } else if let Some(start) = nav
            .ledger
            .study
            .iter()
            .find(|v| v.file == self.file && idx.resolve(v).len() != 1)
        {
            let v = start.clone();
            area = area.child(btn(
                "study-match",
                tr!("nav-restore-target"),
                false,
                cx,
                move |s, w, cx| s.nav_open(Destination::Saved(v.clone()), w, cx),
            ));
        }
        let mut actions = h_flex().flex_wrap();
        if !idx.guarded(i, &nav.dock.columns) {
            let v = self.nav_visit(i, cx);
            if let Some(count) = nav.dock.visits.get(&i) {
                area = area.child(label(format!("{} · {count}", tr!("route-visits"))));
            }
            if !nav.ledger.study.iter().any(|p| p.same(&v)) {
                actions = actions.child(btn(
                    "study-set",
                    tr!("route-start"),
                    false,
                    cx,
                    move |s, _, cx| s.set_study(i, cx),
                ));
            }
            if !nav.ledger.review.iter().any(|p| p.same(&v)) {
                actions = actions.child(btn(
                    "study-add",
                    tr!("route-add"),
                    false,
                    cx,
                    move |s, _, _| {
                        let q = &mut s.navigator.ledger.review;
                        if !q.iter().any(|p| p.same(&v)) {
                            q.push(v.clone());
                            s.nav_save()
                        }
                    },
                ));
            }
        }
        area = area.child(actions);
        let reviews: Vec<_> = nav
            .ledger
            .review
            .iter()
            .filter(|v| v.file == self.file && (!v.protected() || !self.study_restricted()))
            .collect();
        if !reviews.is_empty() {
            area = area.child(btn(
                "study-queue",
                format!(
                    "{} {} · {}",
                    if nav.dock.review { "⌄" } else { "›" },
                    tr!("nav-review"),
                    reviews.len()
                ),
                false,
                cx,
                |s, _, _| s.navigator.dock.review ^= true,
            ));
            if nav.dock.review {
                for (j, &v) in reviews.iter().enumerate() {
                    let v = v.clone();
                    let title = match idx.resolve(&v).as_slice() {
                        [k] if !idx.guarded(*k, &nav.dock.columns) => idx.topic(*k),
                        _ => tr!("nav-restore-target").into(),
                    };
                    let remove = v.clone();
                    area = area.child(
                        h_flex()
                            .child(btn(
                                &format!("review-{j}"),
                                short(&title, 13),
                                false,
                                cx,
                                move |s, w, cx| s.nav_open(Destination::Saved(v.clone()), w, cx),
                            ))
                            .child(btn(
                                &format!("unreview-{j}"),
                                "×",
                                false,
                                cx,
                                move |s, _, _| {
                                    s.navigator.ledger.review.retain(|p| !p.same(&remove));
                                    s.nav_save()
                                },
                            )),
                    );
                }
            }
        }
        area.into_any_element()
    }
    pub(super) fn current_path(&self, cx: &Cx) -> AnyElement {
        let nav = &self.navigator;
        let idx = &nav.index;
        let mut list = v_flex()
            .id("current-return-path")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .gap_1();
        if let Some(i) = self
            .nav_here(cx)
            .or_else(|| idx.page_rows(self.page).next())
        {
            if self.tab_app() == "book" {
                list = list.child(self.book_route(i, cx));
            }
            let site = idx.rows[i].site;
            let title = idx.return_title(site);
            list = list
                .child(
                    div()
                        .font_semibold()
                        .text_size(px(14.))
                        .text_color(rgb(GREEN))
                        .py_1()
                        .child(format!("● {title}")),
                )
                .child(
                    label(format!(
                        "p.{}  {}",
                        site.page + 1,
                        if idx.guarded(i, &nav.dock.columns) {
                            String::new()
                        } else {
                            idx.short_section(i)
                        }
                    ))
                    .truncate(),
                );
            let target = idx.paragraph(i);
            let uses = idx
                .uses(target)
                .filter(|k| Some(*k) != nav.origin && !idx.hidden.contains(k))
                .count();
            if uses > 0 {
                let caption = if nav.origin.is_some() {
                    tr!("route-others")
                } else {
                    tr!("nav-uses")
                };
                list = list.child(btn(
                    "path-uses",
                    format!("› {caption} · {uses}"),
                    false,
                    cx,
                    move |s, w, cx| s.show_uses(target, w, cx),
                ));
            }
        }
        for (j, (from, _, citation)) in self
            .paper
            .read(cx)
            .return_path()
            .take(self.depth(cx))
            .enumerate()
        {
            let title = idx.return_title(from);
            let line = if citation {
                idx.source_line(from)
            } else {
                format!("{} · p.{}", tr!("route-previous"), from.page + 1)
            };
            let edition = idx.clone();
            let item = v_flex()
                .id(("return-link", j))
                .rounded_md()
                .p_1()
                .flex_none()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(SOFT)))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_semibold()
                        .child(format!("↩ {title}")),
                )
                .when(!line.is_empty(), |d| {
                    d.child(label(line).whitespace_normal())
                })
                .on_click(cx.listener(move |s, _, w, cx| {
                    if Arc::ptr_eq(&edition, &s.navigator.index)
                        && s.nav_live(cx)
                        && s.paper.read(cx).steps_back().nth(j) == Some(from)
                    {
                        s.reveal_body();
                        s.paper.update(cx, |p, cx| p.retrace(j + 1, w, cx));
                    }
                }));
            list = list.child(item);
        }
        for (j, p) in nav.parents.iter().rev().enumerate() {
            list = list.child(
                div()
                    .id(("return-tab", j))
                    .text_sm()
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(SOFT)))
                    .child(format!("↩ {}", self.tab_title(&p.visit)))
                    .on_click(cx.listener(move |s, _, w, cx| s.return_tab(j + 1, false, w, cx))),
            );
        }
        if let Some(next) = self
            .paper
            .read(cx)
            .next_link()
            .map(|to| idx.return_title(to))
            .or_else(|| nav.next_tabs.last().map(|p| self.tab_title(&p.visit)))
        {
            list = list.child(btn(
                "path-forward",
                format!("↪ {}", short(&next, 18)),
                false,
                cx,
                |s, w, cx| s.history_move(true, w, cx),
            ));
        }
        list = list.child(line());
        for (key, title, pane, work) in [
            ("earlier", tr!("route-past"), Pane::Trail, false),
            ("bookmarks", tr!("route-saved"), Pane::Marks, false),
            ("workspaces", tr!("route-work"), Pane::Trail, true),
        ] {
            list = list.child(btn(
                key,
                format!("›  {title}"),
                false,
                cx,
                move |s, _, _| {
                    let d = &mut s.navigator.dock;
                    d.pick_tab(pane, None);
                    d.past = true;
                    d.work = work;
                },
            ));
        }
        list.into_any_element()
    }
}
