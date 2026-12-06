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
        let items = ["todos", "jobs"].into_iter().flat_map(|key| {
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
        });
        let details = self
            .transcript
            .as_ref()
            .map_or(&[][..], |t| t.work_details.as_slice());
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
                    .children(items.enumerate().map(|(index, (label, text))| {
                        v_flex()
                            .id(format!("work-item-{index}"))
                            .gap_1()
                            .p_2()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .whitespace_normal()
                                    .overflow_hidden()
                                    .child(text.to_owned()),
                            )
                    }))
                    .children(
                        details
                            .iter()
                            .enumerate()
                            .rev()
                            .filter(|(index, _)| Some(*index) != focus)
                            .map(|(_, (kind, text))| detail(*kind, text)),
                    ),
            )
    }
}
