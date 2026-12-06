use gpui_kit::{
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, ActiveTheme as _, Sizable as _,
    },
    div,
    prelude::*,
    px, relative, Context, Div, Stateful,
};

use super::{transcript::WorkKind, Client};

const WORK_PAGE_SIZE: usize = 50;

// Page zero contains the newest entries; the range retains their original order.
fn page_range(len: usize, page: usize) -> (std::ops::Range<usize>, usize) {
    let page = page.min(len.saturating_sub(1) / WORK_PAGE_SIZE);
    let end = len.saturating_sub(page * WORK_PAGE_SIZE);
    (end.saturating_sub(WORK_PAGE_SIZE)..end, page)
}

pub(super) enum WorkSelection {
    Detail(usize),
    Result(String),
}

impl Client {
    pub(super) fn show_work(&mut self, selection: Option<WorkSelection>, cx: &mut Context<Self>) {
        self.work_selection = selection;
        self.work_visible = true;
        cx.notify();
    }

    pub(super) fn render_work_sheet(&self, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("work-sheet")
            .absolute()
            .inset_0()
            .occlude()
            .child(
                div()
                    .id("work-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(gpui_kit::rgba(0x00000060))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.work_visible = false;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(relative(0.75))
                    .occlude()
                    .child(self.render_work_pane(true, cx)),
            )
    }

    pub(super) fn render_work_pane(&self, sheet: bool, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let items: Vec<_> = ["todos", "jobs"]
            .into_iter()
            .flat_map(|key| {
                self.open_work[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(move |item| {
                        let text = item["text"].as_str()?;
                        let label = match (key, item["state"].as_str()) {
                            ("todos", Some("doing")) => "fuzukue-client-doing",
                            ("todos", _) => "fuzukue-client-todo",
                            _ => "fuzukue-client-job",
                        };
                        Some((self.locale.text(label), text))
                    })
            })
            .collect();
        let (items_range, items_page) = page_range(items.len(), self.work_items_page);
        let details = self
            .transcript
            .as_ref()
            .map_or(&[][..], |t| t.work_details.as_slice());
        let (details_range, details_page) = page_range(details.len(), self.work_details_page);
        let focus = match &self.work_selection {
            Some(WorkSelection::Detail(index)) => Some(*index),
            _ => None,
        };
        let result = match (&self.work_selection, &self.selected) {
            (Some(WorkSelection::Result(id)), Some(thread)) => {
                self.results.get(&(thread.clone(), id.clone()))
            }
            _ => None,
        };
        let detail = |kind: WorkKind, text: &str| {
            let label = match kind {
                WorkKind::Activity => "fuzukue-client-work-details",
                WorkKind::Approval => "fuzukue-client-approval-needed",
                WorkKind::AutoApproval => "fuzukue-client-auto-approval",
                WorkKind::Error => "fuzukue-client-work-failed",
            };
            v_flex()
                .p_2()
                .gap_1()
                .min_w_0()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(self.locale.text(label)),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .overflow_hidden()
                        .text_sm()
                        .child(text.to_owned()),
                )
        };
        v_flex()
            .id("work-pane")
            .h_full()
            .min_h_0()
            .flex_none()
            .bg(theme.background)
            .border_color(theme.border)
            .when(sheet, |pane| pane.w_full().border_t_1())
            .when(!sheet, |pane| pane.w(px(320.)).border_l_1())
            .child(
                h_flex()
                    .p_2()
                    .gap_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex_1()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(self.locale.text("fuzukue-client-work")),
                    )
                    .child(
                        Button::new("work-close")
                            .ghost()
                            .small()
                            .label("×")
                            .accessibility_label(self.locale.text("fuzukue-client-close"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.work_visible = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("work-scroll")
                    .flex_1()
                    .min_h_0()
                    .p_3()
                    .gap_2()
                    .overflow_y_scroll()
                    .children(result.map(|result| {
                        div()
                            .id("work-result")
                            .text_sm()
                            .whitespace_normal()
                            .overflow_hidden()
                            .child(result.clone())
                    }))
                    .children(
                        focus
                            .and_then(|index| details.get(index))
                            .map(|(kind, text)| detail(*kind, text)),
                    )
                    .children(
                        items
                            .iter()
                            .enumerate()
                            .skip(items_range.start)
                            .take(items_range.len())
                            .map(|(index, (label, text))| {
                                v_flex()
                                    .id(format!("work-item-{index}"))
                                    .gap_1()
                                    .p_2()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(*label),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .whitespace_normal()
                                            .overflow_hidden()
                                            .child((*text).to_owned()),
                                    )
                            }),
                    )
                    .when(items_page > 0 || items_range.start > 0, |pane| {
                        pane.child(
                            h_flex()
                                .gap_2()
                                .when(items_page > 0, |row| {
                                    row.child(
                                        Button::new("work-items-newer")
                                            .small()
                                            .label(self.locale.text("fuzukue-client-newer"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.work_items_page = items_page - 1;
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(items_range.start > 0, |row| {
                                    row.child(
                                        Button::new("work-items-older")
                                            .small()
                                            .label(self.locale.text("fuzukue-client-older"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.work_items_page = items_page + 1;
                                                cx.notify();
                                            })),
                                    )
                                }),
                        )
                    })
                    .children(
                        details
                            .iter()
                            .enumerate()
                            .skip(details_range.start)
                            .take(details_range.len())
                            .rev()
                            .filter(|(index, _)| Some(*index) != focus)
                            .map(|(_, (kind, text))| detail(*kind, text)),
                    )
                    .when(details_page > 0 || details_range.start > 0, |pane| {
                        pane.child(
                            h_flex()
                                .gap_2()
                                .when(details_page > 0, |row| {
                                    row.child(
                                        Button::new("work-details-newer")
                                            .small()
                                            .label(self.locale.text("fuzukue-client-newer"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.work_details_page = details_page - 1;
                                                cx.notify();
                                            })),
                                    )
                                })
                                .when(details_range.start > 0, |row| {
                                    row.child(
                                        Button::new("work-details-older")
                                            .small()
                                            .label(self.locale.text("fuzukue-client-older"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.work_details_page = details_page + 1;
                                                cx.notify();
                                            })),
                                    )
                                }),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_history_pages_are_bounded_and_reachable() {
        let len = 5_003;
        let mut seen = Vec::new();
        for page in 0..=100 {
            let (range, actual_page) = page_range(len, page);
            assert_eq!(actual_page, page);
            assert!(range.len() <= WORK_PAGE_SIZE);
            seen.extend(range);
        }
        seen.sort_unstable();
        assert_eq!(seen, (0..len).collect::<Vec<_>>());
        assert_eq!(page_range(len, usize::MAX), page_range(len, 100));
        assert_eq!(page_range(0, 3), (0..0, 0));
        assert_eq!(page_range(7, 3), (0..7, 0));
    }

    #[test]
    fn history_navigation_is_translated() {
        for (language, older, newer) in
            [("en", "Older", "Newer"), ("ja", "以前の項目", "新しい項目")]
        {
            let locale = fuzukue_i18n::Locale::supported(language).unwrap();
            assert_eq!(locale.text("fuzukue-client-older"), older);
            assert_eq!(locale.text("fuzukue-client-newer"), newer);
        }
    }
}
