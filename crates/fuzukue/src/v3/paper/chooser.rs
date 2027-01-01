//! A bounded, searchable outline of incoming references. Only the visible
//! slice of entries is turned into GPUI elements, even in a very large book.
use super::super::super::relations::{Entry, Menu};
use super::*;
use gpui_kit::component::{
    h_flex,
    input::{Input, InputState},
    v_flex, WindowExt as _,
};
use std::cell::RefCell;

const LIMIT: usize = 15;
#[cfg(test)]
thread_local! {
    pub(super) static FIRST_OPTION: Cell<Option<Bounds<Pixels>>> = const {Cell::new(None)};
}
#[derive(Default)]
struct Browser {
    offset: usize,
    trail: Vec<(Scope, usize)>,
    query: String,
    generation: usize,
}

#[derive(Debug, Clone, Copy)]
enum Scope {
    Section(Option<usize>),
    Span(usize, usize),
}

impl Scope {
    fn includes(self, index: usize, e: &Entry) -> bool {
        match self {
            Self::Section(id) => id == e.group,
            Self::Span(first, last) => (first..=last).contains(&index),
        }
    }
}

#[derive(Debug)]
enum Choice {
    Jump(PreviewSite),
    Group(Scope),
}
struct Row(String, Choice);

fn line(e: &Entry, ordinal: Option<usize>) -> Row {
    let prefix = ordinal.map(|n| format!("{}  ", n + 1)).unwrap_or_default();
    let context = if e.section.is_empty() {
        String::new()
    } else {
        format!("{}  ·  ", e.section)
    };
    Row(
        format!("{prefix}p.{}   {context}{}", e.site.page + 1, e.text),
        Choice::Jump(e.site),
    )
}

impl Browser {
    fn enter(&mut self, scope: Scope) {
        self.trail.push((scope, self.offset));
        self.offset = 0;
        self.generation += 1;
    }

    fn back(&mut self) {
        if let Some((_, offset)) = self.trail.pop() {
            self.offset = offset;
            self.generation += 1;
        }
    }

    fn rows(&mut self, menu: &Menu, query: &str) -> Vec<Row> {
        let query = query.trim().to_lowercase();
        if query != self.query {
            self.query = query;
            self.generation += 1;
            self.trail.clear();
            self.offset = 0;
        }
        let matches = |e: &Entry| {
            self.query.is_empty()
                || e.text.to_lowercase().contains(&self.query)
                || e.section.to_lowercase().contains(&self.query)
                || (e.site.page + 1).to_string() == self.query
        };
        let mut rows = Vec::new();
        if self.trail.is_empty() {
            rows.extend(
                menu.fixed
                    .iter()
                    .filter(|e| matches(e))
                    .map(|e| line(e, None)),
            );
        }
        let selected: Vec<_> = menu
            .uses
            .iter()
            .enumerate()
            .filter(|(i, e)| {
                self.trail.iter().all(|(scope, _)| scope.includes(*i, e)) && matches(e)
            })
            .collect();
        if selected.len() > LIMIT {
            let mut groups = BTreeMap::new();
            for &(_, e) in &selected {
                let group = groups.entry(e.group).or_insert((e, 0));
                group.1 += 1;
            }
            if (2..=LIMIT).contains(&groups.len()) {
                for (id, (first, count)) in groups {
                    let name = if first.section.is_empty() {
                        tr!("v3-references-front").to_owned()
                    } else {
                        first.section.clone()
                    };
                    rows.push(Row(
                        format!("›  {name}   ({count})    p.{}", first.site.page + 1),
                        Choice::Group(Scope::Section(id)),
                    ));
                }
                return rows;
            }
            // Dense sections and one-use-per-heading books both defeat a flat
            // outline. Split the filtered sequence, not the page numbers: even
            // a hundred references on a single page must remain reachable.
            let size = LIMIT.max(selected.len().div_ceil(LIMIT));
            for part in selected.chunks(size) {
                let (lo, first) = part[0];
                let (hi, last) = part[part.len() - 1];
                let (a, b) = (first.site.page + 1, last.site.page + 1);
                let pages = if a == b {
                    format!("p.{a}")
                } else {
                    format!("p.{a}–{b}")
                };
                let section = first.section.chars().take(24).collect::<String>();
                rows.push(Row(
                    format!(
                        "›  {pages}    {section}    #{}–{}  ({})",
                        lo + 1,
                        hi + 1,
                        part.len()
                    ),
                    Choice::Group(Scope::Span(lo, hi)),
                ));
            }
            return rows;
        }
        rows.extend(selected.into_iter().map(|(i, e)| line(e, Some(i))));
        rows
    }

    fn range(&self, n: usize) -> Range<usize> {
        self.offset.min(n)..(self.offset + LIMIT).min(n)
    }
}

impl Paper {
    pub(super) fn choose_reference(
        &self,
        from: PreviewSite,
        menu: Arc<Menu>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if w.has_active_dialog(cx) {
            return;
        }
        let Some(page) = self.page.as_ref() else {
            return;
        };
        let revision = page.features.revision;
        let source = Arc::downgrade(&page.source);
        let owner = cx.weak_entity();
        let state = Rc::new(RefCell::new(Browser::default()));
        let search = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-references-find")));
        cx.subscribe_in(&search, w, |_, _, event, w, _| {
            if matches!(event, InputEvent::Change) {
                w.refresh();
            }
        })
        .detach();
        w.open_dialog(cx, move |dialog, w, cx| {
            let mut model = state.borrow_mut();
            let rows = model.rows(&menu, &search.read(cx).value());
            let displayed = model.range(rows.len());
            let mut controls = h_flex().gap_2().text_sm();
            if !model.trail.is_empty() {
                let state = state.clone();
                controls = controls.child(
                    div()
                        .id("all-sections")
                        .cursor_pointer()
                        .child(tr!("v3-back-list"))
                        .on_click(move |_, w, _| {
                            state.borrow_mut().back();
                            w.refresh();
                        }),
                );
            }
            if !menu.uses.is_empty() {
                controls =
                    controls.child(format!("{}  {}", tr!("v3-reference-uses"), menu.uses.len()));
            }
            if rows.len() > LIMIT {
                controls = controls.child(format!(
                    "  {}–{} / {}",
                    displayed.start + 1,
                    displayed.end,
                    rows.len()
                ));
                for (id, text, offset, available) in [
                    (
                        "ref-prev",
                        "‹",
                        displayed.start.saturating_sub(LIMIT),
                        displayed.start > 0,
                    ),
                    ("ref-more", "›", displayed.end, displayed.end < rows.len()),
                ] {
                    if !available {
                        continue;
                    }
                    let state = state.clone();
                    controls = controls.child(
                        div()
                            .id(id)
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(gpui_kit::rgba(0x1687731f))
                            .child(text)
                            .on_click(move |_, w, _| {
                                state.borrow_mut().offset = offset;
                                w.refresh();
                            }),
                    );
                }
            }
            let mut list = v_flex()
                .id(format!(
                    "reference-list-{}-{}",
                    model.generation, model.offset
                ))
                .max_h((w.viewport_size().height * 0.54).min(px(490.)))
                .overflow_y_scroll()
                .gap_1();
            if rows.is_empty() {
                list = list.child(tr!("v3-references-empty"));
            }
            for i in displayed {
                let owner = owner.clone();
                let source = source.clone();
                let state = state.clone();
                let Row(text, choice) = &rows[i];
                let action = match choice {
                    Choice::Jump(site) => Ok(*site),
                    Choice::Group(id) => Err(*id),
                };
                let option = div().id(("ref-option", i));
                #[cfg(test)]
                let option = option.when(i == model.offset, |d| {
                    d.on_prepaint(|b, _, _| FIRST_OPTION.set(Some(b)))
                });
                list = list.child(
                    option
                        .flex_none()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .text_sm()
                        .hover(|d| d.bg(gpui_kit::rgba(0x16877322)))
                        .child(text.clone())
                        .on_click(move |_, w, cx| {
                            let to = match action {
                                Ok(t) => t,
                                Err(id) => {
                                    state.borrow_mut().enter(id);
                                    w.refresh();
                                    return;
                                }
                            };
                            w.close_dialog(cx);
                            let _ = owner.update(cx, |p, cx| {
                                if p.links_ready(cx)
                                    && !w.has_marked_text(cx)
                                    && p.page.as_ref().is_some_and(|a| {
                                        a.features.revision == revision
                                            && source.ptr_eq(&Arc::downgrade(&a.source))
                                    })
                                {
                                    p.navigate(from, to, w, cx);
                                }
                            });
                        }),
                );
            }
            let title = menu.title.chars().take(32).collect::<String>();
            dialog
                .title(format!("{}　{}", tr!("v3-reference-locations"), title))
                .w((w.viewport_size().width - px(40.)).min(px(590.)))
                .when(menu.uses.len() + menu.fixed.len() > LIMIT, |d| {
                    d.child(Input::new(&search).aria_label(tr!("v3-references-find")))
                })
                .child(controls)
                .child(list)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn table(n: usize, groups: usize) -> Menu {
        let mut m = Menu::default();
        for i in 0..n {
            let k = i % groups;
            m.uses.push(Entry {
                site: PreviewSite {
                    page: i,
                    left: 1.,
                    top: 2.,
                    right: 20.,
                    bottom: 12.,
                },
                text: format!("使用例 {i}"),
                group: Some(k),
                section: format!("節{k}"),
            });
        }
        m
    }
    fn visit(b: &mut Browser, m: &Menu, seen: &mut Vec<usize>) {
        let rows = b.rows(m, "");
        assert!(rows.len() <= LIMIT && !rows.is_empty());
        assert!(b.trail.len() < 8);
        for Row(_, choice) in rows {
            match choice {
                Choice::Jump(s) => seen.push(s.page),
                Choice::Group(scope) => {
                    b.enter(scope);
                    visit(b, m, seen);
                    b.back();
                }
            }
        }
    }
    #[test]
    fn fifteen_are_visible_and_a_hundred_expand_by_section_or_search() {
        let mut b = Browser::default();
        assert_eq!(b.rows(&table(15, 5), "").len(), 15);
        for (n, groups, first) in [
            (100, 5, 5),
            (100, 1, 7),
            (100, 100, 7),
            (135, 122, 9),
            (2300, 2300, 15),
        ] {
            let m = table(n, groups);
            assert_eq!(b.rows(&m, "").len(), first);
            let mut visited = vec![];
            visit(&mut b, &m, &mut visited);
            visited.sort();
            assert_eq!(visited, (0..n).collect::<Vec<_>>());
        }
        let m = table(100, 1);
        b.enter(Scope::Span(0, 14));
        assert_eq!(b.rows(&m, "使用例 99").len(), 1);
        assert_eq!(b.offset, 0);
        assert!(b.trail.is_empty());
        assert!(b.rows(&m, "absent").is_empty());
        let mut same_page = table(100, 1);
        for e in &mut same_page.uses {
            e.site.page = 0;
        }
        let mut visited = vec![];
        visit(&mut b, &same_page, &mut visited);
        assert_eq!(visited.len(), 100);
    }
}
