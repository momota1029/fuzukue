//! An operator message and a handoff are scoped to one attempt. Never
//! retarget a draft when the board refreshes or a different worker starts.
use super::*;

pub(super) struct Relay {
    pub turn: String,
    pub input: Entity<TextareaState>,
}

pub(super) struct Handoff {
    id: String,
    turn: String,
    model: String,
}

impl Handoff {
    fn matches(&self, job: &Job) -> bool {
        self.id == job.id && self.turn == job.turn && job.handoff.contains(&self.model)
    }
}

impl Desk {
    pub(super) fn hub_task(&self, page: Div, id: &str, cx: &Cx) -> Div {
        let board = &self.office.board;
        let Some(job) = board.jobs.iter().find(|j| j.id == id) else {
            let empty = page.child(hint(tr!("v3-office-empty")));
            if self.office.hub.relays.contains_key(id) {
                return empty.child(self.hub_notes(
                    &Job {
                        id: id.to_owned(),
                        ..Default::default()
                    },
                    cx,
                ));
            }
            return empty;
        };
        let mut meta = h_flex()
            .gap_3()
            .flex_wrap()
            .when(job.managed && job.attempts > 0, |row| {
                row.child(hint(tr!(
                    "v3-hub-attempts",
                    count = job.attempts,
                    elapsed = elapsed(job.elapsed)
                )))
            })
            .child(hint(permissions::labels(job.permission).0));
        if let Some(micros) = job.router_micros {
            meta = meta.child(hint(format!(
                "OpenRouter · USD {}.{:06}",
                micros / 1_000_000,
                micros % 1_000_000
            )));
        }
        if !job.tools.is_empty() {
            meta = meta.child(hint(tr!("v3-hub-tools", tools = job.tools.join(", "))));
        }
        if schedules::can_schedule(board, job) {
            let id = job.id.clone();
            meta = meta.child(div().flex_1()).child(
                control("hub-repeat", tr!("v3-hub-repeat"), cx, move |s, w, cx| {
                    s.hub_show(Tab::Schedules, w, cx);
                    s.office.hub.schedule = Some(schedules::Form::new(&id, w, cx));
                })
                .disabled(self.office.busy || self.office.hub.schedule.is_some()),
            );
        }
        let mut page = page
            .child(self.job_card(job, cx).child(meta))
            .when(!job.checkpoint.is_empty() || !job.handoff.is_empty(), |d| {
                d.child(self.hub_handoff(job, cx))
            });
        if !job.notes.is_empty() || job.can_relay || self.office.hub.relays.contains_key(id) {
            page = page.child(self.hub_notes(job, cx));
        }
        if job.branch.is_empty() && !job.activity.is_empty() {
            page = page.child(
                card()
                    .child(heading(tr!("v3-hub-log")))
                    .children(job.activity.iter().map(|line| hint(line.clone()))),
            );
        }
        page
    }

    fn hub_handoff(&self, job: &Job, cx: &Cx) -> Div {
        let panel = card()
            .child(heading(tr!("v3-hub-checkpoint")))
            .when(!job.checkpoint.is_empty(), |d| {
                d.child(hint(job.checkpoint.clone()))
            });
        if job.handoff.is_empty() {
            return panel;
        }
        let selected = self.office.hub.handoff.as_ref().filter(|h| h.matches(job));
        let label = selected.map_or_else(
            || tr!("v3-hub-pick-model").to_owned(),
            |h| model_name(&h.model),
        );
        let id = job.id.clone();
        let turn = job.turn.clone();
        let choices = job
            .handoff
            .iter()
            .map(|m| {
                (
                    m.clone(),
                    model_name(m),
                    selected.is_some_and(|h| h.model == *m),
                )
            })
            .collect();
        let mut row = h_flex().gap_2().flex_wrap().child(select(
            "hub-model",
            label,
            choices,
            cx,
            move |s, model, _, _| {
                s.office.hub.handoff = Some(Handoff {
                    id: id.clone(),
                    turn: turn.clone(),
                    model: model.to_owned(),
                });
            },
        ));
        if let Some(h) = selected {
            let id = h.id.clone();
            let turn = h.turn.clone();
            let model = h.model.clone();
            row = row
                .child(hint(model_name(&model)))
                .child(div().flex_1())
                .child(
                    control("hub-cancel-handoff", tr!("v3-cancel"), cx, |s, _, _| {
                        s.office.hub.handoff = None
                    })
                    .disabled(self.office.busy),
                )
                .child(
                    control(
                        "hub-handoff",
                        tr!("v3-hub-hand-off"),
                        cx,
                        move |s, w, cx| {
                            s.office_request(
                                Action::Handoff {
                                    id: id.clone(),
                                    turn: turn.clone(),
                                    model: model.clone(),
                                },
                                w,
                                cx,
                            );
                        },
                    )
                    .primary()
                    .disabled(self.office.busy),
                );
        }
        panel
            .child(hint(tr!("v3-hub-handoff-help")).text_color(rgb(WARN)))
            .child(row)
    }

    fn hub_notes(&self, job: &Job, cx: &Cx) -> Div {
        let mut panel = card()
            .child(heading(tr!("v3-hub-notes")))
            .children(job.notes.iter().map(|line| {
                hint(line.clone())
                    .py_1()
                    .border_t_1()
                    .border_color(rgb(LINE))
            }));
        let busy = self.office.busy;
        if let Some(draft) = self.office.hub.relays.get(&job.id) {
            let stale = !job.can_relay || draft.turn != job.turn;
            let id = job.id.clone();
            let discard_id = id.clone();
            let turn = draft.turn.clone();
            let text = draft.input.read(cx).value();
            let len = text.trim().len();
            let invalid = !(1..=1024).contains(&len);
            panel = panel
                .child(
                    hint(if stale {
                        tr!("v3-hub-stale")
                    } else {
                        tr!("v3-hub-note-help")
                    })
                    .text_color(rgb(if stale { WARN } else { MUTED })),
                )
                .child(
                    div().h(px(72.)).flex_none().child(
                        Textarea::new(&draft.input)
                            .aria_label(tr!("v3-hub-notes"))
                            .disabled(busy)
                            .h_full(),
                    ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            hint(format!("{len} / 1024 B")).text_color(rgb(if len > 1024 {
                                WARN
                            } else {
                                MUTED
                            })),
                        )
                        .child(div().flex_1())
                        .child(
                            control("hub-drop-note", tr!("v3-cancel"), cx, move |s, _, _| {
                                s.office.hub.relays.remove(&discard_id);
                            })
                            .disabled(busy),
                        )
                        .child(
                            control("hub-relay", tr!("v3-hub-post"), cx, move |s, w, cx| {
                                s.office_request(
                                    Action::Relay {
                                        id: id.clone(),
                                        turn: turn.clone(),
                                        text: text.trim().to_owned(),
                                    },
                                    w,
                                    cx,
                                );
                            })
                            .primary()
                            .disabled(stale || invalid || busy),
                        ),
                );
        } else if job.can_relay {
            let id = job.id.clone();
            let turn = job.turn.clone();
            panel = panel.child(
                control(
                    "hub-add-note",
                    tr!("v3-hub-add-note"),
                    cx,
                    move |s, w, cx| {
                        let input = team::editor(tr!("v3-hub-add-note"), w, cx);
                        input.update(cx, |e, cx| e.focus(w, cx));
                        s.office.hub.relays.insert(
                            id.clone(),
                            Relay {
                                turn: turn.clone(),
                                input,
                            },
                        );
                    },
                )
                .disabled(busy),
            );
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_is_bound_to_the_reviewed_run_and_model() {
        let mut job = Job {
            id: "math".into(),
            turn: "a".into(),
            handoff: vec![String::new(), "claude:worker".into()],
            ..Default::default()
        };
        let selected = Handoff {
            id: job.id.clone(),
            turn: job.turn.clone(),
            model: String::new(),
        };
        assert!(selected.matches(&job));
        job.turn = "b".into();
        assert!(!selected.matches(&job));
        job.turn.clone_from(&selected.turn);
        job.handoff.remove(0);
        assert!(!selected.matches(&job));
    }
}
