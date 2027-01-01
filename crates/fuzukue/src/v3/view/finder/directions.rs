//! Neighbours in the printed edition, independent of link history and the
//! selected search result. A target may only be used in that exact edition.
use super::*;
use gpui_kit::{MouseButton, MouseDownEvent};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Unit {
    #[default]
    History,
    Section,
    Core,
    Practice,
    Chapter,
    Subsection,
    Item(Kind),
}
impl Unit {
    pub(super) fn load(key: &str) -> Self {
        match key {
            "Section" => Self::Section,
            "Chapter" => Self::Chapter,
            "Subsection" => Self::Subsection,
            "Core" => Self::Core,
            "Practice" => Self::Practice,
            _ => Kind::ALL
                .into_iter()
                .find(|k| format!("Item({k:?})") == key)
                .map(Self::Item)
                .unwrap_or_default(),
        }
    }
    fn level(self, idx: &Index) -> Option<i8> {
        match self {
            Self::Section => Some(if idx.headings.iter().any(|&i| idx.rows[i].level == 2) {
                2
            } else {
                1
            }),
            Self::Chapter => Some(1),
            Self::Subsection => Some(3),
            Self::Core => Some(2),
            Self::History | Self::Practice | Self::Item(_) => None,
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::History => tr!("nav-trail"),
            Self::Section => tr!("step-section"),
            Self::Core => tr!("peek-core"),
            Self::Practice => tr!("peek-practice"),
            Self::Chapter => tr!("step-chapter"),
            Self::Subsection => tr!("step-subsection"),
            Self::Item(k) => k.name(),
        }
    }
    // A numbered exercise can be a subsection in a textbook. Keep it in
    // both lists without changing the manuscript's structural level.
    fn item(self, r: &crate::waypoints::Row) -> bool {
        if r.kind == Kind::Heading && self == Self::Item(Kind::Exercise) {
            let title = r
                .title
                .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c.is_whitespace());
            return !r.concealed() && Kind::detect("", title) == Kind::Exercise;
        }
        self == Self::Item(r.kind)
    }
    fn choices(self, idx: &Index) -> Vec<usize> {
        if self == Self::Practice {
            return idx
                .practice
                .iter()
                .copied()
                .filter(|k| {
                    !idx.hidden.contains(k)
                        && !idx
                            .major_heading(*k)
                            .is_some_and(|h| idx.supplements.contains(&h))
                })
                .collect();
        }
        if let Some(level) = self.level(idx) {
            idx.headings
                .iter()
                .copied()
                .filter(|k| {
                    idx.rows[*k].level == level
                        && !idx.hidden.contains(k)
                        && (self != Self::Core || idx.core.contains(k))
                })
                .collect()
        } else {
            idx.rows
                .iter()
                .enumerate()
                .filter(|(i, r)| r.role == Role::Body && self.item(r) && !idx.hidden.contains(i))
                .map(|(i, _)| i)
                .collect()
        }
    }
    fn neighbors(self, idx: &Index, here: usize) -> [Option<usize>; 2] {
        let at = idx.paragraph(here);
        if matches!(self, Self::Core | Self::Practice) {
            let list = self.choices(idx);
            let root = if self == Self::Core {
                idx.major_heading(at).unwrap_or(at)
            } else {
                idx.study_root(at)
            };
            let current = if list.contains(&root) { root } else { at };
            return [
                list.iter().copied().rev().find(|k| *k < current),
                list.into_iter().find(|k| *k > at),
            ];
        }
        let level = self.level(idx);
        let current = if idx.rows[at].role == Role::Contents {
            None
        } else if let Some(level) = level {
            idx.path(at, true)
                .into_iter()
                .find(|&i| idx.rows[i].kind == Kind::Heading && idx.rows[i].level == level)
        } else {
            Some(at)
        };
        let before = current.unwrap_or(at);
        let eligible = |i: usize| {
            let r = &idx.rows[i];
            r.role == Role::Body
                && !idx.hidden.contains(&i)
                && match level {
                    Some(n) => r.kind == Kind::Heading && r.level == n,
                    None => self.item(r),
                }
        };
        if level.is_some() {
            let k = idx.headings.partition_point(|&i| i < before);
            let j = idx.headings.partition_point(|&i| i <= at);
            [
                idx.headings[..k]
                    .iter()
                    .rev()
                    .copied()
                    .find(|&i| eligible(i)),
                idx.headings[j..].iter().copied().find(|&i| eligible(i)),
            ]
        } else {
            [
                (0..before).rev().find(|&i| eligible(i)),
                (at + 1..idx.rows.len()).find(|&i| eligible(i)),
            ]
        }
    }
}
#[cfg(test)]
fn preview(idx: &Index, i: usize) -> String {
    idx.hint(i)
}

impl Desk {
    fn choose_step(&self, unit: Unit, w: &mut Window, cx: &mut Cx) {
        if !self.nav_live(cx) || w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let mut picker = Picker::new(Pane::Find, None);
        picker.choices = Some(unit.choices(&self.navigator.index));
        self.open_picker(picker, w, cx)
    }

    fn direction(
        &self,
        slot: usize,
        target: Option<usize>,
        unit: Unit,
        footer: bool,
        cx: &Cx,
    ) -> AnyElement {
        let prev = slot == 0;
        let prefix = if prev {
            tr!("step-prev", unit = unit.title())
        } else {
            tr!("step-next", unit = unit.title())
        };
        let card = v_flex()
            .flex_1()
            .min_w_0()
            .justify_center()
            .px_2()
            .rounded_md()
            .h(px(if footer { 48. } else { 34. }))
            .overflow_hidden()
            .when(!prev, |d| d.items_end())
            .when(footer, |d| d.bg(rgb(0xf2f6f4)));
        let Some(i) = target else {
            return card
                .child(label(format!("{prefix}  —")).opacity(0.55))
                .into_any_element();
        };
        let idx = self.navigator.index.clone();
        let site = idx.rows[i].site;
        let title = Self::destination_title(&idx, i);
        let distance = match site.page.cmp(&self.page) {
            std::cmp::Ordering::Less => tr!("step-ago", n = (self.page - site.page).to_string()),
            std::cmp::Ordering::Greater => {
                tr!("step-ahead", n = (site.page - self.page).to_string())
            }
            std::cmp::Ordering::Equal => tr!("step-same").to_owned(),
        };
        let hover = idx.clone();
        let name = if prev {
            format!("← {title}")
        } else {
            format!("{title} →")
        };

        card.id(format!("dest-{footer}-{slot}"))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(SOFT)))
            .when(footer, |d| {
                d.child(
                    label(format!("{prefix}  ·  {distance}  ·  p.{}", site.page + 1)).truncate(),
                )
            })
            .child(
                div()
                    .min_w_0()
                    .max_w_full()
                    .truncate()
                    .text_size(px(13.))
                    .font_semibold()
                    .text_color(rgb(GREEN))
                    .child(name),
            )
            .on_hover(cx.listener(move |s, over: &bool, w, cx| {
                if Arc::ptr_eq(&hover, &s.navigator.index) {
                    s.peek_hover(i, None, *over, w, cx)
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, _, w, cx| s.choose_step(unit, w, cx)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _: &MouseDownEvent, w, _| {
                    s.navigator.dock.step_press = Some((i, Instant::now()));
                    w.prevent_default()
                }),
            )
            .on_click(cx.listener(move |s, _, w, cx| {
                if !Arc::ptr_eq(&idx, &s.navigator.index) || !s.nav_live(cx) {
                    return;
                }
                if s.navigator
                    .dock
                    .step_press
                    .take()
                    .is_some_and(|(k, t)| k == i && t.elapsed() >= Duration::from_millis(520))
                {
                    s.choose_step(unit, w, cx)
                } else if w.modifiers().shift {
                    s.open_alongside(site, w, cx)
                } else {
                    let from = s
                        .navigator
                        .current
                        .and_then(|i| idx.rows.get(i))
                        .map(|r| r.site)
                        .filter(|p| p.page == s.page)
                        .or_else(|| s.paper.read(cx).selection_site(cx));
                    s.navigate_to(from, site, w, cx)
                }
            }))
            .into_any_element()
    }

    fn history_card(&self, forward: bool, cx: &Cx) -> AnyElement {
        let index = &self.navigator.index;
        let paper = self.paper.read(cx);
        let mut context = String::new();
        let target = if forward {
            paper
                .next_link()
                .map(|to| index.return_title(to))
                .or_else(|| {
                    self.navigator
                        .next_tabs
                        .last()
                        .map(|p| self.tab_title(&p.visit))
                })
        } else if self.depth(cx) > 0 {
            paper.return_path().next().map(|(from, _, citation)| {
                let title = index.return_title(from);
                if citation {
                    context = index.source_line(from);
                    title
                } else {
                    context = title;
                    match self.tab_app() {
                        "studio" if self.navigator.writing => tr!("route-editor"),
                        "reading" => tr!("route-reading"),
                        _ => tr!("route-previous"),
                    }
                    .to_owned()
                }
            })
        } else {
            self.navigator
                .parents
                .last()
                .map(|p| self.tab_title(&p.visit))
        };
        let Some(target) = target else {
            return div().into_any_element();
        };
        let title = if forward {
            format!("{target} ↪")
        } else {
            format!("↩ {target}{}", tr!("nav-return-here"))
        };
        v_flex()
            .id(if forward {
                "next-visit"
            } else {
                "previous-visit"
            })
            .flex_1()
            .min_w_0()
            .justify_center()
            .h(px(48.))
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(SOFT)))
            .when(forward, |s| s.items_end())
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(rgb(GREEN))
                    .font_semibold()
                    .max_w_full()
                    .truncate()
                    .child(title),
            )
            .when(!context.is_empty(), |s| {
                s.child(label(context).max_w_full().truncate())
            })
            .on_click(cx.listener(move |s, _, w, cx| s.history_move(forward, w, cx)))
            .into_any_element()
    }
    pub(crate) fn directions(&self, footer: bool, cx: &Cx) -> Option<AnyElement> {
        let nav = &self.navigator;
        let d = &nav.dock;
        let idx = &nav.index;
        if !d.active || d.foreground_tab || self.paper.read(cx).slides() || !self.nav_live(cx) {
            return None;
        }
        let here = self
            .nav_here(cx)
            .or_else(|| idx.page_rows(self.page).next())?;
        if !footer {
            return None;
        }
        let history = d.unit == Unit::History
            && (self.depth(cx) > 0
                || self.paper.read(cx).can_forward(cx)
                || !nav.parents.is_empty()
                || !nav.next_tabs.is_empty());
        let selected = if d.unit == Unit::History || d.unit.choices(idx).is_empty() {
            Unit::Section
        } else {
            d.unit
        };
        let unit = if idx.headings.is_empty() && selected == Unit::Section {
            Unit::Item(
                *idx.kinds
                    .iter()
                    .find(|&&k| k != Kind::Text && k != Kind::Heading)
                    .unwrap_or(&Kind::Text),
            )
        } else {
            selected
        };
        let targets = unit.neighbors(idx, here);
        let mut row = h_flex()
            .w_full()
            .min_w_0()
            .flex_none()
            .px_1()
            .gap_1()
            .border_color(rgb(LINE))
            .border_t_1()
            .py_1();
        row = row.child(if history {
            self.history_card(false, cx)
        } else {
            self.direction(0, targets[0], unit, true, cx)
        });
        if let Some(start) = self.study_start(cx) {
            let root = idx.study_root(start.index);
            let label = if idx.practice.contains(&root) {
                tr!("route-exercise")
            } else {
                tr!("route-continue")
            };
            row = row.child(btn("resume-book", label, false, cx, move |s, w, cx| {
                s.resume_study(start.clone(), w, cx)
            }));
        }
        row = row.child(btn(
            "step-unit",
            format!("{} ▾", d.unit.title()),
            d.units,
            cx,
            |s, _, _| s.navigator.dock.units ^= true,
        ));
        row = row.child(if history {
            self.history_card(true, cx)
        } else {
            self.direction(1, targets[1], unit, true, cx)
        });
        let mut area = v_flex().flex_none().w_full().child(row);
        if d.units {
            let mut choices = h_flex().flex_wrap().px_2().gap_1();
            for (j, kind) in [
                Unit::History,
                Unit::Chapter,
                Unit::Section,
                Unit::Subsection,
                Unit::Core,
                Unit::Practice,
            ]
            .into_iter()
            .chain(
                idx.kinds
                    .iter()
                    .filter(|&&k| k != Kind::Heading && k != Kind::Text)
                    .copied()
                    .map(Unit::Item),
            )
            .chain((!idx.kinds.contains(&Kind::Exercise)).then_some(Unit::Item(Kind::Exercise)))
            .enumerate()
            {
                if kind != Unit::History && kind.choices(idx).is_empty() {
                    continue;
                }
                choices = choices.child(btn(
                    &format!("choose-step-{j}"),
                    if kind == Unit::Section && !idx.core.is_empty() {
                        tr!("peek-through")
                    } else {
                        kind.title()
                    },
                    kind == d.unit,
                    cx,
                    move |s, _, _| {
                        s.navigator.dock.unit = kind;
                        s.navigator.dock.units = false;
                        s.navigator.dock.columns.step_unit = format!("{kind:?}");
                        s.save_columns();
                    },
                ))
            }
            let d_history = d.unit == Unit::History;
            area = area.child(choices.child(btn(
                "list-steps",
                tr!("step-list"),
                false,
                cx,
                move |s, w, cx| {
                    if d_history {
                        s.navigator.dock.units = false;
                        s.navigator.dock.pick_tab(Pane::Trail, None)
                    } else {
                        s.choose_step(unit, w, cx)
                    }
                },
            )));
        }
        if d.units {
            area = area
                .child(self.peek_controls(cx))
                .child(label(tr!("step-hint")).px_2().truncate())
        }
        if d.audit_open {
            area = area.child(self.audit_panel(cx))
        }
        Some(area.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn sample() -> Index {
        let data = [
            (1, "1 A"),
            (2, "1.1 B"),
            (3, "1.1.1 C"),
            (2, "1.2 D"),
            (1, "2 E"),
            (2, "2.1 F"),
        ];
        let targets:Vec<_>=data.iter().enumerate().map(|(i,(level,title))|json!({
          "id":i,"level":level,"title":title,"sites":[{"page":i,"top":22,"bottom":34,"left":10,"right":95}],
          "labels":[],"contents":[],"uses":[]
        })).collect();
        Index::new(
            vec![serde_json::from_value(json!({"targets":targets})).unwrap()],
            "test".into(),
            6,
            400.,
            600.,
        )
    }
    #[test]
    fn current_section_is_not_its_own_previous_neighbor() {
        let idx = sample();
        assert_eq!(Unit::Section.neighbors(&idx, 2), [None, Some(3)]);
        assert_eq!(Unit::Section.neighbors(&idx, 3), [Some(1), Some(5)]);
        assert_eq!(Unit::Section.neighbors(&idx, 4), [Some(3), Some(5)]);
        assert_eq!(Unit::Section.neighbors(&idx, 5), [Some(3), None]);
        assert_eq!(Unit::Chapter.neighbors(&idx, 3), [None, Some(4)]);
        assert_eq!(Unit::Subsection.neighbors(&idx, 2), [None, None]);
    }
    #[test]
    fn reading_routes_respect_optional_sections_and_keep_print_order() {
        let mut idx = sample();
        idx.core.extend([1, 5]);
        idx.supplements.insert(3);
        idx.practice = vec![2, 3, 5];
        assert_eq!(Unit::Section.neighbors(&idx, 2), [None, Some(3)]);
        assert_eq!(Unit::Core.neighbors(&idx, 2), [None, Some(5)]);
        assert_eq!(Unit::Practice.neighbors(&idx, 2), [None, Some(5)]);
        assert_eq!(Unit::Practice.neighbors(&idx, 5), [Some(2), None]);
    }
    #[test]
    fn exercise_headings_are_available_in_both_lists() {
        let mut idx = sample();
        idx.rows[2].title = "1.1.1 Exercise A".into();
        let exercises = Unit::Item(Kind::Exercise);
        assert_eq!(exercises.choices(&idx), [2]);
        assert_eq!(exercises.neighbors(&idx, 1), [None, Some(2)]);
        assert_eq!(Unit::Subsection.choices(&idx), [2]);
    }
    #[test]
    fn masks_skip_the_target_and_its_preview() {
        let mut idx = sample();
        idx.hidden.insert(3);
        assert_eq!(Unit::Section.neighbors(&idx, 1), [None, Some(5)]);
        assert_eq!(Unit::Section.choices(&idx), [1, 5]);
        assert!(!preview(&idx, 1).contains("1.2 D"));
    }
    #[test]
    fn search_order_is_independent_of_the_history_sort() {
        let mut idx = sample();
        for i in [1, 3, 5] {
            idx.rows[i].search = "demo".into()
        }
        let mut p = Picker::new(Pane::Find, None);
        p.query = "demo".into();
        let result = p.results(
            &idx,
            &Ledger::default(),
            "demo.yu",
            "book",
            Some(3),
            Some(5),
        );
        assert_eq!(result.adjacent, [Some((1, 1)), Some((3, 5))]);
    }
}
