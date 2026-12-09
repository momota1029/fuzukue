use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::{
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, ActiveTheme as _, Sizable as _,
    },
    div, list,
    prelude::*,
    px, Context, Div, Stateful,
};

use super::{progress_data::JobProgress, transcript::WorkKind, Client, RightArea};

const WORK_PAGE_SIZE: usize = 50;

fn overall_estimate(
    estimates: impl IntoIterator<Item = Option<(u64, u64)>>,
) -> Option<(u128, u128)> {
    estimates
        .into_iter()
        .try_fold((0, 0), |(done, total), estimate| {
            let (job_done, job_total) = estimate?;
            Some((done + u128::from(job_done), total + u128::from(job_total)))
        })
}

fn page_range(len: usize, page: usize) -> (std::ops::Range<usize>, usize) {
    let page = page.min(len.saturating_sub(1) / WORK_PAGE_SIZE);
    let end = len.saturating_sub(page * WORK_PAGE_SIZE);
    (end.saturating_sub(WORK_PAGE_SIZE)..end, page)
}

fn group_jobs(todos: &[serde_json::Value], jobs: &[serde_json::Value]) -> (Vec<Vec<usize>>, Vec<usize>) {
    let by_id: std::collections::HashMap<_, _> = todos.iter().enumerate()
        .filter_map(|(index, todo)| Some((todo["id"].as_i64()?, index)))
        .collect();
    let mut linked = vec![Vec::new(); todos.len()];
    let mut standalone = Vec::new();
    for (index, job) in jobs.iter().enumerate() {
        let mut has_parent = false;
        for todo_id in job["todo_ids"].as_array().into_iter().flatten().filter_map(|id| id.as_i64()) {
            if let Some(&parent) = by_id.get(&todo_id) {
                if linked[parent].last() != Some(&index) {
                    linked[parent].push(index);
                }
                has_parent = true;
            }
        }
        if !has_parent && job["open"] != false {
            standalone.push(index);
        }
    }
    (linked, standalone)
}

#[derive(Clone)]
pub(super) enum WorkSelection {
    Detail(usize),
    Job(String),
    Desk,
    Result(String),
}

impl Client {
    pub(super) fn show_work(&mut self, selection: Option<WorkSelection>, cx: &mut Context<Self>) {
        self.work_selection = selection.map(|selection| match selection {
            WorkSelection::Detail(index) => {
                self.transcript
                    .as_ref()
                    .map_or(WorkSelection::Detail(index), |transcript| {
                        if let Some(job) = transcript.detail_jobs.get(&index) {
                            WorkSelection::Job(job.clone())
                        } else if transcript
                            .work_details
                            .get(index)
                            .is_some_and(|(kind, _)| matches!(kind, WorkKind::AutoApproval))
                        {
                            WorkSelection::Desk
                        } else {
                            WorkSelection::Detail(index)
                        }
                    })
            }
            selection => selection,
        });
        self.select_right_area(Some(RightArea::Progress), cx);
    }

    pub(super) fn work_overall_estimate(&self, jobs: &[serde_json::Value]) -> Option<(u128, u128)> {
        let transcript = self.transcript.as_ref()?;
        overall_estimate(jobs.iter().filter(|job| job["open"] != false).map(|job| {
            let id = job["id"].as_str()?;
            transcript.job_progress.get(id)?.estimate
        }))
    }

    pub(super) fn render_work_pane(&self, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let header = h_flex()
            .p_2()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .when(self.work_selection.is_some(), |header| {
                header.child(
                    Button::new("work-back")
                        .ghost()
                        .small()
                        .icon(gpui_kit::component::IconName::ArrowLeft)
                        .tooltip(self.locale.text("fuzukue-client-progress"))
                        .accessibility_label(self.locale.text("fuzukue-client-progress"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.work_selection = None;
                            cx.notify();
                        })),
                )
            })
            .child(
                div()
                    .flex_1()
                    .child(self.locale.text("fuzukue-client-progress")),
            )
            .child(
                Button::new("work-close")
                    .ghost()
                    .small()
                    .label("×")
                    .accessibility_label(self.locale.text("fuzukue-client-close"))
                    .on_click(cx.listener(|this, _, _, cx| this.select_right_area(None, cx))),
            );
        let body = v_flex()
            .id("work-scroll")
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_2()
            .overflow_y_scrollbar().id("work-scroll");
        let transcript = self.transcript.as_ref();
        let body = match &self.work_selection {
            Some(WorkSelection::Job(id)) => body.children(
                transcript
                    .and_then(|t| t.job_progress.get(id))
                    .map(|progress| {
                        v_flex()
                            .gap_2()
                            .child(self.progress_card(
                                None,
                                self.job_title(id),
                                "fuzukue-client-job",
                                Some(progress),
                                cx,
                            ))
                            .child(self.job_detail(progress, cx))
                    }),
            ),
            Some(WorkSelection::Desk) => {
                body.children(transcript.map(|t| self.job_detail(&t.desk_progress, cx)))
            }
            Some(WorkSelection::Detail(index)) => body.children(
                transcript
                    .and_then(|t| t.work_details.get(*index))
                    .map(|(kind, detail)| self.work_detail(kind, detail)),
            ),
            Some(WorkSelection::Result(id)) => body.children(
                self.selected
                    .as_ref()
                    .and_then(|thread| self.results.get(&(thread.clone(), id.clone())))
                    .map(|result| div().id("work-result").text_sm().child(result.clone())),
            ),
            None => return v_flex().id("work-pane").size_full().min_h_0().bg(theme.background)
                .child(header).child(self.render_work_overview(cx)),
        };
        v_flex()
            .id("work-pane")
            .size_full()
            .min_h_0()
            .bg(theme.background)
            .child(header)
            .child(body)
    }

    fn render_work_overview(&self, cx: &Context<Self>) -> Stateful<Div> {
        let (linked, standalone) = group_jobs(self.work_todos(), self.work_jobs());
        let (range, page) = page_range(standalone.len(), self.work_items_page);
        let todo_count = linked.len();
        let count = todo_count + range.len() + 2;
        if self.work_overview.item_count() != count {
            self.work_overview.reset(count);
        }
        let surface = list(
            self.work_overview.clone(),
            cx.processor(move |this, row: usize, _, cx| {
                let element = if row == 0 {
                    this.work_overview_header(cx)
                } else if row == count - 1 {
                    this.work_overview_footer(range.clone(), page, cx)
                } else if row <= todo_count {
                    div().child(this.work_todo_card(row - 1, &linked[row - 1], cx))
                } else {
                    div()
                        .w_full()
                        .px_3()
                        .pt_2()
                        .child(this.work_job_card(standalone[range.start + row - todo_count - 1], cx))
                };
                element.into_any_element()
            }),
        )
        .with_height_estimates(0, move |row, _| {
            px(if row == 0 || row == count - 1 {
                48.
            } else {
                112.
            })
        })
        .size_full();

        div().id("work-scroll").flex_1().min_h_0().child(surface)
            .vertical_scrollbar(&self.work_overview)
    }

    fn work_jobs(&self) -> &[serde_json::Value] {
        self.open_work["jobs"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn work_todos(&self) -> &[serde_json::Value] {
        self.open_work["todos"].as_array().map(Vec::as_slice).unwrap_or(&[])
    }

    fn work_todo_card(&self, index: usize, linked: &[usize], cx: &Context<Self>) -> Stateful<Div> {
        let todo = &self.work_todos()[index];
        let label = if todo["state"] == "doing" {
            "fuzukue-client-doing"
        } else {
            "fuzukue-client-todo"
        };
        let pending = linked.iter().any(|&index| {
            let job = &self.work_jobs()[index];
            job["state"] == "approval" || job["id"].as_str().is_some_and(|id| {
                self.transcript.as_ref().and_then(|t| t.job_progress.get(id))
                    .is_some_and(|progress| !progress.pending.is_empty())
            })
        });
        v_flex()
            .id(format!("todo-card-{index}"))
            .px_3()
            .pt_2()
            .gap_1()
            .child(self.progress_card(None, todo["text"].as_str().unwrap_or(""), label, None, cx)
                .when(pending, |card| card.border_color(cx.theme().danger).child(
                    div().text_xs().text_color(cx.theme().danger)
                        .child(self.locale.text("fuzukue-client-approval-needed")),
                )))
            .children(linked.iter().map(|&index| div().pl_3().child(self.work_job_card(index, cx))))
    }

    fn work_overview_header(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let transcript = self.transcript.as_ref();
        let jobs = self.work_jobs();
        let body = v_flex().w_full().px_3().pt_3().gap_2();
        body.when(!jobs.is_empty(), |body| {
            let (id, label) = match self.work_overall_estimate(jobs) {
                Some((done, total)) => (
                    "work-overall-estimate",
                    format!(
                        "{} · {done}/{total}",
                        self.locale.text("fuzukue-client-overall-progress")
                    ),
                ),
                None => (
                    "work-overall-unknown",
                    self.locale
                        .text("fuzukue-client-progress-unavailable")
                        .to_owned(),
                ),
            };
            body.child(
                div()
                    .id(id)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(label),
            )
        })
        .children(
            transcript
                .filter(|t| {
                    t.active
                        || !t.desk_progress.pending.is_empty()
                        || !t.desk_progress.denied.is_empty()
                })
                .map(|t| {
                    self.progress_card(
                        Some(WorkSelection::Desk),
                        self.locale.text("fuzukue-client-desk"),
                        "fuzukue-client-current-activity",
                        Some(&t.desk_progress),
                        cx,
                    )
                }),
        )
    }

    fn work_job_card(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let jobs = self.work_jobs();
        let job = &jobs[index];
        let title = job["text"].as_str().unwrap_or("");
        let state = job["state"].as_str();
        let id = job["id"].as_str().unwrap_or("");
        let progress = self.transcript.as_ref().and_then(|t| t.job_progress.get(id));
        let empty = JobProgress::default();
        let key = match state {
            Some("draft") => "fuzukue-client-job-draft",
            Some("queued") => "fuzukue-client-job-queued",
            Some("cancelling") => "fuzukue-client-job-cancelling",
            Some("approval") => "fuzukue-client-approval-needed",
            Some("completed") => "fuzukue-client-job-completed",
            Some("failed") => "fuzukue-client-work-failed",
            Some("cancelled") => "fuzukue-client-job-cancelled",
            _ => "fuzukue-client-job-running",
        };
        let show_activity = state != Some("draft") && job["open"] != false;
        let card = self.progress_card(
            (state != Some("draft")).then(|| WorkSelection::Job(id.to_owned())),
            title,
            key,
            progress.or_else(|| show_activity.then_some(&empty)),
            cx,
        );
        card.children(job["workspace"].as_str().map(|workspace| {
            div().text_xs().text_color(cx.theme().muted_foreground).child(workspace.to_owned())
        }))
        .id(format!("work-item-{index}"))
    }

    fn work_overview_footer(
        &self,
        range: std::ops::Range<usize>,
        page: usize,
        cx: &Context<Self>,
    ) -> Div {
        let jobs = self.work_jobs();
        let transcript = self.transcript.as_ref();
        v_flex()
            .w_full()
            .px_3()
            .py_2()
            .gap_2()
            .when(page > 0 || range.start > 0, |pane| {
                pane.child(
                    h_flex()
                        .gap_2()
                        .when(page > 0, |row| {
                            row.child(
                                Button::new("work-items-newer")
                                    .small()
                                    .label(self.locale.text("fuzukue-client-newer"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.work_items_page = page - 1;
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(range.start > 0, |row| {
                            row.child(
                                Button::new("work-items-older")
                                    .small()
                                    .label(self.locale.text("fuzukue-client-older"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.work_items_page = page + 1;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            })
            .children(
                transcript
                    .into_iter()
                    .flat_map(|t| t.job_progress.iter())
                    .filter(|(id, progress)| {
                        (!progress.denied.is_empty() || !progress.pending.is_empty())
                            && !jobs.iter().any(|job| job["id"].as_str() == Some(id))
                    })
                    .map(|(id, progress)| {
                        let title = jobs
                            .iter()
                            .find(|job| job["id"].as_str() == Some(id))
                            .and_then(|job| job["text"].as_str())
                            .unwrap_or(id);
                        self.progress_card(
                            Some(WorkSelection::Job(id.clone())),
                            title,
                            "fuzukue-client-job-history",
                            Some(progress),
                            cx,
                        )
                    }),
            )
            .children(
                transcript
                    .filter(|t| !t.work_details.is_empty())
                    .map(|_| self.work_detail_history(cx)),
            )
    }

    fn work_detail_history(&self, cx: &Context<Self>) -> Div {
        let details = self
            .transcript
            .as_ref()
            .map_or(&[][..], |t| t.work_details.as_slice());
        let (range, page) = page_range(details.len(), self.work_details_page);
        let has_older = range.start > 0;
        v_flex()
            .gap_2()
            .children(range.rev().map(|index| {
                let (kind, detail) = &details[index];
                self.work_detail(kind, detail)
                    .id(format!("work-detail-{index}"))
            }))
            .when(page > 0 || has_older, |list| {
                list.child(
                    h_flex()
                        .gap_2()
                        .when(page > 0, |row| {
                            row.child(
                                Button::new("work-details-newer")
                                    .small()
                                    .label(self.locale.text("fuzukue-client-newer"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.work_details_page = page - 1;
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(has_older, |row| {
                            row.child(
                                Button::new("work-details-older")
                                    .small()
                                    .label(self.locale.text("fuzukue-client-older"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.work_details_page = page + 1;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            })
    }

    fn work_detail(&self, kind: &WorkKind, detail: &str) -> Div {
        v_flex()
            .gap_2()
            .text_sm()
            .child(self.locale.text(match kind {
                WorkKind::Activity => "fuzukue-client-work-details",
                WorkKind::Approval => "fuzukue-client-approval-needed",
                WorkKind::AutoApproval => "fuzukue-client-auto-approval",
                WorkKind::Error => "fuzukue-client-work-failed",
            }))
            .child(detail.to_owned())
    }

    fn job_title<'a>(&'a self, id: &'a str) -> &'a str {
        self.open_work["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|job| job["id"].as_str() == Some(id))
            .and_then(|job| job["text"].as_str())
            .unwrap_or(id)
    }

    fn progress_card(
        &self,
        selection: Option<WorkSelection>,
        title: &str,
        key: &str,
        progress: Option<&JobProgress>,
        cx: &Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let outstanding = progress.is_some_and(|p| !p.pending.is_empty() || !p.denied.is_empty());
        let card = v_flex()
            .p_2()
            .gap_1()
            .min_w_0()
            .flex_none()
            .rounded_md()
            .border_1()
            .border_color(if outstanding {
                theme.danger
            } else {
                theme.border
            })
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.locale.text(key)),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
            .children(progress.map(|p| {
                let estimate = p.estimate.map_or_else(
                    || {
                        self.locale
                            .text("fuzukue-client-job-estimate-unavailable")
                            .to_owned()
                    },
                    |(step, total)| {
                        format!(
                            "{} · {step}/{total}",
                            self.locale.text("fuzukue-client-progress")
                        )
                    },
                );
                let activity = p
                    .activity
                    .as_deref()
                    .unwrap_or(self.locale.text("fuzukue-client-activity-waiting"));
                v_flex()
                    .gap_1()
                    .text_xs()
                    .child(div().text_color(theme.muted_foreground).child(estimate))
                    .children(p.milestone.as_ref().map(|milestone| {
                        div().child(format!(
                            "{} · {milestone}",
                            self.locale.text("fuzukue-client-milestone")
                        ))
                    }))
                    .child(div().child(format!(
                        "{} · {activity}",
                        self.locale.text("fuzukue-client-current-activity")
                    )))
                    .children(p.pending.values().map(|approval| {
                        v_flex()
                            .gap_1()
                            .text_color(theme.danger)
                            .child(self.locale.text("fuzukue-client-approval-needed"))
                            .child(approval.text.clone())
                            .child(
                                h_flex()
                                    .gap_1()
                                    .children(self.worker_controls(approval.row, cx)),
                            )
                    }))
                    .children(p.denied.last().map(|denied| {
                        div().text_color(theme.danger).child(format!(
                            "{} · {denied}",
                            self.locale.text("fuzukue-client-approval-denied")
                        ))
                    }))
            }));
        card.children(selection.map(|selection| {
            let id = match &selection {
                WorkSelection::Job(id) => format!("job-detail-{id}"),
                _ => "desk-detail".into(),
            };
            Button::new(id)
                .ghost()
                .xsmall()
                .label(self.locale.text("fuzukue-client-work-details"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.work_selection = Some(selection.clone());
                    cx.notify();
                }))
        }))
    }

    fn job_detail(&self, progress: &JobProgress, cx: &Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        v_flex()
            .id("job-progress-detail")
            .gap_2()
            .text_sm()
            .child(
                div()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(self.locale.text("fuzukue-client-tools-used")),
            )
            .children(
                progress
                    .tools
                    .iter()
                    .rev()
                    .map(|tool| div().child(tool.clone())),
            )
            .child(
                div()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(self.locale.text("fuzukue-client-allowed-commands")),
            )
            .children(progress.commands.iter().rev().map(|command| {
                div()
                    .font_family(theme.mono_font_family.clone())
                    .child(command.clone())
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_jobs_group_under_each_visible_parent() {
        use serde_json::json;
        let todos = [json!({"id": 1}), json!({"id": 2})];
        let jobs = [
            json!({"todo_ids": [1, 2, 1]}),
            json!({"todo_ids": [2], "open": false}),
            json!({}),
            json!({"todo_ids": [3], "open": false}),
        ];
        assert_eq!(group_jobs(&todos, &jobs), (vec![vec![0], vec![0, 1]], vec![2]));
    }

    #[test]
    fn overall_progress_uses_reported_counts() {
        assert_eq!(overall_estimate([Some((2, 3))]), Some((2, 3)));
        assert_eq!(overall_estimate([Some((2, 3)), Some((1, 5))]), Some((3, 8)));
        assert_eq!(overall_estimate([Some((2, 3)), None]), None);
    }

    #[test]
    fn running_jobs_and_history_details_are_bounded_and_reachable() {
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
    }
}
