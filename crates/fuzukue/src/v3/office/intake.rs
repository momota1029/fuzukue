use super::*;

pub(super) struct Draft {
    route: Route,
    job: Reservation,
    included: bool,
    // Temporary reservation choices. Never persist these as chat defaults.
    autonomous: bool,
    cooperate: bool,
}

impl Draft {
    fn agents(&self) -> Option<AgentRun> {
        if !self.autonomous || self.route.read_only {
            return self.job.agents.clone();
        }
        let mut run = self.job.agents.clone().unwrap_or_default();
        run.autonomous = true;
        run.cooperate = self.cooperate;
        run.workers = run.workers.max(1);
        Some(run)
    }

    fn reservation(&self) -> Reservation {
        let mut job = Reservation {
            agents: self.agents(),
            ..self.job.clone()
        };
        // Resolve after applying the per-reservation Git choice. Switching
        // back to text chat must never send a command grant or its folders.
        if job
            .agents
            .as_ref()
            .is_some_and(|run| run.workers == 0 && run.dedicated())
            && job.permission.automatic()
        {
            job.permission = PermissionMode::Confirm;
            job.workspaces.clear();
        }
        job
    }

    fn git(&self) -> bool {
        self.autonomous || self.job.agents.as_ref().is_some_and(|a| a.workers > 0)
    }
}

fn for_route(agents: Option<&AgentRun>, read_only: bool) -> Option<AgentRun> {
    let mut run = agents?.clone();
    run.autonomous = false;
    run.cooperate = false;
    if read_only {
        run.workers = 0;
        run.tools.clear();
        run.candidates.clear();
        run.reviewer.clear();
        run.verify = false;
        run.economy = false;
    }
    Some(run)
}

fn valid(job: &Reservation) -> bool {
    let commands = job.permission.commands();
    commands != job.workspaces.is_empty()
        && job.agents.as_ref().is_none_or(|run| {
            if run.workers > 0 {
                commands && job.workspaces.len() == 1
            } else {
                !commands || !run.dedicated()
            }
        })
}

fn roles(run: Option<&AgentRun>) -> String {
    let Some(run) = run else {
        return format!("Codex · {}", tr!("v3-agent-auto"));
    };
    let mut names = vec![];
    if !run.front.is_empty() {
        names.push(format!("{}  {}", tr!("v3-agent-front"), run.front));
    }
    names.push(format!(
        "{}  {}",
        tr!("v3-agent-processor"),
        if run.model.is_empty() {
            format!("Codex · {}", tr!("v3-agent-auto"))
        } else {
            run.model.clone()
        }
    ));
    if run.workers > 0 {
        names.push(format!("Git ×{}", run.workers));
        names.extend(run.candidates.clone());
        if !run.reviewer.is_empty() {
            names.push(format!("{}  {}", tr!("v3-agent-reviewer"), run.reviewer));
        }
        if run.verify {
            names.push(tr!("v3-agent-verify-on").into());
        }
        if run.economy {
            names.push(tr!("v3-agent-economy").into());
        }
    }
    names.join("  ·  ")
}

impl Desk {
    fn workspaces_for(&self, file: &str) -> Vec<String> {
        self.threads
            .iter()
            .find(|t| t.key == file)
            .and_then(|t| t.development.clone())
            .unwrap_or_default()
    }

    fn office_agents(&self, route: &Route) -> Option<AgentRun> {
        if self.tabs.agents {
            for_route(self.tabs.agent_choice(&route.file), route.read_only)
        } else {
            None
        }
    }

    fn make_draft(&self, route: Route) -> Draft {
        let mut permission = self.office_permission(&route.file);
        let roots = self.workspaces_for(&route.file);
        if route.read_only || (permission.commands() && roots.is_empty()) {
            permission = PermissionMode::Plan;
        }
        let job = Reservation {
            id: format!("{:032x}", rand::random::<u128>()),
            file: route.file.clone(),
            message: route.message.clone(),
            held: route.held,
            permission,
            workspaces: if permission.commands() { roots } else { vec![] },
            agents: self.office_agents(&route),
            after: vec![],
        };
        Draft {
            included: route.answer.is_empty(),
            autonomous: false,
            cooperate: false,
            route,
            job,
        }
    }

    pub(super) fn office_planned(&mut self, routes: Vec<Route>, cx: &mut Cx) {
        if routes.is_empty() {
            self.office.error = tr!("v3-office-no-routes").into();
        }
        self.office.routes = routes
            .into_iter()
            .map(|route| self.make_draft(route))
            .collect();
        self.office.planned = self
            .office
            .draft
            .as_ref()
            .map_or_else(String::new, |d| d.read(cx).value().to_string());
    }

    fn plan_goal(&mut self, cx: &mut Cx) {
        let Some(editor) = self.office.draft.as_ref() else {
            return;
        };
        let message = editor.read(cx).value().to_string();
        if message.trim().is_empty() {
            return;
        }
        if !self.reload_agent_choices() {
            self.office.error = tr!("v3-agent-unreadable").into();
            return;
        }
        // A pinned intake is an independent topic. The chat behind it must
        // never supply an implicit workspace, model override or permission.
        let target = self.threads.iter().find(|t| {
            !self.office.in_rail() && t.key == self.file && !t.archived && t.app().is_empty()
        });
        let route = Route {
            title: target.map_or_else(|| compact(&message, 24), |t| t.title.clone()),
            file: target.map_or_else(String::new, |t| t.key.clone()),
            message,
            ..Default::default()
        };
        self.office_planned(vec![route], cx);
        self.office.routes[0].autonomous = true;
    }

    fn plan_routes(&mut self, assistant: bool, w: &mut Window, cx: &mut Cx) {
        let Some(editor) = self.office.draft.as_ref() else {
            return;
        };
        let message = editor.read(cx).value().to_string();
        let shown = self.tabs.agent_default.clone();
        if !self.reload_agent_choices() {
            self.office.error = tr!("v3-agent-unreadable").into();
            return;
        }
        let agents = if assistant {
            if shown != self.tabs.agent_default || shown.as_ref().is_none_or(|a| a.front.is_empty())
            {
                self.office.error = tr!("v3-agent-changed").into();
                return;
            }
            shown
        } else {
            None
        };
        self.office_request(Action::Plan { message, agents }, w, cx);
    }

    fn enqueue_routes(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.reload_agent_choices() {
            self.office.error = tr!("v3-agent-unreadable").into();
            return;
        }
        let Some(input) = &self.office.draft else {
            return;
        };
        if input.read(cx).value().as_str() != self.office.planned {
            return;
        }
        let mut jobs = vec![];
        for draft in &self.office.routes {
            if !draft.included || !draft.route.answer.is_empty() {
                continue;
            }
            let job = draft.reservation();
            if draft.autonomous && !self.can_reserve_team() {
                self.office.error = tr!("v3-office-replan").into();
                return;
            }
            if draft.job.agents != self.office_agents(&draft.route) {
                self.office.error = tr!("v3-office-replan").into();
                return;
            }
            if let Some(reason) = self
                .reservation_modes(&job, draft.route.read_only)
                .restriction(job.permission)
            {
                self.office.error = reason.into();
                return;
            }
            if !valid(&job) {
                self.office.error = tr!("v3-office-grant").into();
                return;
            }
            jobs.push(job);
        }
        if !jobs.is_empty() {
            self.office_request(Action::Enqueue { jobs }, w, cx);
        }
    }

    fn reservation_modes(&self, job: &Reservation, question: bool) -> permissions::Modes {
        permissions::Modes::office(
            self.tabs.chat_permissions,
            self.tabs.dialogue_commands,
            job.agents.as_ref(),
            question,
        )
    }

    fn choose_reservation_mode(&mut self, index: usize, mode: PermissionMode, cx: &mut Cx) {
        let Some(row) = self.office.routes.get(index) else {
            return;
        };
        if self.office.busy
            || self
                .reservation_modes(&row.reservation(), row.route.read_only)
                .restriction(mode)
                .is_some()
        {
            return;
        }
        let roots = self.workspaces_for(&row.job.file);
        let draft = &mut self.office.routes[index];
        let job = &mut draft.job;
        if mode.commands() != job.permission.commands() {
            job.workspaces = if mode.commands() { roots } else { vec![] };
            draft.cooperate = false;
        }
        job.permission = mode;
        cx.notify();
    }

    fn choose_office_workspace(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let picker = file_dialog::development(&self.servers, w, cx);
        let id = self.office.routes[index].job.id.clone();
        cx.spawn(async move |desk, cx| {
            if let Ok(file_dialog::Choice::Server { path, .. }) = picker.await {
                let _ = desk.update(cx, |s, cx| {
                    if let Some(row) = s.office.routes.get_mut(index) {
                        if !s.office.busy
                            && row.job.id == id
                            && row.job.file.is_empty()
                            && row.job.permission.commands()
                        {
                            row.job.workspaces = vec![path];
                            row.cooperate = false;
                            cx.notify();
                        }
                    }
                });
            }
        })
        .detach();
    }

    fn route_card(&self, index: usize, row: &Draft, cx: &Cx) -> Div {
        let job = &row.reservation();
        let heading = format!("{}  ·  {}", index + 1, row.route.message);
        if !row.route.answer.is_empty() {
            return card()
                .child(div().font_semibold().whitespace_normal().child(heading))
                .child(hint(tr!("v3-office-answered")).text_color(rgb(GREEN)))
                .child(div().whitespace_normal().child(row.route.answer.clone()));
        }
        let content = card().child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .font_semibold()
                        .whitespace_normal()
                        .child(heading),
                )
                .child(
                    control(
                        format!("office-include-{index}"),
                        if row.included {
                            tr!("v3-remove")
                        } else {
                            tr!("v3-office-include")
                        },
                        cx,
                        move |s, _, _| {
                            let row = &mut s.office.routes[index];
                            row.included = !row.included;
                            if !row.included {
                                let id = row.job.id.clone();
                                for other in &mut s.office.routes {
                                    other.job.after.retain(|v| v != &id);
                                }
                            }
                        },
                    )
                    .ghost()
                    .disabled(self.office.busy),
                ),
        );
        if !row.included {
            return content;
        }
        let mut choices = self.office_targets(&job.file);
        choices.insert(
            0,
            (
                String::new(),
                tr!("v3-new-chat").into(),
                job.file.is_empty(),
            ),
        );
        let title = if job.file.is_empty() {
            format!("{} · {}", tr!("v3-new-chat"), row.route.title)
        } else {
            row.route.title.clone()
        };
        let mut actions = h_flex()
            .gap_2()
            .flex_wrap()
            .child(hint(tr!("v3-office-to")))
            .child(select(
                format!("office-to-{index}"),
                title,
                choices,
                cx,
                move |s, key, _, _| {
                    let mut route = s.office.routes[index].route.clone();
                    route.file = key.to_owned();
                    route.title = s
                        .threads
                        .iter()
                        .find(|t| t.key == key)
                        .map_or_else(|| compact(&route.message, 24), |t| t.title.clone());
                    let mut draft = s.make_draft(route);
                    draft.autonomous = s.office.routes[index].autonomous;
                    // Never carry a sharing grant to another workspace or dialogue.
                    let old = &s.office.routes[index].job;
                    draft.job.id.clone_from(&old.id);
                    draft.job.after.clone_from(&old.after);
                    draft.job.held = old.held;
                    s.office.routes[index] = draft;
                },
            ));
        let modes = self.reservation_modes(job, row.route.read_only);
        let current = job.permission;
        let reason = modes.restriction(current);
        let (label, detail) = permissions::labels(current);
        let owner = cx.weak_entity();
        actions = actions.child(
            Button::new(format!("office-permission-{index}"))
                .label(format!("{label}  ▾"))
                .tooltip(reason.unwrap_or(detail))
                .disabled(self.office.busy)
                .dropdown_menu(move |menu, _, _| {
                    modes.items(menu, Some(current), &owner, move |s, mode, cx| {
                        s.choose_reservation_mode(index, mode, cx);
                    })
                }),
        );
        if reason.is_none() && job.permission.commands() && job.file.is_empty() {
            actions = actions.child(
                control(
                    format!("office-folder-{index}"),
                    tr!("v3-dev-add"),
                    cx,
                    move |s, w, cx| s.choose_office_workspace(index, w, cx),
                )
                .disabled(self.office.busy),
            );
        }
        actions = actions.child(
            control(
                format!("office-held-{index}"),
                if job.held {
                    tr!("v3-office-held")
                } else {
                    tr!("v3-office-hold")
                },
                cx,
                move |s, _, _| {
                    let flag = &mut s.office.routes[index].job.held;
                    *flag = !*flag;
                },
            )
            .when(job.held, |b| b.primary())
            .disabled(self.office.busy),
        );
        if self.can_reserve_team() && !row.route.read_only {
            actions = actions.child(
                control(
                    format!("office-autonomous-{index}"),
                    tr!("v3-team-autonomous"),
                    cx,
                    move |s, _, _| {
                        let row = &mut s.office.routes[index];
                        row.autonomous = !row.autonomous;
                        row.cooperate = false;
                    },
                )
                .when(row.autonomous, |b| b.primary())
                .tooltip(tr!("v3-team-goal-help"))
                .disabled(self.office.busy),
            );
        }
        let mut before = jobs::dependencies(&self.office.board.jobs, &job.id, &job.after);
        for (n, other) in self
            .office
            .routes
            .iter()
            .take(index)
            .enumerate()
            .filter(|(_, d)| d.included)
        {
            before.push((
                other.job.id.clone(),
                format!("{} · {}", n + 1, compact(&other.job.message, 35)),
                job.after.contains(&other.job.id),
            ));
        }
        let titles = before
            .iter()
            .filter(|(_, _, checked)| *checked)
            .map(|(_, t, _)| t.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        if !before.is_empty() {
            actions = actions.child(select(
                format!("office-prior-{index}"),
                format!("{} · {}", tr!("v3-office-after"), job.after.len()),
                before,
                cx,
                move |s, id, _, _| {
                    jobs::toggle(&mut s.office.routes[index].job.after, id);
                },
            ));
        }
        content
            .child(actions)
            .child(hint(roles(job.agents.as_ref())))
            .when(row.autonomous, |d| {
                d.child(
                    v_flex()
                        .p_2()
                        .gap_1()
                        .rounded_md()
                        .bg(rgb(0xedf6f2))
                        .child(hint(tr!("v3-team-goal-help")).text_color(rgb(GREEN)))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    control(
                                        format!("office-cooperate-{index}"),
                                        if row.cooperate {
                                            tr!("v3-team-consult-on")
                                        } else {
                                            tr!("v3-team-consult-off")
                                        },
                                        cx,
                                        move |s, _, _| {
                                            let share = &mut s.office.routes[index].cooperate;
                                            *share = !*share;
                                        },
                                    )
                                    .when(row.cooperate, |b| b.primary())
                                    .disabled(self.office.busy || job.workspaces.len() != 1),
                                )
                                .child(hint(tr!("v3-team-consult-help")).flex_1().min_w_0()),
                        ),
                )
            })
            .when(job.agents.as_ref().is_some_and(|a| a.workers > 0), |d| {
                let paths = fuzukue_v3::office::areas(&job.message);
                let overlap = self
                    .office
                    .routes
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| {
                        r.included && r.job.id != job.id && r.job.permission.commands()
                    })
                    .filter(|(_, other)| {
                        let area = if other.git() {
                            fuzukue_v3::office::areas(&other.job.message)
                        } else {
                            vec![]
                        };
                        progress::overlaps(&job.workspaces, &paths, &other.job.workspaces, &area)
                    })
                    .map(|(i, _)| format!("#{}", i + 1));
                d.child(self.office_scope(&job.workspaces, &paths, "", overlap))
            })
            .when(!job.workspaces.is_empty(), |d| {
                d.child(hint(format!(
                    "{}  {}",
                    tr!("v3-dev-continue"),
                    job.workspaces.join(", ")
                )))
            })
            .when(!titles.is_empty(), |d| {
                d.child(hint(format!("{}  {titles}", tr!("v3-office-after"))))
            })
            .when_some(reason, |d, message| {
                d.child(hint(message).text_color(rgb(WARN)))
            })
            .when(reason.is_none() && !valid(job), |d| {
                let unbound =
                    row.git() && !job.file.is_empty() && self.workspaces_for(&job.file).len() != 1;
                d.child(
                    hint(if unbound {
                        tr!("v3-team-unbound")
                    } else {
                        tr!("v3-office-grant")
                    })
                    .text_color(rgb(WARN)),
                )
            })
    }

    pub(super) fn can_reserve_team(&self) -> bool {
        self.tabs.agents && self.tabs.dialogue_commands && self.tabs.chat_permissions == Some(true)
    }

    pub(super) fn intake_page(&self, cx: &Cx) -> Div {
        let Some(input) = &self.office.draft else {
            return v_flex();
        };
        let text = input.read(cx).value();
        let disabled = self.office.busy || text.trim().is_empty();
        let front = self
            .tabs
            .agent_default
            .as_ref()
            .filter(|r| !r.front.is_empty());
        let mut actions = h_flex().gap_2().flex_wrap().child(
            control("office-local", tr!("v3-office-local"), cx, |s, w, cx| {
                s.plan_routes(false, w, cx)
            })
            .primary()
            .disabled(disabled),
        );
        if self.can_reserve_team() {
            actions = actions.child(
                control("office-goal", tr!("v3-team-one-goal"), cx, |s, _, cx| {
                    s.plan_goal(cx)
                })
                .tooltip(tr!("v3-team-goal-help"))
                .disabled(disabled),
            );
        }
        if self.tabs.agents {
            if let Some(agent) = front {
                actions = actions.child(
                    control(
                        "office-ai",
                        format!("{} · {}", tr!("v3-office-ai"), compact(&agent.front, 26)),
                        cx,
                        |s, w, cx| s.plan_routes(true, w, cx),
                    )
                    .disabled(disabled),
                );
            }
            actions = actions.child(
                control(
                    "office-common",
                    tr!("v3-agent-default-local"),
                    cx,
                    |s, w, cx| s.edit_agents(true, w, cx),
                )
                .disabled(self.office.busy),
            );
        }
        let mut page = v_flex().child(
            card()
                .child(
                    h_flex()
                        .gap_2()
                        .justify_between()
                        .child(div().font_semibold().text_lg().child(tr!("v3-office")))
                        .child(
                            control("office-clear", tr!("v3-office-clear"), cx, |s, w, cx| {
                                if let Some(editor) = &s.office.draft {
                                    editor.update(cx, |e, cx| e.set_value("", w, cx));
                                }
                                s.office.routes.clear();
                                s.office.planned.clear();
                                s.office.error.clear();
                            })
                            .ghost()
                            .disabled(self.office.busy || text.is_empty()),
                        ),
                )
                .child(hint(if self.office.in_rail() {
                    tr!("v3-office-rail-help")
                } else {
                    tr!("v3-office-help")
                }))
                .child(
                    div().id("office-input").h(px(115.)).flex_none().child(
                        Textarea::new(input)
                            .aria_label(tr!("v3-office-intake"))
                            .disabled(self.office.busy)
                            .h_full(),
                    ),
                )
                .child(actions)
                .when(front.is_some(), |d| d.child(hint(tr!("v3-office-share")))),
        );
        if self.office.routes.is_empty() {
            return page;
        }
        if text.as_str() != self.office.planned {
            return page.child(hint(tr!("v3-office-replan")).text_color(rgb(WARN)));
        }
        let mut count = 0;
        let mut can_enqueue = true;
        for (i, route) in self.office.routes.iter().enumerate() {
            if route.included {
                count += 1;
                let job = route.reservation();
                can_enqueue &= valid(&job)
                    && self
                        .reservation_modes(&job, route.route.read_only)
                        .restriction(job.permission)
                        .is_none();
            }
            page = page.child(self.route_card(i, route, cx));
        }
        if count > 0 {
            page = page.child(
                card().child(hint(tr!("v3-office-confirm"))).child(
                    h_flex().justify_end().child(
                        control(
                            "office-enqueue",
                            tr!("v3-office-enqueue", count = count),
                            cx,
                            |s, w, cx| s.enqueue_routes(w, cx),
                        )
                        .primary()
                        .disabled(self.office.busy || !can_enqueue),
                    ),
                ),
            );
        }
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_routes_drop_git_grants_without_changing_saved_roles() {
        let team = AgentRun {
            front: "claude:sonnet".into(),
            model: "codex-worker".into(),
            candidates: vec!["claude:haiku".into()],
            workers: 3,
            reviewer: "openrouter:org/reviewer".into(),
            verify: true,
            economy: true,
            ..Default::default()
        };
        let question = for_route(Some(&team), true).unwrap();
        assert_eq!(question.front, team.front);
        assert_eq!(question.model, team.model);
        assert_eq!(question.workers, 0);
        assert!(question.candidates.is_empty() && question.reviewer.is_empty());
        assert!(!question.verify && !question.economy);
        assert!(question.validate().is_ok());
        assert_eq!(for_route(Some(&team), false).as_ref(), Some(&team));
        assert!(for_route(None, true).is_none());
    }

    #[test]
    fn autonomous_work_and_sharing_are_reservation_only() {
        let mut draft = Draft {
            job: Reservation::default(),
            route: Route::default(),
            included: true,
            autonomous: true,
            cooperate: false,
        };
        let run = draft.reservation().agents.unwrap();
        assert_eq!(run.workers, 1);
        assert!(run.autonomous && !run.cooperate);
        draft.cooperate = true;
        assert!(draft.reservation().agents.unwrap().cooperate);
        assert!(draft.job.agents.is_none());
        draft.route.read_only = true;
        assert!(draft.reservation().agents.is_none());
        assert!(for_route(Some(&run), true).is_some_and(|a| !a.autonomous && !a.cooperate));
    }

    #[test]
    fn text_only_reservations_cannot_inherit_command_authority_from_a_git_goal() {
        let mut draft = Draft {
            job: Reservation {
                agents: Some(AgentRun {
                    front: "claude:sonnet".into(),
                    ..Default::default()
                }),
                permission: PermissionMode::Auto,
                workspaces: vec!["app".into()],
                ..Default::default()
            },
            route: Route::default(),
            included: true,
            autonomous: false,
            cooperate: false,
        };
        let text = draft.reservation();
        assert_eq!(text.permission, PermissionMode::Confirm);
        assert!(text.workspaces.is_empty());
        draft.autonomous = true;
        let git = draft.reservation();
        assert_eq!(git.permission, PermissionMode::Auto);
        assert_eq!(git.workspaces, ["app"]);
        assert!(valid(&git));
        draft.autonomous = false;
        assert!(draft.reservation().workspaces.is_empty());
    }

    #[test]
    fn jobs_need_only_the_grants_their_mode_supports() {
        let mut job = Reservation {
            agents: Some(AgentRun {
                workers: 1,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(!valid(&job));
        job.permission = PermissionMode::Auto;
        assert!(!valid(&job));
        job.workspaces.push("app".into());
        assert!(valid(&job));
        job.workspaces.push("docs".into());
        assert!(!valid(&job));
        job.agents = None;
        assert!(valid(&job));
        job.agents = Some(AgentRun {
            model: "claude:haiku".into(),
            ..Default::default()
        });
        assert!(!valid(&job));
        job.permission = PermissionMode::Plan;
        assert!(!valid(&job));
        job.workspaces.clear();
        assert!(valid(&job));
    }
}
