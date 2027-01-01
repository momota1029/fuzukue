//! One-based page numbers in the UI, zero-based indices in the cache.
use super::*;
use gpui_kit::{
    base::Disableable as _,
    component::{
        button::{Button, ButtonVariants as _},
        input::{Input as Field, InputState},
        tooltip::Tooltip,
        WindowExt as _,
    },
};

fn page_index(value: &str, count: usize) -> Option<usize> {
    let number = value.trim().chars().try_fold(0usize, |total, c| {
        let digit = match c {
            '0'..='9' => c as usize - '0' as usize,
            '０'..='９' => c as usize - '０' as usize,
            _ => return None,
        };
        total.checked_mul(10)?.checked_add(digit)
    })?;
    (number <= count).then_some(number)?.checked_sub(1)
}

impl Desk {
    pub(super) fn visit_page(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.paper.read(cx).composing() || index >= self.pages {
            return;
        }
        self.go_page(index, w, cx);
        self.paper
            .update(cx, |paper, cx| paper.edit_on_arrival(index, w, cx));
    }

    pub(super) fn page_step(&self, next: bool, cx: &Cx) -> AnyElement {
        let index = if next {
            self.page.checked_add(1)
        } else {
            self.page.checked_sub(1)
        };
        let arrow = if next { "›" } else { "‹" };
        let Some(index) = index.filter(|&i| i < self.pages) else {
            return label(arrow).opacity(0.4).into_any_element();
        };
        let number = tr!("step-page", n = (index + 1).to_string());
        btn(
            if next { "next" } else { "prev" },
            if next {
                format!("{number} ›")
            } else {
                format!("‹ {number}")
            },
            false,
            cx,
            move |s, w, cx| s.visit_page(index, w, cx),
        )
    }
    pub(super) fn page_number(&self, cx: &Cx) -> impl IntoElement {
        label(format!("{} / {}", self.page + 1, self.pages))
            .id("paper-page-number")
            .cursor_pointer()
            .hover(|v| v.text_color(rgb(GREEN)).underline())
            .tooltip(|w, cx| Tooltip::new(tr!("v3-page-jump-hint")).build(w, cx))
            .on_click(cx.listener(|desk, _, w, cx| desk.choose_page(w, cx)))
    }

    pub(super) fn choose_heading(&self, w: &mut Window, cx: &mut Cx) {
        if w.has_active_dialog(cx) || w.has_marked_text(cx) || self.paper.read(cx).composing() {
            return;
        }
        let snapshot = self.source.read(cx).text().clone();
        let rows = article::paper_headings(&snapshot.to_string());
        let file = self.file.clone();
        let owner = cx.weak_entity();
        w.open_dialog(cx, move |dialog, w, _| {
            let mut list = v_flex()
                .id("paper-contents")
                .max_h((w.viewport_size().height * 0.65).min(px(620.)))
                .overflow_y_scroll()
                .gap_1();
            if rows.is_empty() {
                list = list.child(label(tr!("v3-paper-no-headings")));
            }
            for &(offset, level, ref title) in &rows {
                let owner = owner.clone();
                let snapshot = snapshot.clone();
                let file = file.clone();
                list = list.child(
                    div()
                        .id(("paper-heading", offset))
                        .cursor_pointer()
                        .flex_none()
                        .pl(px(8. + 14. * (level - 1).min(5) as f32))
                        .py_1()
                        .pr_2()
                        .rounded_md()
                        .when(level == 1, |row| row.font_semibold())
                        .hover(|row| row.bg(rgb(SOFT)).text_color(rgb(GREEN)))
                        .child(title.clone())
                        .on_click(move |_, w, cx| {
                            w.close_dialog(cx);
                            let _ = owner.update(cx, |desk, cx| {
                                if desk.file != file
                                    || !desk.foreground
                                    || !ropey::extra::esoterica::ropes_are_instances(
                                        &snapshot,
                                        desk.source.read(cx).text(),
                                    )
                                {
                                    return;
                                }
                                desk.jump_to_heading(offset, w, cx);
                            });
                        }),
                );
            }
            dialog
                .title(tr!("v3-paper-contents"))
                .w((w.viewport_size().width - px(40.)).min(px(520.)))
                .child(list)
        });
    }

    pub(super) fn choose_page(&self, w: &mut Window, cx: &mut Cx) {
        if w.has_active_dialog(cx) || w.has_marked_text(cx) || self.pages <= 1 {
            return;
        }
        let count = self.pages;
        let file = self.file.clone();
        let field = cx.new(|cx| InputState::new(w, cx).default_value((self.page + 1).to_string()));
        let owner = cx.weak_entity();
        let submit =
            move |desk: &mut Desk, field: &Entity<InputState>, w: &mut Window, cx: &mut Cx| {
                if w.has_marked_text(cx) || file != desk.file || !desk.foreground {
                    return;
                }
                if let Some(i) = page_index(&field.read(cx).value(), desk.pages) {
                    w.close_dialog(cx);
                    desk.visit_page(i, w, cx);
                    cx.notify();
                }
            };
        let enter = submit.clone();
        cx.subscribe_in(&field, w, move |desk, field, event, w, cx| match event {
            InputEvent::PressEnter { .. } => enter(desk, field, w, cx),
            InputEvent::Change => w.refresh(),
            _ => {}
        })
        .detach();
        let edit = field.clone();
        w.open_dialog(cx, move |dialog, w, cx| {
            let valid = page_index(&field.read(cx).value(), count).is_some();
            let input = field.clone();
            let owner = owner.clone();
            let submit = submit.clone();
            dialog
                .title(tr!("v3-page-jump"))
                .w((w.viewport_size().width - px(40.)).min(px(350.)))
                .on_ok(|_, _, _| false)
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Field::new(&field).aria_label(tr!("v3-page-jump"))),
                        )
                        .child(
                            label(format!("/ {count}"))
                                .when(!valid, |v| v.text_color(rgb(0xb42318))),
                        )
                        .child(
                            Button::new("go-to-page")
                                .primary()
                                .label(tr!("v3-go"))
                                .disabled(!valid)
                                .on_click(move |_, w, cx| {
                                    let _ =
                                        owner.update(cx, |desk, cx| submit(desk, &input, w, cx));
                                }),
                        ),
                )
        });
        edit.update(cx, |e, cx| {
            e.focus(w, cx);
            e.select_all(w, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::page_index;
    #[test]
    fn page_numbers_accept_full_width_digits_and_reject_out_of_range_values() {
        assert_eq!(page_index("1", 8), Some(0));
        assert_eq!(page_index(" ０２３ ", 23), Some(22));
        for bad in [
            "",
            "0",
            "9",
            "-1",
            "1.2",
            "九",
            "2 0",
            "123456789012345678901234567890",
        ] {
            assert_eq!(page_index(bad, 8), None);
        }
    }
}
