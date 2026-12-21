//! Initial apps keep their native editors and per-manuscript notes. Only
//! the destination of an explicitly reviewed Issue or Draft PR changes.
use super::*;
use crate::{
    forge::StarterPlan,
    starter::{self, State, UPSTREAM},
};

impl Desk {
    pub(super) fn open_github(&mut self, w: &mut Window, cx: &mut Cx) {
        self.apps_open = false;
        if self.layout.invite {
            self.layout.invite = false;
            self.save_layout()
        }
        self.settings = true;
        self.models = None;
        self.style_open = false;
        self.github.open = true;
        w.blur(cx);
        if self.github.busy() {
            return;
        }
        self.inspect_github(cx);
    }

    fn inspect_github(&mut self, cx: &mut Cx) {
        self.github.state = State::Checking;
        // Read the current gh identity only after opening this panel. Neither
        // startup nor the other settings tabs should contact GitHub.
        cx.spawn(async move |desk, cx| {
            let plan = smol::unblock(StarterPlan::inspect).await;
            let _ = desk.update(cx, |s, cx| {
                s.github.state = match plan {
                    Ok(plan) => State::Review(plan),
                    Err(e) => State::Error(format!("{e:#}")),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn sign_in(&mut self, cx: &mut Cx) {
        if self.github.busy() {
            return;
        }
        let login = starter::Login::default();
        let cancelled = login.cancelled.clone();
        let stop = cancelled.clone();
        self.github.state = State::SigningIn(login);
        let (tx, rx) = smol::channel::bounded(1);
        cx.spawn(async move |desk, cx| {
            let task = smol::spawn(smol::unblock(move || {
                starter::sign_in(crate::forge::cli_path(), stop, tx)
            }));
            if let Ok(code) = rx.recv().await {
                let _ = desk.update(cx, |s, cx| {
                    if let State::SigningIn(login) = &mut s.github.state {
                        if std::sync::Arc::ptr_eq(&login.cancelled, &cancelled) {
                            login.code = Some(code);
                            cx.notify();
                        }
                    }
                });
            }
            let result = task.await;
            let _ = desk.update(cx, |s, cx| {
                if !cancelled.load(std::sync::atomic::Ordering::Acquire) {
                    match result {
                        Ok(()) => s.inspect_github(cx),
                        Err(e) => s.github.state = State::Error(format!("{e:#}")),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn link_starters(&mut self, detach: bool, cx: &mut Cx) {
        if self.github.busy() || (!detach && !matches!(self.github.state, State::Review(_))) {
            return;
        }
        let state = std::mem::replace(&mut self.github.state, State::Saving);
        let profile = self.config.profile.clone();
        cx.spawn(async move |desk, cx| {
            let result = smol::unblock(move || -> Result<_> {
                let origins = match state {
                    State::Review(plan) if !detach => {
                        let skills = plan.skills()?;
                        let origins = plan.confirm()?;
                        if !skills.is_empty() {
                            app_skills::save_published(&profile, &origins[0].commit, &skills)?;
                        }
                        origins
                    }
                    _ => vec![],
                };
                starter::save(&profile, &origins)?;
                Ok(origins)
            })
            .await;
            let _ = desk.update(cx, |s, cx| {
                match result {
                    Ok(origins) => {
                        starter::apply(&mut s.apps, origins);
                        s.github.state = State::Idle;
                    }
                    Err(e) => s.github.state = State::Error(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn github_panel(&self, cx: &Cx) -> AnyElement {
        let linked = self.apps[0].origin.as_ref();
        let mut panel = v_flex()
            .id("starter-apps-panel")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_3()
            .child(
                div()
                    .text_size(px(19.))
                    .font_semibold()
                    .child(tr!("v3-starters")),
            )
            .child(tr!("v3-link-info"))
            .child(label(tr!("v3-upstream", upstream = UPSTREAM)));
        if let Some(origin) = linked {
            let destination = origin.fork.as_ref().map_or(&origin.slug, |f| &f.slug);
            panel = panel.child(
                v_flex()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(SOFT))
                    .gap_1()
                    .child(
                        div()
                            .text_color(rgb(GREEN))
                            .font_semibold()
                            .child(tr!("v3-linked", destination = destination)),
                    )
                    .child(label(tr!("v3-feedback-info"))),
            );
        }
        match &self.github.state {
            State::Checking => panel = panel.child(label(tr!("v3-checking-starters"))),
            State::Saving => panel = panel.child(label(tr!("v3-linking"))),
            State::Review(plan) => {
                let (action, detail) = if plan.owner() {
                    (tr!("v3-link-upstream"), tr!("v3-owner"))
                } else if plan.existing() {
                    (tr!("v3-link-existing"), tr!("v3-use-fork"))
                } else {
                    (tr!("v3-link-fork"), tr!("v3-fork-warning"))
                };
                let action = if linked.is_some_and(|origin| {
                    plan.owner() && origin.fork.is_none()
                        || plan.existing()
                            && origin
                                .fork
                                .as_ref()
                                .is_some_and(|f| f.slug == plan.destination())
                }) {
                    tr!("v3-refresh-link")
                } else {
                    action
                };
                panel = panel.child(
                    v_flex()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(LINE))
                        .p_4()
                        .gap_2()
                        .child(label(tr!("v3-signed-in", account = plan.login())))
                        .child(div().font_semibold().child(plan.destination().to_owned()))
                        .child(detail)
                        .child(label(tr!("v3-send-info")))
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .child(btn("link-starters", action, true, cx, |s, _, cx| {
                                    s.link_starters(false, cx)
                                }))
                                .child(btn(
                                    "skip-starters",
                                    if linked.is_some() {
                                        tr!("v3-keep-link")
                                    } else {
                                        tr!("v3-skip-link")
                                    },
                                    false,
                                    cx,
                                    |s, _, _| {
                                        s.github.state = State::Idle;
                                        s.settings = false;
                                    },
                                )),
                        ),
                );
            }
            State::SigningIn(login) => {
                panel = panel.child(tr!("v3-login-wait"));
                if let Some(code) = &login.code {
                    let copy = code.clone();
                    panel = panel.child(
                        v_flex()
                            .gap_2()
                            .p_3()
                            .rounded_md()
                            .bg(rgb(SOFT))
                            .child(div().text_size(px(24.)).font_semibold().child(code.clone()))
                            .child(label(tr!("v3-login-hint")))
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(btn(
                                        "copy-login-code",
                                        tr!("v3-copy-code"),
                                        false,
                                        cx,
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(
                                                gpui_kit::ClipboardItem::new_string(copy.clone()),
                                            )
                                        },
                                    ))
                                    .child(btn(
                                        "open-login",
                                        tr!("v3-login-browser"),
                                        true,
                                        cx,
                                        |_, _, cx| {
                                            cx.open_url("https://github.com/login/device");
                                        },
                                    )),
                            ),
                    );
                }
                panel = panel.child(btn(
                    "cancel-login",
                    tr!("v3-cancel"),
                    false,
                    cx,
                    |s, _, _| s.github.state = State::Idle,
                ));
            }
            State::Error(reason) => {
                panel = panel
                    .child(div().text_color(rgb(0x9a462a)).child(reason.clone()))
                    .child(tr!("v3-github-info"))
                    .child(btn(
                        "get-gh",
                        tr!("v3-install-gh"),
                        false,
                        cx,
                        |_, _, cx| cx.open_url("https://cli.github.com/"),
                    ));
            }
            State::Idle if linked.is_none() => panel = panel.child(tr!("v3-local-only")),
            State::Idle => {}
        }
        if !self.github.busy() {
            let actions = h_flex()
                .flex_wrap()
                .gap_2()
                .when(!matches!(self.github.state, State::Review(_)), |a| {
                    a.child(btn("sign-in", tr!("v3-login"), true, cx, |s, _, cx| {
                        s.sign_in(cx)
                    }))
                })
                .child(btn(
                    "check-starters",
                    tr!("v3-check-account"),
                    false,
                    cx,
                    |s, w, cx| s.open_github(w, cx),
                ))
                .when(linked.is_some(), |a| {
                    a.child(btn(
                        "unlink-starters",
                        tr!("v3-unlink"),
                        false,
                        cx,
                        |s, _, cx| s.link_starters(true, cx),
                    ))
                });
            panel = panel.child(actions);
            if linked.is_some() {
                panel = panel.child(label(tr!("v3-unlink-info")));
            }
        }
        panel
            .child(btn(
                "report-core",
                tr!("v3-core-issue"),
                false,
                cx,
                |s, w, cx| {
                    s.settings = false;
                    s.github.open = false;
                    s.open_submission(None, None, w, cx);
                },
            ))
            .into_any_element()
    }
}
