mod connection;

use anyhow::{Context as _, Result};
use connection::{Completed, Endpoint, Workspace};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{
    h_flex, scroll::ScrollableElement as _, v_flex, Disableable as _, WindowExt as _,
};
use gpui_kit::{div, prelude::*, px, Context, Entity, Window};
use std::future::Future;
use toryo_core::JobId;

pub(super) struct ToryoJobs {
    wsl: bool,
    pipe: Entity<InputState>,
    distro: Entity<InputState>,
    bridge: Entity<InputState>,
    socket: Entity<InputState>,
    workspace_input: Entity<InputState>,
    argv: Entity<InputState>,
    job: Entity<InputState>,
    workspace: Option<Workspace>,
    busy: bool,
    report: String,
}

impl super::Workbench {
    pub(super) fn open_toryo_jobs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let jobs = self
            .toryo_jobs
            .get_or_insert_with(|| cx.new(|cx| ToryoJobs::new(window, cx)));
        let jobs = jobs.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(tr!("toryo-jobs-title"))
                .w(px(620.))
                .child(jobs.clone())
        });
    }
}

impl ToryoJobs {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input =
            |value: String| cx.new(|cx| InputState::new(window, cx).default_value(value));
        let env = |name| std::env::var(name).unwrap_or_default();
        Self {
            wsl: false,
            pipe: input(env("FUZUKUE_TORYO_PIPE")),
            distro: input(env("FUZUKUE_TORYO_WSL_DISTRO")),
            bridge: input(env("FUZUKUE_TORYO_WSL_BRIDGE")),
            socket: input(env("FUZUKUE_TORYO_WSL_SOCKET")),
            workspace_input: input(String::new()),
            argv: input(String::new()),
            job: input(String::new()),
            workspace: None,
            busy: false,
            report: String::new(),
        }
    }

    fn select_host(&mut self, wsl: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.wsl == wsl {
            return;
        }
        self.wsl = wsl;
        self.report.clear();
        self.workspace_input
            .update(cx, |field, cx| field.set_value("", window, cx));
        self.argv
            .update(cx, |field, cx| field.set_value("", window, cx));
        self.job
            .update(cx, |field, cx| field.set_value("", window, cx));
        cx.notify();
    }

    fn endpoint(&self, cx: &Context<Self>) -> Result<Endpoint> {
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        if self.wsl {
            return Endpoint::wsl(
                value(&self.distro),
                value(&self.bridge),
                value(&self.socket),
            );
        }
        let pipe = value(&self.pipe);
        anyhow::ensure!(
            !pipe.is_empty(),
            "Enter the Windows pipe printed by toryo-server"
        );
        Ok(Endpoint::Windows(pipe.into()))
    }

    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.workspace_input.read(cx).value().trim().to_owned();
        let endpoint = self.endpoint(cx).and_then(|endpoint| {
            anyhow::ensure!(
                !input.is_empty(),
                "Enter a Git worktree path or a workspace ID"
            );
            Ok(endpoint)
        });
        self.start(
            window,
            cx,
            async move { endpoint?.prepare(input).await },
            |this, workspace, window, cx| {
                this.workspace_input.update(cx, |input, cx| {
                    input.set_value(workspace.id.0.clone(), window, cx)
                });
                this.workspace = Some(workspace);
            },
        );
    }

    fn approve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        self.start(window, cx, workspace.approve(), |this, approved, _, _| {
            this.workspace = Some(approved);
        });
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.clone() else {
            return;
        };
        let argv = serde_json::from_str::<Vec<String>>(&self.argv.read(cx).value())
            .context("Enter the command as a JSON array of arguments")
            .and_then(|argv| {
                anyhow::ensure!(
                    argv.first().is_some_and(|program| !program.is_empty()),
                    "Enter an executable"
                );
                Ok(argv)
            });
        self.start(
            window,
            cx,
            async move { workspace.submit(argv?).await },
            |this, job, window, cx| {
                this.job
                    .update(cx, |field, cx| field.set_value(job.0, window, cx));
                this.read_result(window, cx);
            },
        );
    }

    fn read_result(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let endpoint = self
            .workspace
            .as_ref()
            .map_or_else(|| self.endpoint(cx), |ws| Ok(ws.endpoint.clone()));
        let job = JobId(self.job.read(cx).value().trim().to_owned());
        self.start(
            window,
            cx,
            async move {
                anyhow::ensure!(!job.0.is_empty(), "Enter a Toryo job ID");
                endpoint?.completed(job).await
            },
            |this, completed, _, _| this.report = describe_result(completed),
        );
    }

    fn start<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        operation: impl Future<Output = Result<T>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.report.clear();
        cx.notify();
        let (send, recv) = futures::channel::oneshot::channel();
        let thread = std::thread::Builder::new()
            .name("toryo-desktop-call".into())
            .spawn(move || {
                let result = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(anyhow::Error::from)
                    .and_then(|runtime| runtime.block_on(operation));
                let _ = send.send(result);
            });
        cx.spawn_in(window, async move |this, cx| {
            let result = match thread {
                Ok(_) => recv
                    .await
                    .context("Toryo request worker stopped")
                    .and_then(|result| result),
                Err(error) => Err(error.into()),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(value) => done(this, value, window, cx),
                    Err(error) => this.report = format!("{error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for ToryoJobs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut form = v_flex()
            .id("toryo-jobs-form")
            .gap_3()
            .max_h(px(530.))
            .overflow_y_scrollbar();
        if let Some(workspace) = &self.workspace {
            let execution = &workspace.execution;
            let available = execution.policy.unavailable.is_none();
            let approval_needed = execution.approval_required && !execution.approved;
            form = form
                .child(
                    h_flex()
                        .justify_between()
                        .child(workspace.id.0.clone())
                        .child(
                            Button::new("toryo-change")
                                .label(tr!("toryo-jobs-change"))
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.workspace = None;
                                    this.report.clear();
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .whitespace_normal()
                        .text_sm()
                        .child(connection::describe_policy(&execution.policy)),
                )
                .when(available && approval_needed, |form| {
                    form.child(
                        Button::new("toryo-approve")
                            .label(tr!("toryo-jobs-approve"))
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.approve(window, cx))),
                    )
                })
                .child(field(tr!("toryo-jobs-argv"), &self.argv))
                .child(
                    Button::new("toryo-run")
                        .primary()
                        .label(tr!("toryo-jobs-run"))
                        .disabled(self.busy || !available || approval_needed)
                        .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                );
        } else {
            form = form.child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("toryo-host-windows")
                            .label("Windows")
                            .when(!self.wsl, |button| button.primary())
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_host(false, window, cx)
                            })),
                    )
                    .child(
                        Button::new("toryo-host-wsl")
                            .label("WSL")
                            .when(self.wsl, |button| button.primary())
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_host(true, window, cx)
                            })),
                    ),
            );
            if self.wsl {
                form = form
                    .child(field(tr!("toryo-jobs-distro"), &self.distro))
                    .child(field(tr!("toryo-jobs-bridge"), &self.bridge))
                    .child(field(tr!("toryo-jobs-socket"), &self.socket));
            } else {
                form = form.child(field(tr!("toryo-jobs-pipe"), &self.pipe));
            }
            form = form
                .child(field(tr!("toryo-jobs-workspace"), &self.workspace_input))
                .child(
                    Button::new("toryo-prepare")
                        .primary()
                        .label(tr!("toryo-jobs-prepare"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.prepare(window, cx))),
                );
        }
        form.child(field(tr!("toryo-jobs-id"), &self.job))
            .child(
                Button::new("toryo-result")
                    .label(tr!("toryo-jobs-result"))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.read_result(window, cx))),
            )
            .when(self.busy, |form| {
                form.child(div().child(tr!("toryo-jobs-waiting")))
            })
            .when(!self.report.is_empty(), |form| {
                form.child(
                    div()
                        .whitespace_normal()
                        .font_family("monospace")
                        .text_sm()
                        .child(self.report.clone()),
                )
            })
    }
}

fn field(label: &str, input: &Entity<InputState>) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(div().text_sm().child(label.to_owned()))
        .child(Input::new(input).aria_label(label.to_owned()))
}

fn describe_result(completed: Completed) -> String {
    let mut output = format!("{} · {:?}", completed.result.job.0, completed.result.end);
    for (artifact, log) in completed.result.artifacts.iter().zip(completed.logs) {
        output.push_str(&format!("\n\n{:?} ({} B)\n", artifact.kind, artifact.size));
        match log {
            Ok(bytes) => {
                output.push_str(&String::from_utf8_lossy(&bytes));
                if (bytes.len() as u64) < artifact.size {
                    output.push_str("\n…");
                }
            }
            Err(error) => output.push_str(&format!("{error:#}")),
        }
    }
    output
}
