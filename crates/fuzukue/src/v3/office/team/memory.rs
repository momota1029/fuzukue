use super::*;

#[derive(Default)]
pub(super) struct Draft {
    workspace: String,
    skill: bool,
    removing: Option<String>,
    pub input: Option<Entity<TextareaState>>,
}

impl Desk {
    fn choose_memory_workspace(&mut self, w: &mut Window, cx: &mut Cx) {
        let picker = file_dialog::development(&self.servers, w, cx);
        cx.spawn(async move |desk, cx| {
            if let Ok(file_dialog::Choice::Server { path, .. }) = picker.await {
                let _ = desk.update(cx, |s, cx| {
                    if !s.office.busy
                        && s.office.page == Page::Team
                        && s.office.team.tab == Tab::Memory
                    {
                        s.office.team.memory.workspace = path;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn memory_form(&self, cx: &Cx) -> Div {
        let draft = &self.office.team.memory;
        let Some(input) = &draft.input else {
            return card();
        };
        let board = &self.office.board;
        let workspaces = board
            .jobs
            .iter()
            .flat_map(|job| &job.workspaces)
            .chain(
                self.threads
                    .iter()
                    .flat_map(|t| t.development.iter().flatten()),
            )
            .chain(board.team.notes.iter().map(|n| &n.workspace))
            .chain(board.team.suggestions.iter().map(|s| &s.workspace))
            .collect::<std::collections::BTreeSet<_>>();
        let choices = workspaces
            .into_iter()
            .map(|w| (w.clone(), w.clone(), w == &draft.workspace))
            .collect();
        let text = input.read(cx).value();
        let long = text.trim().chars().count() > 2000;
        let selected = if draft.workspace.is_empty() {
            tr!("v3-team-workspace")
        } else {
            &draft.workspace
        };
        card()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(select(
                        "team-root",
                        selected,
                        choices,
                        cx,
                        |s, alias, _, _| s.office.team.memory.workspace = alias.to_owned(),
                    ))
                    .child(
                        control("team-browse", tr!("v3-dev-add"), cx, |s, w, cx| {
                            s.choose_memory_workspace(w, cx)
                        })
                        .disabled(self.office.busy),
                    )
                    .child(div().flex_1())
                    .children(
                        [(false, tr!("v3-team-note")), (true, tr!("v3-team-skill"))].map(
                            |(skill, label)| {
                                control(
                                    format!("team-memory-{skill}"),
                                    label,
                                    cx,
                                    move |s, _, _| s.office.team.memory.skill = skill,
                                )
                                .when(draft.skill == skill, |b| b.primary())
                                .disabled(self.office.busy)
                            },
                        ),
                    ),
            )
            .child(hint(tr!("v3-team-memory-help")))
            .child(
                div().h(px(90.)).flex_none().child(
                    Textarea::new(input)
                        .aria_label(tr!("v3-team-memory"))
                        .disabled(self.office.busy)
                        .h_full(),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(hint(draft.workspace.clone()).text_color(rgb(GREEN)))
                    .when(long, |r| {
                        r.child(hint(tr!("v3-team-note-limit")).text_color(rgb(WARN)))
                    })
                    .child(div().flex_1())
                    .child(
                        control(
                            "team-memory-clear",
                            tr!("v3-office-clear"),
                            cx,
                            |s, w, cx| {
                                if let Some(input) = &s.office.team.memory.input {
                                    input.update(cx, |e, cx| e.set_value("", w, cx));
                                }
                            },
                        )
                        .ghost()
                        .disabled(self.office.busy || text.is_empty()),
                    )
                    .child(
                        control(
                            "team-memory-save",
                            if draft.skill {
                                tr!("v3-team-approve")
                            } else {
                                tr!("v3-team-remember")
                            },
                            cx,
                            |s, w, cx| {
                                let draft = &s.office.team.memory;
                                if let Some(input) = &draft.input {
                                    let action = Action::Remember {
                                        workspace: draft.workspace.clone(),
                                        skill: draft.skill,
                                        text: input.read(cx).value().trim().to_owned(),
                                    };
                                    s.office_request(action, w, cx);
                                }
                            },
                        )
                        .primary()
                        .disabled(
                            self.office.busy
                                || long
                                || text.trim().is_empty()
                                || draft.workspace.is_empty(),
                        ),
                    ),
            )
    }

    pub(super) fn memory_page(&self, mut page: Div, cx: &Cx) -> Div {
        page = page.child(self.memory_form(cx));
        let draft = &self.office.team.memory;
        let team = &self.office.board.team;
        let editing = draft
            .input
            .as_ref()
            .is_some_and(|input| !input.read(cx).value().is_empty());
        if !team.suggestions.is_empty() {
            page = page.child(div().font_semibold().child(tr!("v3-team-suggestions")));
        }
        for (i, suggestion) in team.suggestions.iter().enumerate() {
            let suggestion = suggestion.clone();
            page = page.child(
                card()
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(div().font_semibold().child(suggestion.workspace.clone()))
                            .child(hint(tr!("v3-team-repeats", count = suggestion.count)))
                            .child(div().flex_1())
                            .child(
                                control(
                                    format!("team-preview-{i}"),
                                    tr!("v3-team-preview"),
                                    cx,
                                    move |s, w, cx| {
                                        let draft = &mut s.office.team.memory;
                                        if let Some(input) = &draft.input {
                                            if !input.read(cx).value().is_empty() {
                                                return;
                                            }
                                            draft.workspace.clone_from(&suggestion.workspace);
                                            draft.skill = true;
                                            input.update(cx, |e, cx| {
                                                e.set_value(suggestion.text.clone(), w, cx);
                                                e.focus(w, cx);
                                            });
                                        }
                                    },
                                )
                                .disabled(editing || self.office.busy),
                            ),
                    )
                    .child(
                        div()
                            .whitespace_normal()
                            .child(team.suggestions[i].text.clone()),
                    ),
            );
        }
        if !team.notes.is_empty() {
            page = page.child(div().font_semibold().child(tr!("v3-team-saved")));
        }
        for note in &team.notes {
            let id = note.id.clone();
            let confirm = draft.removing.as_ref() == Some(&id);
            page = page.child(
                card()
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(div().font_semibold().child(note.workspace.clone()))
                            .child(
                                hint(if note.skill {
                                    tr!("v3-team-skill")
                                } else {
                                    tr!("v3-team-note")
                                })
                                .text_color(rgb(GREEN)),
                            )
                            .child(div().flex_1())
                            .when(confirm, |row| {
                                row.child(control(
                                    "team-note-keep",
                                    tr!("v3-dismiss"),
                                    cx,
                                    |s, _, _| s.office.team.memory.removing = None,
                                ))
                            })
                            .child(
                                control(
                                    format!("team-forget-{id}"),
                                    if confirm {
                                        tr!("v3-team-forget")
                                    } else {
                                        tr!("v3-remove")
                                    },
                                    cx,
                                    move |s, w, cx| {
                                        if confirm {
                                            s.office.team.memory.removing = None;
                                            s.office_request(
                                                Action::Forget { id: id.clone() },
                                                w,
                                                cx,
                                            );
                                        } else {
                                            s.office.team.memory.removing = Some(id.clone());
                                        }
                                    },
                                )
                                .disabled(self.office.busy),
                            ),
                    )
                    .child(div().whitespace_normal().child(note.text.clone())),
            );
        }
        page
    }
}
