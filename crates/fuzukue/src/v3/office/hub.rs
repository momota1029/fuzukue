//! Read the same board as the queue. Never replay a write on a polling tick.
use super::*;
use fuzukue_v3::office::ScheduleControl;

mod schedules;
mod task;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Tasks,
    Task(String),
    Supervisor,
    Schedules,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Running,
    Waiting,
    Decisions,
    Finished,
}

impl Filter {
    fn includes(self, status: Status) -> bool {
        match self {
            Self::All => true,
            Self::Running => status == Status::Running,
            Self::Decisions => status == Status::Attention,
            Self::Waiting => matches!(status, Status::Queued | Status::Blocked | Status::Held),
            Self::Finished => matches!(status, Status::Done | Status::Cancelled),
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    pub tab: Tab,
    filter: Filter,
    workspace: String,
    relays: std::collections::BTreeMap<String, task::Relay>,
    handoff: Option<task::Handoff>,
    schedule: Option<schedules::Form>,
    deleting: Option<String>,
}

pub(super) enum Receipt {
    Schedule,
    Delete,
    Handoff,
    Relay(String, String),
    Other,
}

impl Receipt {
    pub fn for_action(action: &Action) -> Self {
        match action {
            Action::Schedule { .. } => Self::Schedule,
            Action::ScheduleControl {
                control: ScheduleControl::Delete,
                ..
            } => Self::Delete,
            Action::Handoff { .. } => Self::Handoff,
            Action::Relay { id, turn, .. } => Self::Relay(id.clone(), turn.clone()),
            _ => Self::Other,
        }
    }
}

impl State {
    pub fn received(&mut self, receipt: Receipt) {
        match receipt {
            Receipt::Schedule => self.schedule = None,
            Receipt::Delete => self.deleting = None,
            Receipt::Handoff => self.handoff = None,
            Receipt::Relay(id, turn) => {
                if self.relays.get(&id).is_some_and(|draft| draft.turn == turn) {
                    self.relays.remove(&id);
                }
            }
            Receipt::Other => (),
        }
    }

    pub fn unsent(&self, cx: &gpui_kit::App) -> bool {
        self.schedule.is_some()
            || self
                .relays
                .values()
                .any(|relay| !relay.input.read(cx).value().is_empty())
    }

    pub fn clear_confirmation(&mut self) {
        self.handoff = None;
        self.deleting = None;
    }
}

fn title(job: &Job) -> String {
    let message = jobs::subject(job, &job.message);
    let name = jobs::subject(job, &job.title);
    compact(if message.is_empty() { name } else { message }, 72)
}

fn model_name(id: &str) -> String {
    match id.split_once(':') {
        Some(("openrouter", model)) => format!("OpenRouter · {model}"),
        Some(("claude", model)) => format!("Claude · {model}"),
        _ if id.is_empty() => format!("Codex · {}", tr!("v3-agent-auto")),
        _ => format!("Codex · {id}"),
    }
}

fn in_project(job: &Job, workspace: &str) -> bool {
    workspace.is_empty() || job.workspaces.iter().any(|root| root == workspace)
}

fn display_order(job: &Job) -> (u8, std::cmp::Reverse<u64>) {
    use std::cmp::Reverse;
    // Preserve launch order within the pending queue. Updates to a log must
    // not cause active rows to jump around while the user is selecting one.
    match job.status {
        Status::Running => (0, Reverse(0)),
        Status::Attention => (1, Reverse(0)),
        Status::Queued | Status::Blocked | Status::Held => (2, Reverse(0)),
        Status::Done | Status::Cancelled => (3, Reverse(job.updated_at)),
    }
}

fn meter(used: u64, total: u64, color: u32) -> Div {
    let ratio = used.min(total) as f32 / total.max(1) as f32;
    div().rounded_md().bg(rgb(LINE)).w_full().child(
        div()
            .h(px(5.))
            .rounded_md()
            .bg(rgb(color))
            .w(gpui_kit::relative(ratio)),
    )
}

fn heading(label: impl Into<String>) -> Div {
    div().font_semibold().child(label.into())
}

impl Desk {
    fn hub_show(&mut self, tab: Tab, w: &mut Window, cx: &mut Cx) {
        w.blur(cx);
        self.office.error.clear();
        self.office.hub.clear_confirmation();
        self.office.team.clear_selection();
        self.office.hub.tab = tab;
    }

    pub(super) fn hub_page(&self, cx: &Cx) -> Div {
        let state = &self.office.hub;
        let board = &self.office.board;
        let busy = self.office.busy;
        let mut nav = h_flex().gap_2().flex_wrap();
        for (tab, label) in [
            (
                Tab::Tasks,
                if matches!(state.tab, Tab::Task(_)) {
                    tr!("v3-back-list")
                } else {
                    tr!("v3-hub-tasks")
                }
                .to_owned(),
            ),
            (Tab::Supervisor, tr!("v3-hub-supervisor").to_owned()),
            (
                Tab::Schedules,
                format!("{}  {}", tr!("v3-hub-schedules"), board.schedules.len()),
            ),
        ] {
            let current = tab == state.tab;
            nav = nav.child(
                control(format!("hub-{tab:?}"), label, cx, move |s, w, cx| {
                    s.hub_show(tab.clone(), w, cx);
                })
                .when(current, |b| b.primary())
                .disabled(busy),
            );
        }
        if !state.relays.is_empty() {
            let choices = state
                .relays
                .keys()
                .map(|id| {
                    let name = board
                        .jobs
                        .iter()
                        .find(|j| j.id == *id)
                        .map_or_else(|| compact(id, 40), title);
                    (
                        id.clone(),
                        name,
                        matches!(&state.tab,Tab::Task(current) if current == id),
                    )
                })
                .collect();
            nav = nav.child(select(
                "hub-drafts",
                tr!("v3-hub-return-note"),
                choices,
                cx,
                |s, id, w, cx| {
                    s.hub_show(Tab::Task(id.to_owned()), w, cx);
                },
            ));
        }
        let questions = board.jobs.iter().filter(|j| team::question(j)).count();
        nav = nav
            .child(div().flex_1())
            .when(questions > 0, |d| {
                d.child(
                    control(
                        "hub-decisions",
                        format!("{}  {questions}", tr!("v3-team-decide")),
                        cx,
                        |s, w, cx| s.show_team(team::Tab::Decisions, w, cx),
                    )
                    .disabled(busy),
                )
            })
            .child(
                control("hub-budget", tr!("v3-team-budget"), cx, |s, w, cx| {
                    s.show_team(team::Tab::Budget, w, cx)
                })
                .disabled(busy),
            )
            .child(
                control("hub-refresh", tr!("v3-reload"), cx, |s, w, cx| {
                    s.office.error.clear();
                    s.office_request(Action::List, w, cx);
                })
                .disabled(busy || self.office.polling),
            );
        let page = v_flex().child(nav);
        if !self.office.listed {
            return page.child(hint(tr!("v3-loading")));
        }
        match &state.tab {
            Tab::Tasks => self.hub_tasks(page, cx),
            Tab::Supervisor => self.hub_supervisor(page, cx),
            Tab::Schedules => self.hub_schedules(page, cx),
            Tab::Task(id) => self.hub_task(page, id, cx),
        }
    }

    fn hub_supervisor(&self, page: Div, cx: &Cx) -> Div {
        let board = &self.office.board;
        let data = &board.supervisor;
        let enabled = data.enabled;
        let panel = card()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(heading(tr!("v3-hub-supervisor")).text_lg())
                    .child(
                        hint(if enabled {
                            tr!("v3-hub-on")
                        } else {
                            tr!("v3-hub-off")
                        })
                        .text_color(rgb(if enabled {
                            GREEN
                        } else {
                            MUTED
                        })),
                    )
                    .child(div().flex_1())
                    .child(
                        control(
                            "hub-supervise",
                            if enabled {
                                tr!("v3-hub-disable")
                            } else {
                                tr!("v3-hub-enable")
                            },
                            cx,
                            move |s, w, cx| {
                                s.office_request(Action::Supervise { enabled: !enabled }, w, cx)
                            },
                        )
                        .when(!enabled, |b| b.primary())
                        .disabled(self.office.busy),
                    ),
            )
            .child(hint(tr!("v3-hub-supervisor-help")))
            .when(!data.summary.is_empty(), |d| {
                d.child(heading(data.summary.clone()).whitespace_normal())
            });
        let mut page = page.child(panel);
        for (name, values, fallback) in [
            (tr!("v3-hub-advice"), &data.advice, tr!("v3-hub-no-advice")),
            (tr!("v3-hub-scores"), &data.scores, tr!("v3-hub-no-scores")),
        ] {
            page = page.child(
                card()
                    .child(heading(name))
                    .when(values.is_empty(), |d| d.child(hint(fallback)))
                    .children(values.iter().map(|text| {
                        hint(text.clone())
                            .py_1()
                            .border_t_1()
                            .border_color(rgb(LINE))
                    })),
            );
        }
        page
    }

    fn hub_tasks(&self, mut page: Div, cx: &Cx) -> Div {
        const SIZE: usize = 18;
        let board = &self.office.board;
        let state = &self.office.hub;
        let budget = &board.team.budget;
        let used = board.team.used;
        let warn = budget.tokens > 0 && budget.tokens.saturating_sub(used) <= budget.tokens / 4;
        let mut summary = card()
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .child(heading(tr!("v3-hub")).text_lg())
                    .child(div().flex_1())
                    .child(team::budget_summary(&board.team)),
            )
            .when(budget.tokens > 0, |d| {
                d.child(meter(used, budget.tokens, if warn { WARN } else { GREEN }))
            });
        if !board.supervisor.summary.is_empty() {
            summary = summary.child(hint(board.supervisor.summary.clone()));
        }
        let workspace = &state.workspace;
        let mut roots = vec![(
            String::new(),
            tr!("v3-hub-all-projects").to_owned(),
            workspace.is_empty(),
        )];
        let unique: std::collections::BTreeSet<_> = board
            .jobs
            .iter()
            .flat_map(|j| j.workspaces.iter())
            .collect();
        roots.extend(
            unique
                .into_iter()
                .map(|r| (r.clone(), r.clone(), r == workspace)),
        );
        let mut list: Vec<_> = board
            .jobs
            .iter()
            .filter(|j| in_project(j, workspace))
            .collect();
        let mut filters = h_flex().gap_1().flex_wrap();
        for (filter, title) in [
            (Filter::All, tr!("v3-office-all")),
            (Filter::Running, tr!("v3-working")),
            (Filter::Waiting, tr!("v3-hub-waiting")),
            (Filter::Decisions, tr!("v3-office-attention")),
            (Filter::Finished, tr!("v3-office-finished")),
        ] {
            let count = list.iter().filter(|j| filter.includes(j.status)).count();
            filters = filters.child(
                control(
                    format!("hub-status-{filter:?}"),
                    format!("{title}  {count}"),
                    cx,
                    move |s, _, _| {
                        s.office.hub.filter = filter;
                        s.office.job_page = 0;
                    },
                )
                .when(state.filter == filter, |b| b.primary()),
            );
        }
        filters = filters.child(div().flex_1()).child(select(
            "hub-workspace",
            if workspace.is_empty() {
                tr!("v3-hub-all-projects")
            } else {
                workspace.as_str()
            },
            roots,
            cx,
            |s, name, _, _| {
                s.office.hub.workspace = name.to_owned();
                s.office.job_page = 0;
            },
        ));
        page = page.child(summary.child(filters));
        list.retain(|j| state.filter.includes(j.status));
        if list.is_empty() {
            return page.child(card().child(hint(tr!("v3-office-empty"))).child(control(
                "hub-intake",
                tr!("v3-office-intake"),
                cx,
                |s, w, cx| s.open_intake(w, cx),
            )));
        }
        list.sort_by_key(|job| display_order(job));
        let pages = list.len().div_ceil(SIZE);
        let at = self.office.job_page.min(pages - 1);
        let mut rows = card().gap(px(0.)).py(px(0.));
        for job in list.into_iter().skip(at * SIZE).take(SIZE) {
            rows = rows.child(self.hub_row(job, cx));
        }
        if pages > 1 {
            rows = rows.child(
                h_flex()
                    .gap_2()
                    .py_2()
                    .justify_end()
                    .child(
                        control("hub-prev", tr!("v3-review-prev"), cx, move |s, _, _| {
                            s.office.job_page = at.saturating_sub(1)
                        })
                        .disabled(at == 0),
                    )
                    .child(hint(format!("{} / {pages}", at + 1)))
                    .child(
                        control("hub-next", tr!("v3-review-next"), cx, move |s, _, _| {
                            s.office.job_page = at + 1
                        })
                        .disabled(at + 1 >= pages),
                    ),
            );
        }
        page.child(rows)
    }

    fn hub_row(&self, job: &Job, cx: &Cx) -> Div {
        let (label, color) = jobs::status(job.status);
        let id = job.id.clone();
        let model = model_name(&job.model);
        let project = job.workspaces.join(", ");
        let name = title(job);
        let done = job.workers.iter().filter(|w| w.report.is_some()).count();
        let count = job.workers.len();
        let mut status = v_flex()
            .w(px(98.))
            .flex_none()
            .gap_1()
            .child(heading(label).text_sm().text_color(rgb(color)));
        if count > 1 {
            status = status
                .child(meter(done as u64, count as u64, color))
                .child(hint(format!("{done} / {count}")));
        }
        let activity = job
            .activity
            .last()
            .filter(|_| job.status == Status::Running)
            .unwrap_or(&job.detail);
        let mut info = v_flex()
            .flex_1()
            .min_w_0()
            .child(heading(name).truncate())
            .when(!activity.is_empty(), |d| {
                d.child(hint(compact(activity, 128)).truncate())
            });
        if !project.is_empty() {
            info = info.child(
                hint(compact(&project, 96))
                    .text_color(rgb(GREEN))
                    .truncate(),
            );
        }
        let total = job.input_tokens.saturating_add(job.output_tokens);
        let usage = v_flex()
            .w(px(184.))
            .flex_none()
            .child(hint(model).truncate())
            .child(hint(tr!("v3-hub-tokens", count = total)))
            .when(job.elapsed > 0, |d| d.child(hint(elapsed(job.elapsed))));
        h_flex()
            .w_full()
            .gap_3()
            .py_2()
            .flex_none()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(status)
            .child(info)
            .child(usage)
            .when(job.managed && Filter::Waiting.includes(job.status), |d| {
                let (label, change) = if job.status == Status::Held {
                    (tr!("v3-office-resume"), Change::Resume)
                } else {
                    (tr!("v3-office-hold"), Change::Hold)
                };
                d.child(self.job_change(job, label, change, cx).ghost())
            })
            .child(
                control(
                    format!("hub-task-{id}"),
                    tr!("v3-hub-details"),
                    cx,
                    move |s, w, cx| {
                        s.hub_show(Tab::Task(id.clone()), w, cx);
                    },
                )
                .disabled(self.office.busy),
            )
    }
}

fn elapsed(seconds: u64) -> String {
    format!(
        "{}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_view_keeps_waiting_rows_in_server_order() {
        let make = |id: &str, status, updated_at| Job {
            id: id.into(),
            status,
            updated_at,
            ..Default::default()
        };
        let mut rows = vec![
            make("old", Status::Done, 1),
            make("a", Status::Held, 2),
            make("b", Status::Queued, 9),
            make("live", Status::Running, 1),
            make("latest", Status::Done, 3),
            make("ask", Status::Attention, 1),
        ];
        rows.sort_by_key(display_order);
        assert_eq!(
            rows.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(),
            ["live", "ask", "a", "b", "latest", "old"]
        );
        assert_eq!(
            rows.iter()
                .filter(|j| Filter::Waiting.includes(j.status))
                .count(),
            2
        );
        assert_eq!(elapsed(87_063), "24:11:03");
    }
}
