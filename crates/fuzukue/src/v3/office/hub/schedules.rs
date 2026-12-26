//! Schedule only an existing reservation. The server retains the original
//! prompt and grants, and computes trigger times in its own time zone.
use super::*;
use fuzukue_v3::office::{Schedule, Trigger};
use gpui_kit::component::input::{Input as Field, InputState};

pub(super) fn can_schedule(board: &Board, job: &Job) -> bool {
    job.managed
        && !job.id.starts_with("scheduled/")
        && !board.schedules.iter().any(|s| s.id == job.id)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Interval,
    Daily,
    Weekly,
    Changed,
    After,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Interval => tr!("v3-hub-interval"),
            Self::Daily => tr!("v3-hub-daily"),
            Self::Weekly => tr!("v3-hub-weekly"),
            Self::Changed => tr!("v3-hub-changed"),
            Self::After => tr!("v3-hub-after"),
        }
    }
}

fn days() -> [&'static str; 7] {
    [
        tr!("v3-hub-mon"),
        tr!("v3-hub-tue"),
        tr!("v3-hub-wed"),
        tr!("v3-hub-thu"),
        tr!("v3-hub-fri"),
        tr!("v3-hub-sat"),
        tr!("v3-hub-sun"),
    ]
}

fn day(weekday: u8) -> &'static str {
    days()
        .get(weekday.wrapping_sub(1) as usize)
        .copied()
        .unwrap_or("—")
}

fn clock(text: &str) -> Option<(u8, u8)> {
    let (h, m) = text.trim().split_once(':')?;
    if !(1..=2).contains(&h.len())
        || m.len() != 2
        || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let hour = h.parse().ok()?;
    let minute = m.parse().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

fn choice(job: &Job) -> String {
    format!("{} · {}", compact(&title(job), 35), compact(&job.id, 8))
}

fn name(board: &Board, id: &str) -> String {
    board
        .jobs
        .iter()
        .find(|j| j.id == id)
        .map_or_else(|| compact(id, 40), title)
}

fn describe(board: &Board, trigger: &Trigger) -> String {
    match trigger {
        Trigger::Daily { hour, minute } => format!("{} {hour:02}:{minute:02}", Mode::Daily.label()),
        Trigger::Weekly {
            weekday,
            hour,
            minute,
        } => format!(
            "{} {} {hour:02}:{minute:02}",
            Mode::Weekly.label(),
            day(*weekday)
        ),
        Trigger::Interval { minutes } => tr!("v3-hub-every", minutes = *minutes),
        Trigger::Changed { path } => format!("{} · {path}", Mode::Changed.label()),
        Trigger::After { id } => format!("{} · {}", Mode::After.label(), name(board, id)),
    }
}

pub(super) struct Form {
    id: String,
    mode: Mode,
    weekday: u8,
    after: String,
    time: Entity<InputState>,
    path: Entity<InputState>,
    minutes: Entity<InputState>,
    limit: Entity<InputState>,
}

impl Form {
    pub(super) fn new(id: &str, w: &mut Window, cx: &mut Cx) -> Self {
        let mut input = |value: &'static str| {
            let field = cx.new(|cx| InputState::new(w, cx).default_value(value));
            cx.subscribe(&field, |s, _, ev, cx| {
                if matches!(ev, InputEvent::Change) {
                    s.office.error.clear();
                    cx.notify();
                }
            })
            .detach();
            field
        };
        Self {
            id: id.to_owned(),
            mode: Mode::Daily,
            weekday: 1,
            after: String::new(),
            time: input("09:00"),
            path: input(""),
            minutes: input("60"),
            limit: input("1"),
        }
    }

    fn action(&self, board: &Board, cx: &gpui_kit::App) -> Option<Action> {
        let job = board
            .jobs
            .iter()
            .find(|j| j.id == self.id && can_schedule(board, j))?;
        let trigger = match self.mode {
            Mode::Interval => {
                let minutes = self.minutes.read(cx).value().trim().parse().ok()?;
                if !(1..=525600).contains(&minutes) {
                    return None;
                }
                Trigger::Interval { minutes }
            }
            Mode::Daily | Mode::Weekly => {
                let (hour, minute) = clock(&self.time.read(cx).value())?;
                if self.mode == Mode::Daily {
                    Trigger::Daily { hour, minute }
                } else {
                    Trigger::Weekly {
                        weekday: self.weekday,
                        hour,
                        minute,
                    }
                }
            }
            Mode::Changed => {
                let path = self.path.read(cx).value().trim().replace('\\', "/");
                if !fuzukue_v3::office::valid_area(&path) || job.workspaces.len() != 1 {
                    return None;
                }
                Trigger::Changed { path }
            }
            Mode::After => {
                if !board
                    .jobs
                    .iter()
                    .any(|j| j.managed && j.id != job.id && j.id == self.after)
                {
                    return None;
                }
                Trigger::After {
                    id: self.after.clone(),
                }
            }
        };
        let limit = if self.mode == Mode::After {
            1
        } else {
            self.limit.read(cx).value().trim().parse().ok()?
        };
        (1..=365).contains(&limit).then(|| Action::Schedule {
            id: self.id.clone(),
            trigger,
            limit,
        })
    }
}

fn field(
    id: &'static str,
    label: &'static str,
    input: &Entity<InputState>,
    width: f32,
    busy: bool,
) -> Div {
    v_flex()
        .gap_1()
        .w(px(width))
        .child(hint(label))
        .child(Field::new(input).id(id).aria_label(label).disabled(busy))
}

impl Desk {
    pub(super) fn hub_schedules(&self, page: Div, cx: &Cx) -> Div {
        let board = &self.office.board;
        let mut intro = card()
            .child(heading(tr!("v3-hub-schedules")).text_lg())
            .child(hint(tr!("v3-hub-schedule-help")));
        if let Some(form) = &self.office.hub.schedule {
            intro = intro.child(self.hub_schedule_form(form, cx));
        } else {
            let choices: Vec<_> = board
                .jobs
                .iter()
                .filter(|j| can_schedule(board, j))
                .map(|j| (j.id.clone(), choice(j), false))
                .collect();
            if choices.is_empty() {
                intro = intro.child(hint(tr!("v3-hub-no-templates")));
            } else {
                intro = intro.child(h_flex().child(select(
                    "hub-source",
                    tr!("v3-hub-source"),
                    choices,
                    cx,
                    |s, id, w, cx| s.office.hub.schedule = Some(Form::new(id, w, cx)),
                )));
            }
        }
        page.child(intro).children(
            board
                .schedules
                .iter()
                .map(|rule| self.hub_schedule(rule, cx)),
        )
    }

    fn hub_schedule_form(&self, form: &Form, cx: &Cx) -> Div {
        let board = &self.office.board;
        let busy = self.office.busy;
        let cancel = control("hub-drop-rule", tr!("v3-cancel"), cx, |s, _, _| {
            s.office.hub.schedule = None;
            s.office.error.clear();
        })
        .disabled(busy);
        let Some(job) = board
            .jobs
            .iter()
            .find(|j| j.id == form.id && can_schedule(board, j))
        else {
            return v_flex()
                .gap_2()
                .child(hint(tr!("v3-hub-template-changed")).text_color(rgb(WARN)))
                .child(cancel);
        };
        let mut context = vec![
            job.title.clone(),
            job.original_models
                .iter()
                .map(|id| model_name(id))
                .collect::<Vec<_>>()
                .join(", "),
            permissions::labels(job.permission).0.to_owned(),
            job.workspaces.join(", "),
        ];
        context.retain(|part| !part.is_empty());
        let mut panel = v_flex()
            .gap_2()
            .child(heading(job.message.clone()).whitespace_normal())
            .child(hint(context.join(" · ")))
            .when(!job.tools.is_empty(), |p| {
                p.child(hint(tr!("v3-hub-tools", tools = job.tools.join(", "))))
            });
        let mut modes = h_flex().gap_1().flex_wrap();
        for mode in [
            Mode::Daily,
            Mode::Weekly,
            Mode::Interval,
            Mode::Changed,
            Mode::After,
        ] {
            modes = modes.child(
                control(
                    format!("hub-trigger-{mode:?}"),
                    mode.label(),
                    cx,
                    move |s, _, _| {
                        if let Some(form) = s.office.hub.schedule.as_mut() {
                            form.mode = mode;
                            s.office.error.clear();
                        }
                    },
                )
                .when(mode == form.mode, |b| b.primary())
                .disabled(busy),
            );
        }
        panel = panel.child(modes);
        let mut settings = h_flex().gap_3().flex_wrap();
        match form.mode {
            Mode::Weekly | Mode::Daily => {
                if form.mode == Mode::Weekly {
                    let days = days()
                        .into_iter()
                        .enumerate()
                        .map(|(i, label)| {
                            (
                                (i + 1).to_string(),
                                label.to_owned(),
                                i + 1 == form.weekday as usize,
                            )
                        })
                        .collect();
                    settings = settings.child(select(
                        "hub-weekday",
                        day(form.weekday),
                        days,
                        cx,
                        |s, value, _, _| {
                            if let (Some(form), Ok(n)) =
                                (s.office.hub.schedule.as_mut(), value.parse())
                            {
                                form.weekday = n;
                            }
                        },
                    ));
                }
                settings = settings.child(field(
                    "hub-time",
                    tr!("v3-hub-server-time"),
                    &form.time,
                    244.,
                    busy,
                ));
            }
            Mode::Interval => {
                settings = settings.child(field(
                    "hub-minutes",
                    tr!("v3-hub-minutes"),
                    &form.minutes,
                    244.,
                    busy,
                ));
            }
            Mode::Changed => {
                if job.workspaces.len() != 1 {
                    panel = panel.child(hint(tr!("v3-hub-one-root")).text_color(rgb(WARN)));
                } else {
                    settings = settings.child(field(
                        "hub-path",
                        tr!("v3-hub-path"),
                        &form.path,
                        326.,
                        busy,
                    ));
                }
            }
            Mode::After => {
                let choices = board
                    .jobs
                    .iter()
                    .filter(|j| j.managed && j.id != form.id)
                    .map(|j| (j.id.clone(), choice(j), j.id == form.after))
                    .collect();
                let label = if form.after.is_empty() {
                    tr!("v3-office-after").to_owned()
                } else {
                    name(board, &form.after)
                };
                settings = settings
                    .child(select("hub-after", label, choices, cx, |s, id, _, _| {
                        if let Some(form) = s.office.hub.schedule.as_mut() {
                            form.after = id.to_owned();
                        }
                    }))
                    .child(hint(tr!("v3-hub-after-help")));
            }
        }
        if form.mode != Mode::After {
            settings = settings.child(field(
                "hub-limit",
                tr!("v3-hub-limit"),
                &form.limit,
                178.,
                busy,
            ));
        }
        let action = form.action(board, cx);
        let disabled = action.is_none() || busy;
        panel = panel.child(settings);
        if let Some(Action::Schedule { trigger, .. }) = &action {
            panel = panel.child(hint(describe(board, trigger)).text_color(rgb(GREEN)));
        } else if form.mode != Mode::Changed || job.workspaces.len() == 1 {
            let help = match form.mode {
                Mode::Changed => tr!("v3-hub-check-path"),
                Mode::After => tr!("v3-hub-check-after"),
                _ => tr!("v3-hub-check-input"),
            };
            panel = panel.child(hint(help).text_color(rgb(WARN)));
        }
        panel
            .child(hint(tr!("v3-hub-repeat-help")).text_color(rgb(WARN)))
            .child(
                h_flex().gap_2().justify_end().child(cancel).child(
                    control(
                        "hub-save-rule",
                        tr!("v3-hub-schedule-save"),
                        cx,
                        move |s, w, cx| {
                            if let Some(action) = action.clone() {
                                s.office_request(action, w, cx);
                            }
                        },
                    )
                    .primary()
                    .disabled(disabled),
                ),
            )
    }

    fn hub_schedule(&self, rule: &Schedule, cx: &Cx) -> Div {
        use ScheduleControl::*;
        let board = &self.office.board;
        let busy = self.office.busy;
        let id = &rule.id;
        let finished = rule.issued >= rule.limit;
        let status = if finished {
            tr!("v3-done")
        } else if rule.paused {
            tr!("v3-hub-paused")
        } else {
            tr!("v3-hub-on")
        };
        let mut row = h_flex()
            .gap_2()
            .flex_wrap()
            .child(heading(status).text_color(rgb(if rule.paused { WARN } else { GREEN })))
            .child(heading(name(board, id)).flex_1().min_w_0().truncate())
            .child(hint(tr!(
                "v3-hub-issued",
                count = rule.issued,
                limit = rule.limit
            )));
        let action = |command, label: &'static str| {
            let generation = rule.generation.clone();
            control(
                format!("hub-rule-{generation}-{command:?}"),
                label,
                cx,
                move |s, w, cx| {
                    s.office_request(
                        Action::ScheduleControl {
                            generation: generation.clone(),
                            control: command,
                        },
                        w,
                        cx,
                    );
                },
            )
            .disabled(busy)
        };
        if self.office.hub.deleting.as_ref() == Some(&rule.generation) {
            row = row
                .child(
                    control(
                        format!("hub-cancel-{id}"),
                        tr!("v3-cancel"),
                        cx,
                        |s, _, _| s.office.hub.deleting = None,
                    )
                    .disabled(busy),
                )
                .child(action(Delete, tr!("v3-hub-delete")));
        } else {
            if !finished {
                row = row.child(if rule.paused {
                    action(Resume, tr!("v3-hub-resume"))
                } else {
                    action(Pause, tr!("v3-hub-pause"))
                });
            }
            let key = rule.generation.clone();
            row = row.child(
                control(
                    format!("hub-delete-{id}"),
                    tr!("v3-delete"),
                    cx,
                    move |s, _, _| s.office.hub.deleting = Some(key.clone()),
                )
                .disabled(busy),
            );
        }
        let mut detail = h_flex()
            .gap_3()
            .flex_wrap()
            .child(hint(describe(board, &rule.trigger)))
            .when(rule.next_at != 0 && !rule.paused && !finished, |d| {
                d.child(hint(tr!(
                    "v3-hub-next",
                    minutes = rule.next_at.saturating_sub(team::seconds()).div_ceil(60)
                )))
            });
        if !rule.last_job.is_empty() && board.jobs.iter().any(|j| j.id == rule.last_job) {
            let key = rule.last_job.clone();
            detail = detail.child(div().flex_1()).child(
                control(
                    format!("hub-last-{id}"),
                    tr!("v3-hub-last"),
                    cx,
                    move |s, w, cx| s.hub_show(Tab::Task(key.clone()), w, cx),
                )
                .disabled(busy),
            );
        }
        card()
            .child(row)
            .child(detail)
            .when(!rule.detail.is_empty(), |d| {
                d.child(hint(rule.detail.clone()))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_only_valid_wall_times() {
        assert_eq!(clock("00:00"), Some((0, 0)));
        assert_eq!(clock(" 9:30 "), Some((9, 30)));
        assert_eq!(clock("23:59"), Some((23, 59)));
        for invalid in ["24:00", "09:60", "09:5", "19", "+8:15", "12:34:00"] {
            assert_eq!(clock(invalid), None);
        }
    }

    #[test]
    fn only_a_managed_original_can_be_repeated() {
        let mut job = Job {
            id: "template".into(),
            ..Default::default()
        };
        let board = Board::default();
        assert!(!can_schedule(&board, &job));
        job.managed = true;
        assert!(can_schedule(&board, &job));
        job.id = "scheduled/template/1".into();
        assert!(!can_schedule(&board, &job));
    }
}
