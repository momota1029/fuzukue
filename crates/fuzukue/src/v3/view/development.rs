use super::*;

pub(crate) struct Changes {
    workspace: String,
    patch: Input,
}

impl Desk {
    pub(super) fn dev_panel(&self, cx: &Cx) -> AnyElement {
        let mut panel = v_flex()
            .id("development-repos")
            .p_3()
            .gap_3()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .font_semibold()
                    .child(self.servers.name(self.servers.current).to_owned()),
            )
            .child(label(tr!("v3-dev-scope")).whitespace_normal())
            .child(btn("dev-add", tr!("v3-dev-add"), true, cx, |s, w, cx| {
                s.choose_repo(w, cx)
            }));

        if roots::key(&self.config.endpoint).is_some() && self.tabs.dialogue_commands {
            let selected = &self.local_apps_dir;
            let full = self.chat_permission() == Some(fuzukue_v3::PermissionMode::AllowAll);
            let mut local = v_flex()
                .gap_2()
                .min_w_0()
                .child(div().font_semibold().child("fuzukue-apps"))
                .child(label(tr!("v3-apps-scope")).whitespace_normal());
            if let Some(root) = selected {
                local = local.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(GREEN))
                        .whitespace_normal()
                        .child(root.to_string_lossy().into_owned()),
                );
                if full {
                    local = local
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_1()
                                .child(btn(
                                    "local-diff",
                                    tr!("v3-apps-diff"),
                                    false,
                                    cx,
                                    |s, w, cx| s.local_prompt(false, w, cx),
                                ))
                                .child(btn("local-pr", tr!("v3-apps-pr"), true, cx, |s, w, cx| {
                                    s.local_prompt(true, w, cx)
                                })),
                        )
                        .child(label(tr!("v3-apps-send")).whitespace_normal());
                } else if let Some(reason) = self
                    .chat_modes()
                    .restriction(fuzukue_v3::PermissionMode::AllowAll)
                {
                    local = local.child(label(reason).whitespace_normal());
                } else {
                    local = local
                        .child(label(tr!("v3-apps-access")).whitespace_normal())
                        .child(btn(
                            "local-full",
                            tr!("v3-apps-full"),
                            false,
                            cx,
                            |s, _, cx| {
                                s.choose_permission(fuzukue_v3::PermissionMode::AllowAll, cx)
                            },
                        ));
                }
                local = local.child(btn(
                    "local-off",
                    tr!("v3-apps-off"),
                    false,
                    cx,
                    |s, w, cx| s.set_apps(None, false, w, cx),
                ));
            } else {
                let title = if local_apps::scratch(&self.config.profile).is_dir() {
                    tr!("v3-apps-resume")
                } else {
                    tr!("v3-apps-create")
                };
                local = local.child(btn("local-new", title, true, cx, |s, w, cx| {
                    s.set_apps(None, true, w, cx)
                }));
                if let Some(home) = dirs::home_dir()
                    .map(|home| home.join("fuzukue-apps"))
                    .filter(|p| p.is_dir())
                {
                    local = local.child(btn(
                        "local-home",
                        tr!("v3-apps-home"),
                        false,
                        cx,
                        move |s, w, cx| s.set_apps(Some(home.clone()), false, w, cx),
                    ));
                }
            }
            local = local.child(btn(
                "local-select",
                tr!("v3-apps-choose"),
                false,
                cx,
                |s, w, cx| s.pick_apps(w, cx),
            ));
            panel = panel.child(line()).child(local);
        }
        for (i, repo) in self.development().into_iter().flatten().enumerate() {
            let key = repo.clone();
            let remove = repo.clone();
            panel = panel
                .child(line())
                .child(
                    div()
                        .whitespace_normal()
                        .font_semibold()
                        .child(repo.clone()),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(btn(
                            &format!("dev-review-{i}"),
                            tr!("v3-dev-review"),
                            true,
                            cx,
                            move |s, w, cx| s.dev_diff(key.clone(), w, cx),
                        ))
                        .child(btn(
                            &format!("dev-remove-{i}"),
                            tr!("v3-dev-remove"),
                            false,
                            cx,
                            move |s, _, cx| s.change_repo(remove.clone(), false, cx),
                        )),
                );
        }
        if let Some(t) = self.chat.last().filter(|t| !t.tasks.is_empty()) {
            panel = panel.child(line()).child(label(if agents::has_front(t) {
                tr!("v3-agent-processor")
            } else {
                agents::provider(agents::turn_model(t))
            }));
            if t.phase.active() && !t.reply.is_empty() {
                panel = panel.child(div().flex_none().whitespace_normal().child(t.reply.clone()));
            }
            for (i, task) in conversation::visible_tasks(t).rev().take(5) {
                panel = panel.child(
                    conversation::task(format!("dev-{}-{i}", t.id), task, t.phase).flex_none(),
                );
            }
        }
        scroll::Panel {
            id: format!("dev-{}", self.room_key()),
            body: panel,
        }
        .into_any_element()
    }

    fn set_apps(&mut self, root: Option<PathBuf>, create: bool, w: &mut Window, cx: &mut Cx) {
        let apply = || -> Result<()> {
            anyhow::ensure!(
                roots::key(&self.config.endpoint).is_some() && self.tabs.dialogue_commands,
                tr!("v3-busy")
            );
            anyhow::ensure!(
                !self.busy()
                    && self.review.is_none()
                    && !self.chat.last().is_some_and(|t| t.phase.active())
                    && self.app_dirty(cx).is_none()
                    && self.app_event.is_none()
                    && !w.has_marked_text(cx),
                tr!("v3-busy")
            );
            let profile = &self.config.profile;
            let root = if create {
                Some(local_apps::prepare(profile, &self.apps)?)
            } else {
                root
            };
            if let Some(dir) = root.as_ref() {
                local_apps::validate(dir)?
            }
            local_apps::remember(profile, root.as_deref())
        };
        self.status = match apply().and_then(|()| self.refresh_local()) {
            Ok(_) => String::new(),
            Err(e) => format!("{e:#}"),
        };
        cx.notify();
    }

    fn pick_apps(&mut self, w: &mut Window, cx: &mut Cx) {
        let picker = file_dialog::app_source(w, cx);
        let room = self.room_key();
        cx.spawn_in(w, async move |owner, cx| {
            if let Ok(file_dialog::Choice::Local(selected)) = picker.await {
                let _ = owner.update_in(cx, |s, w, cx| {
                    if s.room_key() == room {
                        if let Some(root) = selected.path.parent() {
                            s.set_apps(Some(root.to_owned()), false, w, cx)
                        }
                    }
                });
            }
        })
        .detach();
    }

    fn local_prompt(&mut self, publish: bool, w: &mut Window, cx: &mut Cx) {
        if self.command_apps().is_none() {
            self.status = tr!("v3-apps-invalid").into();
        } else if !self.prompt.read(cx).text().to_string().trim().is_empty()
            || w.has_marked_text(cx)
        {
            self.status = tr!("v3-apps-draft").into();
        } else {
            let request = if publish {
                tr!("v3-apps-request-pr")
            } else {
                tr!("v3-apps-request-review")
            };
            self.prompt.update(cx, |editor, cx| {
                editor.set_value(request, w, cx);
                editor.focus(w, cx);
            });
            self.status.clear();
        }
        cx.notify()
    }
    fn choose_repo(&mut self, w: &mut Window, cx: &mut Cx) {
        let picker = file_dialog::development(&self.servers, w, cx);
        let room = self.room_key();
        cx.spawn_in(w, async move |view, cx| {
            if let Ok(file_dialog::Choice::Server { path, .. }) = picker.await {
                let _ = view.update(cx, |s, cx| {
                    if s.room_key() == room {
                        s.change_repo(path, true, cx)
                    }
                });
            }
        })
        .detach()
    }
    fn change_repo(&mut self, key: String, add: bool, cx: &mut Cx) {
        let previous = self.development().cloned();
        let mut workspaces = previous.clone().unwrap_or_default();
        if add {
            if workspaces.contains(&key) {
                return;
            }
            workspaces.push(key)
        } else {
            workspaces.retain(|name| name != &key)
        }
        self.schedule(
            sync::Operation::Develop {
                key: roots::key(&self.config.endpoint).unwrap_or_default(),
                previous,
                workspaces,
            },
            cx,
        )
    }
    fn dev_diff(&mut self, workspace: String, w: &mut Window, cx: &mut Cx) {
        let mut remote = self.config.endpoint.connection();
        let file = self.file.clone();
        let key = roots::key(&self.config.endpoint).unwrap_or_default();
        let req = Request::DevelopmentDiff {
            key,
            file: file.clone(),
            workspace: workspace.clone(),
        };
        cx.spawn_in(w, async move |view, cx| {
            let reply = smol::unblock(move || remote.call(req)).await;
            let _ = view.update_in(cx, |s, w, cx| {
                if file != s.file
                    || !s
                        .development()
                        .is_some_and(|items| items.contains(&workspace))
                {
                    return;
                }
                match reply {
                    Ok(Reply::DevelopmentDiff { text }) => {
                        s.status.clear();
                        s.dev_changes = Some(Changes {
                            workspace,
                            patch: input(
                                w,
                                cx,
                                if text.is_empty() {
                                    tr!("v3-dev-no-diff")
                                } else {
                                    &text
                                },
                            ),
                        });
                    }
                    Err(e) => s.status = format!("{e:#}"),
                    _ => return,
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Changes {
    pub(super) fn render(&self, cx: &Cx) -> AnyElement {
        let key = self.workspace.clone();
        v_flex()
            .size_full()
            .p_3()
            .gap_2()
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_semibold()
                            .child(self.workspace.clone()),
                    )
                    .child(btn(
                        "dev-refresh",
                        tr!("v3-dev-refresh"),
                        true,
                        cx,
                        move |s, w, cx| s.dev_diff(key.clone(), w, cx),
                    ))
                    .child(btn("dev-return", tr!("v3-back"), false, cx, |s, _, _| {
                        s.dev_changes = None
                    })),
            )
            .child(label(tr!("v3-dev-snapshot")).whitespace_normal())
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.patch)
                        .w_full()
                        .h(relative(1.))
                        .readonly(true),
                ),
            )
            .into_any_element()
    }
}
