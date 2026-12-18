use crate::sizes::{STATUS_GAP, touch_button};
use std::time::Duration;

use fuzukue_i18n::{FluentArgs, Locale};
use fuzukue_server_protocol::{Request, WorkActivity};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::base::Disableable as _;
use gpui_kit::{
    component::{
        button::ButtonVariants as _,
        h_flex, v_flex, ActiveTheme as _,
    },
    div, list,
    prelude::*,
    px, relative, AnyElement, Context, Div, Stateful, Window,
};

use super::{
    progress_data::JobProgress,
    working_status::{Dots, Elapsed, ElapsedKind, Pulse, ServerClock, Start},
    Client, RightArea,
};

const WORK_PAGE_SIZE: usize = 50;

pub(super) fn integration_summary(locale: Locale, summary: &str) -> &str {
    let key = match summary {
        "Result is already integrated." => "fuzukue-client-integration-already-integrated",
        "The configured promotion branch is not checked out at the workspace root." =>
            "fuzukue-client-integration-wrong-checkout",
        "The workspace checkout has uncommitted tracked changes." =>
            "fuzukue-client-integration-tracked-changes",
        _ => return summary,
    };
    locale.text(key)
}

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

fn plan_progress(job: &serde_json::Value) -> Option<(u64, u64)> {
    let plan = &job["plan_progress"];
    let (done, total) = (plan[0].as_u64()?, plan[1].as_u64()?);
    (total > 0 && done <= total).then_some((done, total))
}

pub(super) fn activity_label(locale: Locale, activity: WorkActivity) -> String {
    let (key, argument) = match activity {
        WorkActivity::Tests => ("fuzukue-client-activity-tests", None),
        WorkActivity::Command => ("fuzukue-client-activity-command", None),
        WorkActivity::Edit { file: None } => ("fuzukue-client-activity-edit", None),
        WorkActivity::Edit { file: Some(file) } => ("fuzukue-client-activity-edit-file", Some(file)),
        WorkActivity::Search => ("fuzukue-client-activity-search", None),
        WorkActivity::Tool { name } => match name.as_str() {
            "workspace_search" => ("fuzukue-client-activity-workspace-search", None),
            "workspace_read" => ("fuzukue-client-activity-workspace-read", None),
            "job_status" | "running_work_status" => ("fuzukue-client-activity-worker-status", None),
            _ => ("fuzukue-client-activity-tool", Some(name)),
        },
    };
    if let Some(value) = argument {
        let mut args = FluentArgs::new();
        args.set("target", value);
        locale.format(key, &args)
    } else {
        locale.text(key).to_owned()
    }
}

fn page_range(len: usize, page: usize) -> (std::ops::Range<usize>, usize) {
    let page = page.min(len.saturating_sub(1) / WORK_PAGE_SIZE);
    let end = len.saturating_sub(page * WORK_PAGE_SIZE);
    (end.saturating_sub(WORK_PAGE_SIZE)..end, page)
}

fn is_active_job(job: &serde_json::Value) -> bool {
    job["open"] != false && !matches!(
        job["state"].as_str(),
        Some("draft" | "completed" | "failed" | "cancelled" | "stale" | "undelivered" | "unreported")
    )
}

fn resolution_title(locale: Locale, job: &serde_json::Value) -> Option<String> {
    job["resolves_job"].as_str()?;
    let title = job["text"].as_str().unwrap_or("").trim().lines().next().unwrap_or("");
    let mut args = FluentArgs::new();
    args.set("title", title);
    Some(locale.format("fuzukue-client-resolve-conflict", &args))
}

pub(super) type WorkGroups = (Vec<Vec<usize>>, Vec<usize>);

fn group_jobs(todos: &[serde_json::Value], jobs: &[serde_json::Value]) -> WorkGroups {
    let by_id: std::collections::HashMap<_, _> = todos.iter().enumerate()
        .filter_map(|(index, todo)| Some((todo["id"].as_i64()?, index)))
        .collect();
    let mut linked = vec![Vec::new(); todos.len()];
    let mut standalone = Vec::new();
    for (index, job) in jobs.iter().enumerate() {
        if !is_active_job(job)
            && job["integration"]["status"].as_str().is_none()
            && !(job["state"] == "completed" && job["completed_duration_ms"].is_i64())
        {
            continue;
        }
        let mut has_parent = false;
        for todo_id in job["todo_ids"].as_array().into_iter().flatten().filter_map(|id| id.as_i64()) {
            if let Some(&parent) = by_id.get(&todo_id) {
                if linked[parent].last() != Some(&index) {
                    linked[parent].push(index);
                }
                has_parent = true;
            }
        }
        if !has_parent {
            standalone.push(index);
        }
    }
    (linked, standalone)
}

#[derive(Clone)]
pub(super) enum WorkSelection {
    Jobs { ids: Vec<String>, todo_spec: Option<String> },
    Desk,
    Result(String),
}

impl Client {
    pub(super) fn set_open_work(&mut self, mut work: serde_json::Value) {
        self.work_clock = work["server_now_ms"].as_i64().map(ServerClock::sample);
        self.followups = work.get_mut("desk").and_then(serde_json::Value::as_object_mut)
            .and_then(|desk| desk.remove("followups"))
            .and_then(|items| serde_json::from_value(items).ok());
        self.open_work = work;
        self.work_groups = group_jobs(self.work_todos(), self.work_jobs()).into();
    }

    pub(super) fn show_work(&mut self, selection: Option<WorkSelection>, cx: &mut Context<Self>) {
        self.work_selection = selection;
        self.select_right_area(Some(RightArea::Progress), cx);
    }

    pub(super) fn work_overall_estimate(&self, jobs: &[serde_json::Value]) -> Option<(u128, u128)> {
        let transcript = self.transcript.as_ref()?;
        overall_estimate(jobs.iter().filter(|job| is_active_job(job)).map(|job| {
            let id = job["id"].as_str()?;
            transcript.job_progress.get(id)?.estimate
        }))
    }

    pub(super) fn render_work_pane(&self, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let (background, border) = (cx.theme().background, cx.theme().border);
        let header = h_flex()
            .pl_2().py_2()
            .gap_2()
            .border_b_1()
            .border_color(border)
            .when(self.work_selection.is_some(), |header| {
                header.child(
                    touch_button("work-back")
                        .ghost()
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
            .child(self.close_right_area_button("work-close", cx));
        let body = v_flex()
            .id("work-scroll")
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_2()
            .overflow_y_scrollbar().id("work-scroll");
        let transcript = self.transcript.as_ref();
        let body = match &self.work_selection {
            Some(WorkSelection::Jobs { ids, todo_spec }) => body
                .children(todo_spec.as_ref().map(|spec| {
                    div()
                        .id("work-todo-spec")
                        .min_w_0()
                        .whitespace_normal()
                        .text_sm()
                        .line_height(relative(1.5))
                        .child(spec.clone())
                }))
                .children(ids.iter().map(|id| {
                    let progress = self.job_progress(id);
                    let job = self.work_jobs().iter()
                        .find(|job| job["id"].as_str() == Some(id.as_str()));
                    let model = job.and_then(|job| job["model"].as_str())
                        .or_else(|| progress.and_then(|p| p.model.as_deref()));
                    let title = job.and_then(|job| resolution_title(self.locale, job));
                    v_flex()
                        .gap_2()
                        .child(self.progress_card(
                            None,
                            title.as_deref().or(model).unwrap_or(id),
                            "fuzukue-client-job",
                            progress,
                            cx,
                        ))
                        .when(progress.is_some_and(|p| p.milestone.is_some()), |card| {
                            let job = id.clone();
                            card.child(touch_button(format!("job-break-{id}"))
                                .outline()
                                .label(self.locale.text("break-title"))
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.peek_at_job(job.clone(), w, cx)
                                })))
                        })
                        .children(job.and_then(|job| self.work_status(
                            job, format!("work-detail-status-{id}"), false, window, cx,
                        )))
                        .children(progress.map(|progress| self.job_detail(progress)))
                })),
            Some(WorkSelection::Desk) => {
                body.children(transcript.map(|t| self.job_detail(&t.desk_progress)))
            }
            Some(WorkSelection::Result(id)) => body.children(self.selected.as_ref().and_then(|thread| {
                // Read the heading and content from the same conversation, even
                // when a delayed response arrives for an equally named result.
                let result = self.results.get(&(thread.clone(), id.clone()))?;
                Some(v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .child(h_flex()
                        .w_full()
                        .gap_1()
                        .child(div()
                            .id("work-result-chat")
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(self.research_destination(thread)))
                        .child(self.identity_button("result", thread, cx)))
                    .children(self.identity_label("result", thread, cx))
                    .child(div().id("work-result").text_sm().child(result.clone())))
            })),
            None => return v_flex().id("work-pane").size_full().min_h_0().bg(background)
                .child(header).child(self.render_work_overview(cx)),
        };
        v_flex()
            .id("work-pane")
            .size_full()
            .min_h_0()
            .bg(background)
            .child(header)
            .child(body)
    }

    fn render_work_overview(&self, cx: &Context<Self>) -> Stateful<Div> {
        let groups = self.work_groups.clone();
        let (range, page) = page_range(groups.1.len(), self.work_items_page);
        let todo_count = groups.0.len();
        let count = todo_count + range.len() + 2;
        if self.work_overview.item_count() != count {
            self.work_overview.reset(count);
        }
        let surface = list(
            self.work_overview.clone(),
            cx.processor(move |this, row: usize, window, cx| {
                let (linked, standalone) = groups.as_ref();
                let element = if row == 0 {
                    this.work_overview_header(cx)
                } else if row == count - 1 {
                    this.work_overview_footer(range.clone(), page, cx)
                } else if row <= todo_count {
                    div().child(this.work_todo_card(row - 1, &linked[row - 1], window, cx))
                } else {
                    div()
                        .w_full()
                        .px_3()
                        .pt_2()
                        .child(this.work_job_card(standalone[range.start + row - todo_count - 1], window, cx))
                };
                element.into_any_element()
            }),
        )
        .with_height_estimates(0, move |row, _| {
            px(if row == 0 || row == count - 1 {
                48.
            } else {
                54.
            })
        })
        .size_full();

        div().id("work-scroll").flex_1().min_h_0().child(surface)
            .vertical_scrollbar(&self.work_overview)
    }

    pub(super) fn work_jobs(&self) -> &[serde_json::Value] {
        self.open_work["jobs"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub(super) fn todo_counts(&self) -> (usize, usize) {
        if let (Some(doing), Some(total)) = (
            self.open_work["todo_counts"]["doing"].as_u64(),
            self.open_work["todo_counts"]["total"].as_u64(),
        ) {
            return (doing as usize, total as usize);
        }
        self.work_todos().iter().fold((0, 0), |(doing, total), todo| {
            match todo["state"].as_str() {
                Some("doing") => (doing + 1, total + 1),
                Some("done") => (doing, total),
                _ => (doing, total + 1),
            }
        })
    }

    pub(super) fn work_todos(&self) -> &[serde_json::Value] {
        self.open_work["todos"].as_array().map(Vec::as_slice).unwrap_or(&[])
    }

    fn work_todo_card(&self, index: usize, linked: &[usize], window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let todo = &self.work_todos()[index];
        let title = todo["text"].as_str().unwrap_or("");
        let spec = todo["spec"].as_str().filter(|spec| !spec.trim().is_empty()).unwrap_or(title);
        v_flex()
            .id(format!("todo-card-{index}"))
            .px_3()
            .pt_2()
            .child(self.work_item(title, Some(spec), linked, format!("todo-detail-{index}"), window, cx))
    }

    fn work_overview_header(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let transcript = self.transcript.as_ref();
        let jobs = self.work_jobs();
        let body = v_flex().w_full().px_3().pt_3().gap_2();
        body.when(jobs.iter().any(is_active_job), |body| {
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

    pub(super) fn server_start(&self, timestamp: &serde_json::Value) -> Option<Start> {
        Some(Start::Server { clock: self.work_clock?, timestamp: timestamp.as_i64()? })
    }

    fn work_status(
        &self, job: &serde_json::Value, key: String, determinate: bool,
        window: &mut Window, cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = cx.theme();
        let (danger, muted, primary) = (theme.danger, theme.muted_foreground, theme.primary);
        let row = h_flex().flex_none().gap(STATUS_GAP).text_xs().text_color(muted);
        let pending = job["state"] == "approval"
            || job["id"].as_str().and_then(|id| self.job_progress(id))
                .is_some_and(|progress| !progress.pending.is_empty());
        let row = if pending && job["open"] != false {
            let start = self.server_start(&job["approval_since_ms"]);
            let row = row.text_color(danger).font_weight(gpui_kit::FontWeight::SEMIBOLD);
            if start.is_some() {
                row.child(Elapsed::new(key, self.locale, start, ElapsedKind::Approval, window, cx))
            } else {
                row.child(self.locale.text("fuzukue-client-approval-needed"))
            }
        } else {
            match job["state"].as_str()? {
                "queued" => row.child(self.locale.text("fuzukue-client-work-queued")),
                "waiting_dependency" => row.child(self.locale.text("fuzukue-client-work-dependency")),
                "dependency_held" => row.text_color(danger).child(self.locale.text("fuzukue-client-work-held")),
                "cancelling" => row.child(self.locale.text("fuzukue-client-job-cancelling")),
                "running" => {
                    let start = self.server_start(&job["started_at_ms"]);
                    row.when(!determinate, |row| row.child(Pulse::new(key.clone(), Dots::Work(primary), window, cx)))
                        .child(self.locale.text("fuzukue-client-delegation-running"))
                        .children(start.map(|start| Elapsed::new(
                            key, self.locale, Some(start), ElapsedKind::Working, window, cx,
                        )))
                }
                "completed" => {
                    let duration = Duration::from_millis(job["completed_duration_ms"].as_u64()?);
                    row.child(Elapsed::new(key, self.locale, None, ElapsedKind::Completed(duration), window, cx))
                }
                _ => return None,
            }
        };
        Some(row.into_any_element())
    }

    fn work_job_card(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let job = &self.work_jobs()[index];
        let resolution = resolution_title(self.locale, job);
        let title = resolution.as_deref()
            .unwrap_or_else(|| job["text"].as_str().unwrap_or("").trim().lines().next().unwrap_or(""));
        self.work_item(title, None, &[index], format!("job-detail-{index}"), window, cx)
            .id(format!("work-item-{index}"))
    }

    fn work_integration(&self, job: &serde_json::Value, cx: &Context<Self>) -> Option<Div> {
        let integration = &job["integration"];
        let status = integration["status"].as_str()?;
        let label = match status {
            "pending" => "fuzukue-client-integration-pending",
            "integrated" => "fuzukue-client-integration-integrated",
            "stopped" => "fuzukue-client-integration-stopped",
            "needs_rebase" => "fuzukue-client-integration-rebase",
            _ => return None,
        };
        let theme = cx.theme();
        let mut section = v_flex().min_w_0().gap_1()
            .child(div().text_sm().child(self.locale.text(label)));
        if !matches!(status, "stopped" | "needs_rebase") {
            return Some(section);
        }
        let paths = integration["conflicting_paths"].as_array().into_iter().flatten()
            .filter_map(|path| path.as_str()).collect::<Vec<_>>();
        if !paths.is_empty() {
            section = section.child(div().whitespace_normal().text_sm()
                .text_color(theme.muted_foreground).child(paths.join(", ")));
        } else if let Some(reason) = integration["reason"].as_str() {
            section = section.child(div().whitespace_normal().text_sm()
                .text_color(theme.muted_foreground).child(integration_summary(self.locale, reason).to_owned()));
        }
        if let (Some(thread_id), Some(job_id), Some(stopped_at)) =
            (&self.selected, job["id"].as_str(), integration["after"].as_u64())
        {
            let request = Request::RetryIntegration {
                thread_id: thread_id.clone(), job_id: job_id.to_owned(), stopped_at,
            };
            let thread = thread_id.clone();
            section = section.child(
                touch_button(format!("retry-integration-{job_id}"))
                    .ghost().self_start()
                    .label(self.locale.text("fuzukue-client-integration-retry"))
                    .disabled(self.stream_error.is_some() || self.drafts[thread_id].action_pending)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.action(thread.clone(), request.clone(), None, window, cx);
                    })),
            );
        }
        Some(section)
    }

    fn work_item(
        &self,
        title: &str,
        todo_spec: Option<&str>,
        jobs: &[usize],
        button: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (danger, border, muted, primary) = (theme.danger, theme.border, theme.muted_foreground, theme.primary);
        let mut ids = Vec::new();
        let mut models = Vec::new();
        let mut pending = false;
        let mut running = false;
        let mut activity = None;
        let mut done = 0_u128;
        let mut total = 0_u128;
        for &index in jobs {
            let job = &self.work_jobs()[index];
            if let Some((job_done, job_total)) = plan_progress(job) {
                done += u128::from(job_done);
                total += u128::from(job_total);
            }
            if job["state"] == "running" {
                running = true;
                if activity.is_none() {
                    activity = serde_json::from_value::<WorkActivity>(job["activity"].clone()).ok();
                }
            }
            let id = job["id"].as_str();
            let progress = id.and_then(|id| self.job_progress(id));
            pending |= job["open"] != false
                && (job["state"] == "approval" || progress.is_some_and(|p| !p.pending.is_empty()));
            if let Some(id) = id {
                ids.push(id.to_owned());
            }
            if let Some(model) = job["model"].as_str().or_else(|| progress.and_then(|p| p.model.as_deref())) {
                if !models.contains(&model) {
                    models.push(model);
                }
            }
        }
        let has_jobs = !ids.is_empty();
        let selection = WorkSelection::Jobs { ids, todo_spec: todo_spec.map(str::to_owned) };
        h_flex()
            .items_start()
            .w_full()
            .min_w_0()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(if pending { danger } else { border })
            .child(
                v_flex().flex_1().min_w_0()
                    .child(div().whitespace_normal().text_sm().line_height(relative(1.5)).child(title.to_owned()))
                    .when(todo_spec.is_some(), |item| item.children(jobs.iter().filter_map(|&index| {
                        let job = &self.work_jobs()[index];
                        resolution_title(self.locale, job)
                            .map(|title| div().id(format!("work-resolution-{index}")).text_sm().child(title))
                    })))
                    .children(jobs.iter().filter_map(|&index| self.work_status(
                        &self.work_jobs()[index], format!("{button}-status-{index}"), total > 0, window, cx,
                    )))
                    .children(jobs.iter().filter_map(|&index| self.work_integration(&self.work_jobs()[index], cx)))
                    .when(!models.is_empty(), |text| {
                        text.child(div().truncate().text_xs().text_color(muted)
                            .child(models.join(" · ")))
                    })
                    .when(total > 0, |text| {
                        text.child(
                            h_flex().gap_2().text_xs().text_color(muted)
                                .child(
                                    div().flex_1().h(px(3.)).rounded_full().bg(border)
                                        .child(div().h_full().rounded_full().bg(primary)
                                            .w(relative(done as f32 / total as f32))),
                                )
                                .child(format!("{done}/{total}")),
                        )
                    })
                    .when(running, |text| {
                        let label = activity.map_or_else(
                            || self.locale.text("fuzukue-client-activity-waiting").to_owned(),
                            |activity| activity_label(self.locale, activity),
                        );
                        text.child(div().truncate().text_xs().text_color(muted)
                            .child(label))
                    }),
            )
            .when(has_jobs, |row| row.child(
                touch_button(button)
                    .ghost().flex_none()
                    .label(self.locale.text("fuzukue-client-details"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.work_selection = Some(selection.clone());
                        cx.notify();
                    })),
            ))
    }

    fn work_overview_footer(
        &self,
        range: std::ops::Range<usize>,
        page: usize,
        cx: &Context<Self>,
    ) -> Div {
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
                                touch_button("work-items-newer")
                                    .label(self.locale.text("fuzukue-client-newer"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.work_items_page = page - 1;
                                        cx.notify();
                                    })),
                            )
                        })
                        .when(range.start > 0, |row| {
                            row.child(
                                touch_button("work-items-older")
                                    .label(self.locale.text("fuzukue-client-older"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.work_items_page = page + 1;
                                        cx.notify();
                                    })),
                            )
                        }),
                )
            })
    }

    fn job_progress(&self, id: &str) -> Option<&JobProgress> {
        self.transcript.as_ref()?.job_progress.get(id)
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
            touch_button("desk-detail")
                .ghost()
                .label(self.locale.text("fuzukue-client-work-details"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.work_selection = Some(selection.clone());
                    cx.notify();
                }))
        }))
    }

    fn job_detail(&self, progress: &JobProgress) -> Stateful<Div> {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_activity_labels_are_localized() {
        let ja = Locale::JAPANESE;
        assert_eq!(activity_label(ja, WorkActivity::Tests), "テスト実行中");
        assert_eq!(activity_label(ja, WorkActivity::Tool { name: "workspace_search".into() }), "作業先を検索中");
        let label = activity_label(ja, WorkActivity::Edit { file: Some("jobs.rs".into()) });
        assert_eq!(label.replace(['\u{2068}', '\u{2069}'], ""), "jobs.rs を編集中");
        assert_eq!(activity_label(Locale::supported("en").unwrap(), WorkActivity::Command), "Running a command");
    }

    #[test]
    fn work_jobs_group_under_each_visible_parent() {
        use serde_json::json;
        let todos = [json!({"id": 1}), json!({"id": 2})];
        let jobs = [
            json!({"todo_ids": [1, 2, 1]}),
            json!({"todo_ids": [2], "open": false}),
            json!({}),
            json!({"todo_ids": [3], "open": false}),
            json!({"todo_ids": [2], "state": "completed"}),
            json!({"state": "draft"}),
        ];
        assert_eq!(group_jobs(&todos, &jobs), (vec![vec![0], vec![0]], vec![2]));
    }

    #[test]
    fn overall_progress_uses_reported_counts() {
        assert_eq!(overall_estimate([Some((2, 3))]), Some((2, 3)));
        assert_eq!(overall_estimate([Some((2, 3)), Some((1, 5))]), Some((3, 8)));
        assert_eq!(overall_estimate([Some((2, 3)), None]), None);
    }

    #[test]
    fn running_jobs_are_bounded_and_reachable() {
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
