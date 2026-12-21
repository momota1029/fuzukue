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
            panel = panel.child(line()).child(label("Codex"));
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
        let Some(mut workspaces) = previous.clone() else {
            return;
        };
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
