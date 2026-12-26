use super::*;

pub(super) struct Draft {
    pub key: (String, String),
    title: String,
    pub input: Entity<TextareaState>,
}

impl Draft {
    fn matches(&self, j: &Job) -> bool {
        question(j) && j.id == self.key.0 && j.turn == self.key.1
    }
}

impl Desk {
    pub(super) fn prepare_decisions(&mut self, w: &mut Window, cx: &mut Cx) {
        let jobs = &self.office.board.jobs;
        let drafts = &mut self.office.team.answers;
        drafts
            .retain(|d| jobs.iter().any(|j| d.matches(j)) || !d.input.read(cx).value().is_empty());
        for job in jobs.iter().filter(|j| question(j)) {
            if !drafts.iter().any(|d| d.matches(job)) {
                drafts.push(Draft {
                    key: (job.id.clone(), job.turn.clone()),
                    title: compact(
                        if job.title.is_empty() {
                            &job.message
                        } else {
                            &job.title
                        },
                        70,
                    ),
                    input: editor(tr!("v3-team-answer-hint"), w, cx),
                });
            }
        }
    }

    fn answers(&self, cx: &Cx) -> Vec<Answer> {
        self.office
            .team
            .answers
            .iter()
            .filter(|d| self.office.board.jobs.iter().any(|j| d.matches(j)))
            .filter_map(|d| {
                let text = d.input.read(cx).value();
                (!text.trim().is_empty()).then(|| Answer {
                    id: d.key.0.clone(),
                    turn: d.key.1.clone(),
                    message: text.trim().to_owned(),
                })
            })
            .collect()
    }

    pub(super) fn decision_page(&self, mut page: Div, cx: &Cx) -> Div {
        let drafts = &self.office.team.answers;
        if drafts.is_empty() {
            return page.child(card().child(hint(tr!("v3-team-no-questions"))));
        }
        let answers = self.answers(cx);
        let invalid = answers.len() > 32 || answers.iter().any(|a| a.message.len() > 4096);
        page = page.child(
            card()
                .child(
                    h_flex()
                        .gap_3()
                        .child(hint(tr!("v3-team-answer-help")).flex_1().min_w_0())
                        .child(
                            control(
                                "team-submit",
                                tr!("v3-team-reply", count = answers.len()),
                                cx,
                                |s, w, cx| {
                                    let answers = s.answers(cx);
                                    if !answers.is_empty() {
                                        s.office_request(Action::Answers { answers }, w, cx);
                                    }
                                },
                            )
                            .primary()
                            .disabled(self.office.busy || invalid || answers.is_empty()),
                        ),
                )
                .when(invalid, |d| {
                    d.child(hint(tr!("v3-team-answer-limit")).text_color(rgb(WARN)))
                }),
        );
        for (i, draft) in drafts.iter().enumerate() {
            let current = self.office.board.jobs.iter().find(|j| draft.matches(j));
            let mut row = h_flex()
                .gap_2()
                .flex_wrap()
                .child(div().font_semibold().child(draft.title.clone()));
            let mut detail = card();
            if let Some(job) = current {
                let file = job.file.clone();
                row = row
                    .child(hint(job.workspaces.join(", ")))
                    .child(hint(job.model.clone()))
                    .child(div().flex_1())
                    .child(
                        control(
                            format!("question-open-{i}"),
                            tr!("v3-open"),
                            cx,
                            move |s, w, cx| s.office_visit(file.clone(), w, cx),
                        )
                        .disabled(self.office.busy || job.file.is_empty()),
                    );
                detail = detail
                    .child(row)
                    .when(!job.paths.is_empty(), |d| {
                        d.child(hint(job.paths.join(", ")))
                    })
                    .child(
                        div()
                            .text_color(rgb(WARN))
                            .whitespace_normal()
                            .child(job.detail.clone()),
                    );
            } else {
                let key = draft.key.clone();
                row = row.child(div().flex_1()).child(
                    control(
                        format!("question-dismiss-{i}"),
                        tr!("v3-remove"),
                        cx,
                        move |s, _, _| s.office.team.answers.retain(|d| d.key != key),
                    )
                    .disabled(self.office.busy),
                );
                detail = detail
                    .child(row)
                    .child(hint(tr!("v3-team-stale")).text_color(rgb(WARN)));
            }
            page = page.child(
                detail.child(
                    div().h(px(72.)).flex_none().child(
                        Textarea::new(&draft.input)
                            .aria_label(format!("{} · {}", tr!("v3-team-decide"), draft.title))
                            .disabled(self.office.busy)
                            .h_full(),
                    ),
                ),
            );
        }
        page
    }
}
