//! A desktop-only view of long-running goals. Never reuse the chat composer
//! for a queue answer. A new turn may replace the one the user is reading.
use super::*;
use fuzukue_v3::office::{Answer, Budget, TeamBoard};
use gpui_kit::component::input::{Input as Field, InputState};

mod decisions;
mod memory;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Goals,
    Decisions,
    Memory,
    Budget,
    Report,
}

#[derive(Default)]
pub(super) struct State {
    pub tab: Tab,
    answers: Vec<decisions::Draft>,
    memory: memory::Draft,
    budget: Option<BudgetForm>,
    integrating: Option<(String, String)>,
    expanded: Option<String>,
}

// Keep drafts intact on transport or server errors and across List refreshes.
pub(super) enum Receipt {
    Budget,
    Remember,
    Answers(Vec<(String, String)>),
    Other,
}

impl Receipt {
    pub fn for_action(action: &Action) -> Self {
        match action {
            Action::Budget { .. } => Self::Budget,
            Action::Remember { .. } => Self::Remember,
            Action::Answers { answers } => Self::Answers(
                answers
                    .iter()
                    .map(|a| (a.id.clone(), a.turn.clone()))
                    .collect(),
            ),
            _ => Self::Other,
        }
    }
}

impl State {
    pub fn received(&mut self, receipt: Receipt) {
        match receipt {
            Receipt::Budget => self.budget = None,
            Receipt::Remember => self.memory.input = None,
            Receipt::Answers(submitted) => self.answers.retain(|d| !submitted.contains(&d.key)),
            Receipt::Other => {}
        }
    }

    pub fn unsent(&self, cx: &gpui_kit::App) -> bool {
        self.memory
            .input
            .iter()
            .chain(self.answers.iter().map(|a| &a.input))
            .any(|f| !f.read(cx).value().is_empty())
            || self.budget.as_ref().is_some_and(|f| f.changed(cx))
    }
}

fn editor(placeholder: &'static str, w: &mut Window, cx: &mut Cx) -> Entity<TextareaState> {
    let editor = cx.new(|cx| TextareaState::new(w, cx).placeholder(placeholder));
    cx.subscribe(&editor, |s, _, ev, cx| {
        if matches!(ev, InputEvent::Change) {
            s.office.error.clear();
            cx.notify();
        }
    })
    .detach();
    editor
}

fn seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn question(job: &Job) -> bool {
    job.managed && job.needs_input && job.status == Status::Attention && !job.turn.is_empty()
}

impl Desk {
    pub(super) fn prepare_team(&mut self, w: &mut Window, cx: &mut Cx) {
        let state = &mut self.office.team;
        let board = &self.office.board;
        if !board.jobs.iter().any(|j| {
            j.can_integrate
                && state
                    .integrating
                    .as_ref()
                    .is_some_and(|(id, turn)| id == &j.id && turn == &j.turn)
        }) {
            state.integrating = None;
        }
        match state.tab {
            Tab::Decisions => self.prepare_decisions(w, cx),
            Tab::Memory => {
                state
                    .memory
                    .input
                    .get_or_insert_with(|| editor(tr!("v3-team-note-hint"), w, cx));
            }
            Tab::Budget if self.office.listed => {
                state
                    .budget
                    .get_or_insert_with(|| BudgetForm::new(&board.team.budget, w, cx));
            }
            _ => {}
        }
    }

    pub(super) fn show_team(&mut self, tab: Tab, w: &mut Window, cx: &mut Cx) {
        self.office.team.tab = tab;
        self.office.team.integrating = None;
        self.show_office(Page::Team, w, cx);
    }

    pub(crate) fn team_button(&self, cx: &Cx) -> Button {
        control("chat-team", tr!("v3-team"), cx, |s, w, cx| {
            s.show_team(Tab::Goals, w, cx)
        })
        .disabled(self.office.busy)
    }

    fn new_goal(&mut self, w: &mut Window, cx: &mut Cx) {
        self.show_office(Page::Intake, w, cx);
        if let Some(input) = &self.office.draft {
            input.update(cx, |e, cx| e.focus(w, cx));
        }
    }

    pub(super) fn team_page(&self, cx: &Cx) -> Div {
        let team = &self.office.board.team;
        let jobs = &self.office.board.jobs;
        let tab = self.office.team.tab;
        let questions = jobs.iter().filter(|j| question(j)).count();
        let goals = jobs.iter().filter(|j| !j.branch.is_empty()).count();
        let mut nav = h_flex().gap_2().flex_wrap();
        for (next, label) in [
            (Tab::Goals, format!("{}  {goals}", tr!("v3-team-goals"))),
            (
                Tab::Decisions,
                format!("{}  {questions}", tr!("v3-office-attention")),
            ),
            (Tab::Memory, tr!("v3-team-memory").to_owned()),
            (Tab::Budget, tr!("v3-team-budget").to_owned()),
            (Tab::Report, tr!("v3-team-report").to_owned()),
        ] {
            nav = nav.child(
                control(format!("team-{next:?}"), label, cx, move |s, w, cx| {
                    s.show_team(next, w, cx)
                })
                .when(tab == next, |b| b.primary())
                .disabled(self.office.busy),
            );
        }
        let page = v_flex().child(
            card()
                .child(
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .child(div().font_semibold().text_lg().child(tr!("v3-team")))
                        .child(div().flex_1())
                        .child(budget_summary(team))
                        .when(self.can_reserve_team(), |row| {
                            row.child(
                                control("team-new", tr!("v3-team-new"), cx, |s, w, cx| {
                                    s.new_goal(w, cx)
                                })
                                .disabled(self.office.busy),
                            )
                        }),
                )
                .child(nav),
        );
        match tab {
            Tab::Goals if goals == 0 => page.child(card().child(hint(tr!("v3-team-start")))),
            Tab::Goals => self.office_job_rows(page, jobs::Filter::Team, cx),
            Tab::Decisions => self.decision_page(page, cx),
            Tab::Memory => self.memory_page(page, cx),
            Tab::Budget => self.budget_page(page, cx),
            Tab::Report => {
                let mut lines = team.report.lines();
                let title = lines.next().unwrap_or(tr!("v3-office-empty"));
                page.child(
                    card()
                        .child(
                            div()
                                .font_semibold()
                                .whitespace_normal()
                                .child(title.to_owned()),
                        )
                        .children(lines.filter(|s| !s.trim().is_empty()).map(|s| {
                            div()
                                .py_2()
                                .border_t_1()
                                .border_color(rgb(LINE))
                                .whitespace_normal()
                                .child(s.to_owned())
                        })),
                )
            }
        }
    }
}

impl Desk {
    pub(super) fn branch_row(&self, job: &Job, cx: &Cx) -> Div {
        let id = job.id.clone();
        let turn = job.turn.clone();
        let in_team = self.office.page == Page::Team;
        let expanded = self.office.team.expanded.as_ref() == Some(&id);
        let confirming = self
            .office
            .team
            .integrating
            .as_ref()
            .is_some_and(|(i, t)| i == &id && t == &turn);
        let mut row = h_flex()
            .flex_wrap()
            .gap_2()
            .child(
                hint(job.branch.clone())
                    .text_color(rgb(GREEN))
                    .font_semibold(),
            )
            .when(job.updated_at != 0, |row| {
                row.child(hint(tr!(
                    "v3-team-ago",
                    minutes = seconds().saturating_sub(job.updated_at) / 60
                )))
            })
            .child(div().flex_1());
        if job.integrated {
            row = row.child(hint(tr!("v3-team-merged")).text_color(rgb(GREEN)));
        }
        if !in_team {
            return row.child(
                control(
                    format!("branch-open-{id}"),
                    tr!("v3-team"),
                    cx,
                    |s, w, cx| {
                        s.show_team(Tab::Goals, w, cx);
                    },
                )
                .disabled(self.office.busy),
            );
        }
        if !job.activity.is_empty() {
            let key = id.clone();
            row = row.child(
                control(
                    format!("team-log-{id}"),
                    if expanded {
                        tr!("v3-team-fold")
                    } else {
                        tr!("v3-team-activity")
                    },
                    cx,
                    move |s, _, _| s.office.team.expanded = (!expanded).then(|| key.clone()),
                )
                .ghost(),
            );
        }
        let mut panel = v_flex().gap_1();
        if job.can_integrate {
            if confirming {
                row = row.child(control(
                    format!("cancel-integration-{id}"),
                    tr!("v3-dismiss"),
                    cx,
                    |s, _, _| s.office.team.integrating = None,
                ));
            }
            row = row.child(
                control(
                    format!("team-integrate-{id}"),
                    if confirming {
                        tr!("v3-team-apply")
                    } else {
                        tr!("v3-team-integrate")
                    },
                    cx,
                    move |s, w, cx| {
                        if confirming {
                            s.office.team.integrating = None;
                            s.office_request(
                                Action::Integrate {
                                    id: id.clone(),
                                    turn: turn.clone(),
                                },
                                w,
                                cx,
                            );
                        } else {
                            s.office.team.integrating = Some((id.clone(), turn.clone()));
                        }
                    },
                )
                .primary()
                .disabled(self.office.busy),
            );
        }
        panel = panel.child(row);
        if confirming && job.can_integrate {
            panel = panel.child(
                hint(tr!(
                    "v3-team-apply-help",
                    workspace = job.workspaces.join(", ")
                ))
                .text_color(rgb(WARN)),
            );
        }
        if expanded {
            panel = panel.children(job.activity.iter().map(|s| hint(s.clone()).pl_2()));
        } else if let Some(last) = job
            .activity
            .last()
            .filter(|s| job.status == Status::Running && **s != job.detail)
        {
            panel = panel.child(hint(compact(last, 145)));
        }
        panel
    }
}

struct BudgetForm {
    initial: Budget,
    tokens: Entity<InputState>,
    hours: Entity<InputState>,
    parallel: Entity<InputState>,
}

fn parse_budget(tokens: &str, hours: &str, parallel: &str) -> Option<Budget> {
    let budget = Budget {
        tokens: tokens.trim().parse().ok()?,
        hours: hours.trim().parse().ok()?,
        parallel: parallel.trim().parse().ok()?,
    };
    ((1..=168).contains(&budget.hours) && (1..=8).contains(&budget.parallel)).then_some(budget)
}

impl BudgetForm {
    fn new(initial: &Budget, w: &mut Window, cx: &mut Cx) -> Self {
        let mut field = |value: String| {
            let input = cx.new(|cx| InputState::new(w, cx).default_value(value));
            cx.subscribe(&input, |s, _, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    s.office.error.clear();
                    cx.notify();
                }
            })
            .detach();
            input
        };
        Self {
            tokens: field(initial.tokens.to_string()),
            hours: field(initial.hours.to_string()),
            parallel: field(initial.parallel.to_string()),
            initial: initial.clone(),
        }
    }

    fn value(&self, cx: &gpui_kit::App) -> Option<Budget> {
        parse_budget(
            &self.tokens.read(cx).value(),
            &self.hours.read(cx).value(),
            &self.parallel.read(cx).value(),
        )
    }

    fn changed(&self, cx: &gpui_kit::App) -> bool {
        self.value(cx).as_ref() != Some(&self.initial)
    }
}

fn budget_summary(team: &TeamBoard) -> Div {
    let budget = &team.budget;
    let limit = budget.tokens;
    let quota = if limit == 0 {
        tr!("v3-team-unlimited").to_owned()
    } else {
        limit.to_string()
    };
    let warn = limit > 0 && limit.saturating_sub(team.used) <= limit / 4;
    hint(tr!(
        "v3-team-used",
        used = team.used,
        limit = quota,
        hours = budget.hours,
        parallel = budget.parallel
    ))
    .font_semibold()
    .text_color(rgb(if warn { WARN } else { GREEN }))
}

impl Desk {
    fn codex_budget(&self, cx: &Cx) -> Div {
        let limits = &self.office.board.team.codex;
        let enabled = limits.enabled;
        let panel = card()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(div().font_semibold().child(tr!("v3-team-codex")))
                    .child(div().flex_1())
                    .when(enabled, |r| {
                        r.child(
                            control(
                                "team-codex-refresh",
                                tr!("v3-team-refresh"),
                                cx,
                                |s, w, cx| {
                                    s.office_request(Action::CodexLimits { enabled: true }, w, cx);
                                },
                            )
                            .disabled(self.office.busy),
                        )
                    })
                    .child(
                        control(
                            "team-codex-toggle",
                            if enabled {
                                tr!("v3-team-disable")
                            } else {
                                tr!("v3-team-enable")
                            },
                            cx,
                            move |s, w, cx| {
                                s.office_request(Action::CodexLimits { enabled: !enabled }, w, cx);
                            },
                        )
                        .disabled(self.office.busy || self.demo),
                    ),
            )
            .child(hint(tr!("v3-team-codex-help")));
        if !enabled {
            return panel;
        }
        let now = seconds();
        let mut info = h_flex().gap_3().flex_wrap();
        if !limits.unavailable && limits.checked_at > 0 {
            if let Some(percent) = limits.remaining {
                info = info.child(
                    hint(tr!("v3-team-remaining", percent = percent))
                        .font_semibold()
                        .text_color(rgb(if percent <= 25 { WARN } else { GREEN })),
                );
            }
            if limits.resets_at > now {
                info = info.child(hint(tr!(
                    "v3-team-codex-reset",
                    minutes = limits.resets_at.saturating_sub(now).div_ceil(60)
                )));
            }
        }
        let label = if limits.blocked {
            tr!("v3-team-codex-blocked")
        } else if limits.unavailable {
            tr!("v3-team-codex-unavailable")
        } else if limits.checked_at == 0 {
            tr!("v3-team-codex-pending")
        } else if limits.remaining.is_some_and(|n| n <= 25) {
            tr!("v3-team-saving")
        } else {
            tr!("v3-team-codex-enabled")
        };
        info = info.child(
            hint(label).text_color(rgb(if limits.blocked || limits.unavailable {
                WARN
            } else {
                MUTED
            })),
        );
        if limits.checked_at > 0 {
            info = info.child(hint(tr!(
                "v3-team-ago",
                minutes = now.saturating_sub(limits.checked_at) / 60
            )));
        }
        panel.child(info)
    }

    fn budget_page(&self, page: Div, cx: &Cx) -> Div {
        let Some(form) = &self.office.team.budget else {
            return page;
        };
        let current = &self.office.board.team;
        let value = form.value(cx);
        let stale = form.initial != current.budget;
        let mut fields = h_flex().gap_3().flex_wrap();
        for (key, label, input) in [
            ("team-tokens", tr!("v3-team-tokens"), &form.tokens),
            ("team-hours", tr!("v3-team-hours"), &form.hours),
            ("team-parallel", tr!("v3-team-parallel"), &form.parallel),
        ] {
            fields = fields.child(
                v_flex().gap_1().w(px(224.)).child(hint(label)).child(
                    Field::new(input)
                        .id(key)
                        .aria_label(label)
                        .disabled(self.office.busy),
                ),
            );
        }
        let budget = &current.budget;
        let left = budget.tokens.saturating_sub(current.used);
        let mut overview = card()
            .child(div().font_semibold().child(tr!("v3-team-window")))
            .child(hint(tr!("v3-team-budget-help")));
        if budget.tokens > 0 {
            let pct = (left as f64 / budget.tokens as f64) as f32;
            overview = overview
                .child(
                    div().w_full().rounded_md().bg(rgb(LINE)).child(
                        div()
                            .h(px(6.))
                            .rounded_md()
                            .w(gpui_kit::relative(pct))
                            .bg(rgb(if pct <= 0.25 { WARN } else { GREEN })),
                    ),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .child(hint(tr!("v3-team-left", count = left)))
                        .when(current.resets_at > seconds(), |r| {
                            r.child(hint(tr!(
                                "v3-team-reset",
                                minutes = current.resets_at.saturating_sub(seconds()).div_ceil(60)
                            )))
                        })
                        .when(left <= budget.tokens / 4, |r| {
                            r.child(
                                hint(if left == 0 {
                                    tr!("v3-team-paused")
                                } else {
                                    tr!("v3-team-saving")
                                })
                                .text_color(rgb(WARN)),
                            )
                        }),
                );
        }
        page.child(overview).child(self.codex_budget(cx)).child(
            card()
                .child(div().font_semibold().child(tr!("v3-team-budget")))
                .child(fields)
                .when(stale || value.is_none(), |d| {
                    d.child(
                        hint(if stale {
                            tr!("v3-team-changed")
                        } else {
                            tr!("v3-team-invalid")
                        })
                        .text_color(rgb(WARN)),
                    )
                })
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            control("team-save-budget", tr!("v3-save"), cx, |s, w, cx| {
                                if let Some(form) = &s.office.team.budget {
                                    if let Some(budget) = form
                                        .value(cx)
                                        .filter(|_| form.initial == s.office.board.team.budget)
                                    {
                                        s.office_request(Action::Budget { budget }, w, cx);
                                    }
                                }
                            })
                            .primary()
                            .disabled(
                                self.office.busy || value.is_none() || stale || !form.changed(cx),
                            ),
                        )
                        .child(
                            control("team-reset-budget", tr!("v3-reload"), cx, |s, w, cx| {
                                s.office.team.budget = None;
                                s.prepare_team(w, cx);
                            })
                            .disabled(self.office.busy),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pending_reservations_offer_batch_replies() {
        let mut job = Job {
            managed: true,
            status: Status::Attention,
            turn: "a".into(),
            needs_input: true,
            ..Default::default()
        };
        assert!(question(&job));
        job.status = Status::Running;
        assert!(!question(&job));
        job.status = Status::Attention;
        job.needs_input = false;
        assert!(!question(&job));
        job.needs_input = true;
        job.managed = false;
        assert!(!question(&job));
    }

    #[test]
    fn budget_limits_are_checked_before_submit() {
        assert_eq!(parse_budget("0", "24", "4"), Some(Budget::default()));
        assert_eq!(parse_budget("1", "168", "8").unwrap().tokens, 1);
        for (tokens, hours, parallel) in [
            ("", "1", "1"),
            ("-1", "1", "1"),
            ("0", "0", "1"),
            ("0", "169", "1"),
            ("1", "1", "0"),
            ("1", "1", "9"),
        ] {
            assert_eq!(parse_budget(tokens, hours, parallel), None);
        }
    }
}
