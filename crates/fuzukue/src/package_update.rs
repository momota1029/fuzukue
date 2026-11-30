//! Button-driven updates for the one-line desktop installation.

use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};

use futures::{channel::mpsc, StreamExt as _};
use gpui_kit::{
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, Disableable as _, Sizable as _, WindowExt as _,
    },
    div, prelude::*, px, Context, Div, Stateful, Window,
};

use crate::{icons::Symbol, packaged_server::PackagedServer, Workbench};

const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const RETRY_INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub(super) struct PackageUpdate {
    script: Option<PathBuf>,
    opt_out: Option<PathBuf>,
    next_check: Option<Instant>,
    checking: bool,
    release: Option<String>,
    dismissed: bool,
    applying: bool,
    modal: bool,
    progress: Option<&'static str>,
    error: Option<&'static str>,
    restored: bool,
}

impl PackageUpdate {
    pub(super) fn new(shot: bool) -> Self {
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        if shot && std::env::var_os("FUZUKUE_SHOT_PACKAGE_UPDATE").is_some() {
            return Self {
                script: Some(PathBuf::new()),
                release: Some("v0.1.0-beta.3".into()),
                ..Self::default()
            };
        }
        if shot {
            return Self::default();
        }
        let Some(package) = PackagedServer::installed() else { return Self::default() };
        Self {
            script: Some(package.script().to_owned()),
            opt_out: Some(package.data_path("auto-update-off")),
            ..Self::default()
        }
    }

    pub(super) fn installed(&self) -> bool {
        self.script.is_some()
    }

    pub(super) fn opted_out(&self) -> bool {
        self.opt_out.as_ref().is_some_and(|path| path.exists())
    }

    pub(super) fn set_notices(&mut self, enabled: bool) -> std::io::Result<()> {
        let Some(path) = &self.opt_out else { return Ok(()) };
        if enabled {
            match std::fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            self.next_check = None;
            self.error = None;
        } else {
            std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(path)?;
            self.release = None;
        }
        Ok(())
    }

    pub(super) fn applying(&self) -> bool {
        self.applying
    }
}

fn installer(script: &std::path::Path) -> Command {
    let mut command = Command::new("/bin/sh");
    command.arg(script).stderr(Stdio::null());
    command
}

enum Event {
    Staged(ChildStdin),
    Step(&'static str),
    Error(&'static str),
    Restored,
}

fn event(line: &str) -> Option<Event> {
    Some(match line {
        "checking" => Event::Step("package-update-checking"),
        "downloading" => Event::Step("package-update-downloading"),
        "verifying" => Event::Step("package-update-verifying"),
        "reserving" => Event::Step("package-update-reserving"),
        "starting-server" => Event::Step("package-update-starting-server"),
        "starting-app" => Event::Step("package-update-starting-app"),
        "rolling-back" => Event::Step("package-update-rolling-back"),
        "rolled-back" => Event::Restored,
        "busy" => Event::Error("package-update-busy"),
        "opted-out" => Event::Error("package-update-opted-out"),
        "release-changed" => Event::Error("package-update-release-changed"),
        "download-error" => Event::Error("package-update-download-error"),
        "verification-error" => Event::Error("package-update-verification-error"),
        "server-stop-error" => Event::Error("package-update-server-stop-error"),
        "server-start-error" => Event::Error("package-update-server-start-error"),
        "app-start-error" => Event::Error("package-update-app-start-error"),
        "rollback-error" => Event::Error("package-update-rollback-error"),
        "setup-error" => Event::Error("package-update-setup-error"),
        _ => return None,
    })
}

fn apply(script: PathBuf, tag: String, events: mpsc::UnboundedSender<Event>) -> std::io::Result<bool> {
    let mut child = installer(&script)
        .args(["--apply-package", &tag])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut consent = child.stdin.take();
    let mut complete = false;
    for line in BufReader::new(child.stdout.take().expect("installer stdout is piped")).lines() {
        let Ok(line) = line else { break };
        let message = match line.as_str() {
            "staged" => consent.take().map(Event::Staged),
            "complete" => {
                complete = true;
                None
            }
            line => event(line),
        };
        if let Some(message) = message {
            let _ = events.unbounded_send(message);
        }
    }
    drop(consent);
    Ok(child.wait()?.success() && complete)
}

impl Workbench {
    pub(super) fn check_package_update(&mut self, cx: &mut Context<Self>) {
        let package = &mut self.distribution.package;
        if self.distribution.shot || package.checking || package.applying || package.opted_out()
            || package.next_check.is_some_and(|next| Instant::now() < next)
        {
            return;
        }
        let Some(script) = package.script.clone() else { return };
        package.checking = true;
        cx.spawn(async move |this, cx| {
            let output = cx.background_executor().spawn(async move {
                installer(&script).arg("--check-package").stdin(Stdio::null()).output()
            }).await;
            let _ = this.update(cx, |this, cx| {
                let package = &mut this.distribution.package;
                package.checking = false;
                let retry = if let Some(output) = output.ok().filter(|output| output.status.success()) {
                    let tag = String::from_utf8_lossy(&output.stdout);
                    let tag = tag.trim();
                    let release = (!tag.is_empty()).then(|| tag.to_string());
                    if release != package.release {
                        package.error = None;
                        package.restored = false;
                        package.release = release;
                    }
                    CHECK_INTERVAL
                } else {
                    RETRY_INTERVAL
                };
                package.next_check = Some(Instant::now() + retry);
                cx.notify();
            });
        }).detach();
    }

    fn package_has_unsaved_edits(&self) -> bool {
        self.source.has_unsaved()
            || self.workspaces.saved.values().any(|workspace| workspace.source.has_unsaved())
    }

    fn apply_package_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let package = &self.distribution.package;
        if self.distribution.shot || package.applying || package.opted_out() {
            return;
        }
        let Some((script, tag)) = package.script.clone().zip(package.release.clone()) else { return };
        if self.package_has_unsaved_edits() {
            self.distribution.package.error = Some("package-update-unsaved");
            cx.notify();
            return;
        }
        let package = &mut self.distribution.package;
        package.applying = true;
        package.restored = false;
        package.error = None;
        package.progress = Some("package-update-checking");
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let (send, mut receive) = mpsc::unbounded();
            let run = cx.background_executor().spawn(async move { apply(script, tag, send) });
            while let Some(message) = receive.next().await {
                let _ = this.update_in(cx, |this, window, cx| {
                    match message {
                        Event::Staged(mut consent) => {
                            if this.package_has_unsaved_edits() || window.has_active_dialog(cx) {
                                this.distribution.package.error = Some("package-update-unsaved");
                            } else if this.distribution.package.opted_out() {
                                this.distribution.package.error = Some("package-update-opted-out");
                            } else {
                                this.flush_materials(cx);
                                this.flush_composer_drafts();
                                this.appearance.save_window(window);
                                this.show_package_progress(window, cx);
                                let _ = consent.write_all(b"apply\n");
                            }
                        }
                        Event::Step(key) => this.distribution.package.progress = Some(key),
                        Event::Error(key) => this.distribution.package.error = Some(key),
                        Event::Restored => this.distribution.package.restored = true,
                    }
                    cx.notify();
                });
            }
            let success = run.await.is_ok_and(|complete| complete);
            let _ = this.update_in(cx, |this, window, cx| {
                let package = &mut this.distribution.package;
                if success {
                    cx.quit();
                    return;
                }
                package.applying = false;
                package.progress = None;
                if package.modal {
                    window.close_dialog(cx);
                    package.modal = false;
                }
                package.error.get_or_insert("package-update-setup-error");
                if package.error == Some("package-update-release-changed") {
                    package.next_check = None;
                    this.check_package_update(cx);
                }
                cx.notify();
            });
        }).detach();
    }

    fn show_package_progress(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.distribution.package.modal = true;
        self.distribution.package.progress = Some("package-update-reserving");
        let view = cx.weak_entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let progress = view.update(cx, |this, _| this.distribution.package.progress).ok().flatten();
            dialog
                .title(tr!("package-update-button"))
                .w(px(460.))
                .overlay_closable(false)
                .close_button(false)
                .on_cancel(|_, _, _| false)
                .child(progress.map(|key| tr!(key)).unwrap_or_default())
        });
    }

    pub(super) fn render_package_update(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let package = &self.distribution.package;
        let tag = package.release.as_ref()?;
        if package.dismissed || package.opted_out() && !package.applying {
            return None;
        }
        let dismiss = tr!("package-update-dismiss");
        let notice = if cfg!(target_os = "linux") {
            tr!("package-update-available-linux", version = tag.clone())
        } else {
            tr!("package-update-available", version = tag.clone())
        };
        Some(v_flex()
            .id("package-update-notice")
            .flex_none().min_w_0().px_3().py_2().gap_1().text_sm()
            .child(h_flex().flex_wrap().gap_x_2().gap_y_1()
                .child(div().min_w_0().child(notice))
                .child(h_flex().flex_none().gap_1()
                    .child(Button::new("package-update").outline().small()
                        .label(tr!("package-update-button")).disabled(package.applying)
                        .on_click(cx.listener(|this, _, window, cx| this.apply_package_update(window, cx))))
                    .children((!package.applying).then(|| {
                        Button::new("package-update-dismiss").ghost().small().icon(Symbol::X.icon())
                            .accessibility_label(dismiss).tooltip(dismiss)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.distribution.package.dismissed = true;
                                cx.notify();
                            }))
                    }))))
            .children(package.progress.map(|key| tr!(key)))
            .children(package.error.map(|key| tr!(key)))
            .children(package.restored.then(|| tr!("package-update-restored"))))
    }
}

#[cfg(target_os = "macos")]
pub(super) fn swap(mut args: impl Iterator<Item = std::ffi::OsString>) -> anyhow::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    let usage = "Usage: fuzukue --package-swap <installed-bundle> <staged-bundle>";
    let first = args.next().ok_or_else(|| anyhow::anyhow!(usage))?;
    let second = args.next().ok_or_else(|| anyhow::anyhow!(usage))?;
    anyhow::ensure!(args.next().is_none(), usage);
    renameat_with(CWD, first.as_os_str(), CWD, second.as_os_str(), RenameFlags::EXCHANGE)?;
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn trial(mut args: impl Iterator<Item = std::ffi::OsString>) -> anyhow::Result<PathBuf> {
    let directory = args.next().map(PathBuf::from).filter(|path| path.is_absolute());
    let commit = args.next();
    anyhow::ensure!(
        args.next().is_none() && commit.as_deref() == Some(std::ffi::OsStr::new(crate::updater::BUILD_ID)),
        "Package trial build does not match"
    );
    directory.ok_or_else(|| anyhow::anyhow!("Package trial directory is missing"))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn watch_trial(window: &Window, cx: &mut gpui_kit::App, directory: PathBuf) {
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |_, _| {
            let ready = format!("{} {}\n", std::process::id(), crate::updater::BUILD_ID);
            let _ = std::fs::write(directory.join("app-ready"), ready);
        });
    });
    #[cfg(target_os = "macos")]
    let marker = {
        let Some(home) = dirs::home_dir() else { return };
        home.join("Library/Application Support/fuzukue/desktop-install/package-update-trial")
    };
    #[cfg(target_os = "linux")]
    let marker = {
        let Some(package) = PackagedServer::installed() else { cx.quit(); return };
        package.data_path("package-update-trial")
    };
    cx.spawn(async move |cx| {
        while marker.exists() {
            cx.background_executor().timer(Duration::from_millis(100)).await;
        }
        let _ = cx.update(|cx| {
            #[cfg(target_os = "linux")]
            if PackagedServer::installed().is_none() {
                cx.quit();
                return;
            }
            cx.activate(true);
        });
    }).detach();
}
