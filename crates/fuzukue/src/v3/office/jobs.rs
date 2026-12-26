use super::*;

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Filter {
    #[default]
    All,
    Active,
    Attention,
    Unread,
    Done,
    Team,
}

impl Filter {
    fn matches(self, job: &Job) -> bool {
        match self {
            Self::All => true,
            Self::Team => !job.branch.is_empty(),
            Self::Active => matches!(
                job.status,
                Status::Running | Status::Queued | Status::Held | Status::Blocked
            ),
            Self::Attention => job.status == Status::Attention,
            Self::Unread => unread(job),
            Self::Done => matches!(job.status, Status::Done | Status::Cancelled),
        }
    }
}

pub(super) fn unread(job: &Job) -> bool {
    !job.seen
        && matches!(
            job.status,
            Status::Done | Status::Attention | Status::Cancelled
        )
}

pub(super) fn notification(
    previous: &Board,
    current: &Board,
    dialogue: Option<&str>,
) -> Option<String> {
    let known: HashMap<_, _> = previous
        .jobs
        .iter()
        .map(|job| ((&job.id, job.generation, &job.turn), job.status))
        .collect();
    let new: Vec<_> = current
        .jobs
        .iter()
        .filter(|job| {
            unread(job)
                && job.status != Status::Cancelled
                // The foreground conversation already presents a direct
                // request for input. Do not mark it read on the board.
                && !(job.status == Status::Attention
                    && !job.managed
                    && dialogue == Some(job.file.as_str()))
                && known.get(&(&job.id, job.generation, &job.turn)) != Some(&job.status)
        })
        .collect();
    match new.as_slice() {
        [] => None,
        [job] => Some(format!(
            "{}  ·  {}",
            status(job.status).0,
            compact(&job.title, 48)
        )),
        jobs => Some(tr!("v3-office-notice", count = jobs.len())),
    }
}

pub(super) fn subject<'a>(job: &Job, text: &'a str) -> &'a str {
    let text = text.trim();
    if !job.paths.is_empty() && text.starts_with('[') {
        if let Some((_, message)) = text.split_once(']') {
            if !message.trim().is_empty() && message.starts_with(char::is_whitespace) {
                return message.trim();
            }
        }
    }
    text
}

pub(super) fn status(status: Status) -> (&'static str, u32) {
    match status {
        Status::Running => (tr!("v3-working"), GREEN),
        Status::Queued => (tr!("v3-office-queued"), MUTED),
        Status::Held => (tr!("v3-office-held"), MUTED),
        Status::Blocked => (tr!("v3-office-blocked"), WARN),
        Status::Done => (tr!("v3-done"), GREEN),
        Status::Attention => (tr!("v3-office-attention"), WARN),
        Status::Cancelled => (tr!("v3-office-cancelled"), MUTED),
    }
}

pub(super) fn toggle(ids: &mut Vec<String>, id: &str) {
    if ids.iter().any(|v| v == id) {
        ids.retain(|v| v != id);
    } else {
        ids.push(id.into());
    }
}

pub(super) fn dependencies(
    jobs: &[Job],
    id: &str,
    after: &[String],
) -> Vec<(String, String, bool)> {
    jobs.iter()
        .filter(|j| j.managed && j.id != id)
        .filter_map(|j| {
            let chosen = after.contains(&j.id);
            (chosen
                || (!matches!(j.status, Status::Done | Status::Cancelled)
                    && !j.after.iter().any(|v| v == id)))
            .then(|| {
                (
                    j.id.clone(),
                    format!("{} · {}", compact(&j.title, 15), compact(&j.message, 28)),
                    chosen,
                )
            })
        })
        .collect()
}

impl Desk {
    pub(super) fn job_change(
        &self,
        job: &Job,
        label: &'static str,
        change: Change,
        cx: &Cx,
    ) -> Button {
        let id = format!("office-{}-{}-{change:?}", job.id, job.generation);
        let action = job_action(job, change);
        control(id, label, cx, move |s, w, cx| {
            s.office_request(action.clone(), w, cx);
        })
        .disabled(self.office.busy)
    }

    pub(super) fn job_card(&self, job: &Job, cx: &Cx) -> Div {
        let (label, color) = status(job.status);
        let file = job.file.clone();
        let mut actions = h_flex().gap_2().flex_wrap().child(
            control(
                format!("office-open-{}", job.id),
                tr!("v3-open"),
                cx,
                move |s, w, cx| {
                    s.office_visit(file.clone(), w, cx);
                },
            )
            .disabled(job.file.is_empty() || self.office.busy),
        );
        let editable =
            job.managed && matches!(job.status, Status::Queued | Status::Held | Status::Blocked);
        if editable {
            actions = actions
                .child(self.job_change(job, tr!("v3-up"), Change::Up, cx).ghost())
                .child(
                    self.job_change(job, tr!("v3-office-down"), Change::Down, cx)
                        .ghost(),
                );
            actions = if job.status == Status::Held {
                actions.child(self.job_change(job, tr!("v3-office-resume"), Change::Resume, cx))
            } else {
                actions.child(self.job_change(job, tr!("v3-office-hold"), Change::Hold, cx))
            };
            let id = job.id.clone();
            let generation = job.generation;
            let choices = dependencies(&self.office.board.jobs, &id, &job.after);
            if !choices.is_empty() {
                actions = actions.child(select(
                    format!("office-after-{id}-{generation}"),
                    format!("{} · {}", tr!("v3-office-after"), job.after.len()),
                    choices,
                    cx,
                    move |s, other, w, cx| {
                        let Some(job) = s
                            .office
                            .board
                            .jobs
                            .iter()
                            .find(|j| j.id == id && j.generation == generation)
                        else {
                            return;
                        };
                        let mut after = job.after.clone();
                        toggle(&mut after, other);
                        s.office_request(job_action(job, Change::After(after)), w, cx);
                    },
                ));
            }
        }
        if editable || job.status == Status::Running {
            actions = actions.child(self.job_change(job, tr!("v3-stop"), Change::Cancel, cx));
        }
        if team::question(job) {
            actions = actions.child(
                control(
                    format!("office-answer-{}", job.id),
                    tr!("v3-team-decide"),
                    cx,
                    |s, w, cx| s.show_team(team::Tab::Decisions, w, cx),
                )
                .disabled(self.office.busy),
            );
        }
        if job.managed && job.status == Status::Attention && job.needs_input {
            actions =
                actions.child(self.job_change(job, tr!("v3-office-resolve"), Change::Resolve, cx));
        }
        if job.managed && matches!(job.status, Status::Attention | Status::Cancelled) {
            actions =
                actions.child(self.job_change(job, tr!("v3-office-retry"), Change::Retry, cx));
        }
        if unread(job) {
            actions = actions.child(
                self.job_change(job, tr!("v3-office-read"), Change::Dismiss, cx)
                    .ghost(),
            );
        }
        let after = job
            .after
            .iter()
            .map(|id| {
                self.office
                    .board
                    .jobs
                    .iter()
                    .find(|j| &j.id == id)
                    .map_or_else(|| compact(id, 8), |j| compact(&j.message, 30))
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let title = subject(job, &job.title);
        let message = subject(job, &job.message);
        let heading = if title.is_empty() { message } else { title };
        let single = job.workers.first().filter(|_| job.workers.len() == 1);
        let repeated = single.is_some_and(|w| {
            job.detail
                .strip_prefix("0/1")
                .or_else(|| job.detail.strip_prefix("1/1"))
                .is_some_and(|task| {
                    task.trim() == w.task.trim()
                        && (self.office.page == Page::Progress || subject(job, task) == message)
                })
        });
        card()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .font_semibold()
                            .text_color(rgb(color))
                            .child(if unread(job) {
                                format!("●  {label}")
                            } else {
                                label.to_owned()
                            }),
                    )
                    .child(div().font_semibold().child(compact(heading, 64)))
                    .when(
                        self.office.page == Page::Queue && !job.paths.is_empty(),
                        |d| d.child(hint(compact(&job.paths.join(", "), 40))),
                    )
                    .child(div().flex_1())
                    .when(!job.model.is_empty(), |r| {
                        r.child(
                            hint(job.model.clone())
                                .font_semibold()
                                .text_color(rgb(GREEN)),
                        )
                    })
                    .when_some(
                        single.filter(|w| !w.model.is_empty() && w.model != job.model),
                        |r, w| {
                            r.child(
                                hint(format!("{}  {}", tr!("v3-agent-processor"), w.model))
                                    .font_semibold()
                                    .text_color(rgb(GREEN)),
                            )
                        },
                    )
                    .child(hint(tr!(
                        "v3-agent-usage",
                        input = job.input_tokens,
                        output = job.output_tokens
                    ))),
            )
            .when(
                !message.is_empty() && (message != heading || message.chars().count() > 64),
                |d| d.child(div().whitespace_normal().child(compact(message, 320))),
            )
            .when(
                !repeated && !job.detail.is_empty() && job.detail != job.message,
                |d| d.child(hint(compact(&job.detail, 480)).text_color(rgb(color))),
            )
            .when(!after.is_empty(), |d| {
                d.child(hint(format!("{}  {after}", tr!("v3-office-after"))))
            })
            .when(job.needs_input, |d| {
                d.child(hint(tr!("v3-office-resolve-help")).text_color(rgb(WARN)))
            })
            .when(
                matches!(self.office.page, Page::Progress | Page::Team | Page::Hub),
                |d| d.children(self.team_progress(job)),
            )
            .when(!job.branch.is_empty(), |d| {
                d.child(self.branch_row(job, cx))
            })
            .child(actions)
    }

    pub(super) fn jobs_page(&self, cx: &Cx) -> Div {
        let board = &self.office.board;
        let mut tabs = h_flex().flex_wrap().gap_2().items_center();
        for (filter, title) in [
            (Filter::All, tr!("v3-office-all")),
            (Filter::Active, tr!("v3-office-active")),
            (Filter::Attention, tr!("v3-office-attention")),
            (Filter::Unread, tr!("v3-office-unread")),
            (Filter::Done, tr!("v3-office-finished")),
        ] {
            let count = board.jobs.iter().filter(|j| filter.matches(j)).count();
            tabs = tabs.child(
                control(
                    format!("office-filter-{filter:?}"),
                    format!("{title}  {count}"),
                    cx,
                    move |s, _, _| {
                        s.office.filter = filter;
                        s.office.job_page = 0;
                    },
                )
                .when(self.office.filter == filter, |b| b.primary()),
            );
        }
        let page = v_flex()
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        div()
                            .text_lg()
                            .font_semibold()
                            .child(tr!("v3-office-queue")),
                    )
                    .child(div().flex_1())
                    .child(hint(tr!(
                        "v3-agent-usage",
                        input = board.input_tokens,
                        output = board.output_tokens
                    )))
                    .child(
                        control("office-refresh", tr!("v3-reload"), cx, |s, w, cx| {
                            s.office.error.clear();
                            s.office_request(Action::List, w, cx);
                        })
                        .disabled(self.office.busy || self.office.polling),
                    ),
            )
            .child(tabs);
        self.office_job_rows(page, self.office.filter, cx)
    }

    // Retain server order among waiting jobs when completed jobs move below
    // the active group. Bound the number of dropdowns and task reports in GPUI.
    pub(super) fn office_job_rows(&self, mut page: Div, filter: Filter, cx: &Cx) -> Div {
        const SIZE: usize = 24;
        let mut jobs: Vec<_> = self
            .office
            .board
            .jobs
            .iter()
            .filter(|job| filter.matches(job))
            .collect();
        if jobs.is_empty() {
            return page.child(card().child(hint(tr!("v3-office-empty"))));
        }
        if filter == Filter::Team {
            jobs.sort_by_key(|j| {
                (
                    !Filter::Active.matches(j) && !j.can_integrate && !team::question(j),
                    std::cmp::Reverse(j.updated_at),
                )
            });
        } else {
            jobs.sort_by_key(|j| !Filter::Active.matches(j));
        }
        let pages = jobs.len().div_ceil(SIZE);
        let at = self.office.job_page.min(pages - 1);
        if pages > 1 {
            page = page.child(
                h_flex()
                    .gap_2()
                    .child(
                        control(
                            "office-jobs-prev",
                            tr!("v3-review-prev"),
                            cx,
                            move |s, _, _| {
                                s.office.job_page = at.saturating_sub(1);
                            },
                        )
                        .disabled(at == 0),
                    )
                    .child(hint(format!("{} / {pages}", at + 1)))
                    .child(
                        control(
                            "office-jobs-next",
                            tr!("v3-review-next"),
                            cx,
                            move |s, _, _| {
                                s.office.job_page = at + 1;
                            },
                        )
                        .disabled(at + 1 >= pages),
                    ),
            );
        }
        for job in jobs.into_iter().skip(at * SIZE).take(SIZE) {
            page = page.child(self.job_card(job, cx));
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_labels_stay_visible_for_ordinary_chat_subjects() {
        let mut job = Job::default();
        assert_eq!(subject(&job, "[topic] question"), "[topic] question");
        job.paths.push("src".into());
        assert_eq!(subject(&job, "[src] update"), "update");
    }

    #[test]
    fn dependencies_omit_direct_turns_self_and_immediate_cycles() {
        let jobs: Vec<_> = ["new", "before", "after", "direct"]
            .into_iter()
            .map(|id| Job {
                id: id.into(),
                managed: id != "direct",
                after: if id == "after" {
                    vec!["new".into()]
                } else {
                    vec![]
                },
                ..Default::default()
            })
            .collect();
        let mut after = vec![];
        let choices = dependencies(&jobs, "new", &after);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].0, "before");
        toggle(&mut after, "before");
        assert!(dependencies(&jobs, "new", &after)[0].2);
        toggle(&mut after, "before");
        assert!(after.is_empty());
    }

    #[test]
    fn repeated_polls_only_notify_once_for_each_completion() {
        let mut board = Board::default();
        board.jobs.push(Job {
            status: Status::Running,
            ..Default::default()
        });
        let mut complete = board.clone();
        complete.jobs[0].status = Status::Done;
        assert!(notification(&board, &complete, None).is_some());
        assert!(notification(&complete, &complete, None).is_none());
        complete.jobs[0].seen = true;
        assert!(notification(&board, &complete, None).is_none());
    }

    #[test]
    fn direct_questions_in_the_open_chat_stay_unread_without_covering_the_review() {
        let previous = Board::default();
        let mut board = Board::default();
        board.jobs.push(Job {
            file: "open".into(),
            status: Status::Attention,
            ..Default::default()
        });
        let alert = |board: &Board| notification(&previous, board, Some("open"));
        assert!(alert(&board).is_none());
        assert!(unread(&board.jobs[0]));
        assert!(notification(&previous, &board, None).is_some());
        let mut other = board.jobs[0].clone();
        other.file = "background".into();
        other.title = "Other thread".into();
        board.jobs.push(other);
        assert!(alert(&board).unwrap().contains("Other thread"));
        board.jobs.pop();
        board.jobs[0].managed = true;
        assert!(alert(&board).is_some());
        board.jobs[0].managed = false;
        board.jobs[0].status = Status::Done;
        assert!(alert(&board).is_some());
    }

    #[test]
    fn a_retry_failing_before_launch_is_a_new_notice_but_a_stop_is_not() {
        let mut previous = Board::default();
        previous.jobs.push(Job {
            status: Status::Attention,
            ..Default::default()
        });
        let mut current = previous.clone();
        current.jobs[0].generation += 1;
        assert!(notification(&previous, &current, None).is_some());
        current.jobs[0].status = Status::Cancelled;
        assert!(notification(&previous, &current, None).is_none());
    }

    #[test]
    fn work_filters_do_not_hide_attention_after_reading() {
        let mut job = Job {
            status: Status::Attention,
            ..Default::default()
        };
        assert!(unread(&job));
        job.seen = true;
        assert!(!unread(&job));
        assert!(Filter::Attention.matches(&job));
        job.status = Status::Running;
        assert!(Filter::Active.matches(&job));
        assert!(!Filter::Done.matches(&job));
    }
}
