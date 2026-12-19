use super::*;
use fuzukue_server_protocol::enrollment::dev::control::{Detail, Hold, Phase, Progress};
use gpui_kit::{base::StyledExt as _, Role};
use std::fs;

#[cfg(target_os = "macos")]
fn dock_icon() -> Option<objc2::rc::Retained<objc2_app_kit::NSImage>> {
    use objc2::AnyThread;
    use objc2_app_kit::NSImage;
    use objc2_foundation::NSData;

    let data = NSData::with_bytes(include_bytes!("../../assets/app-icon/macos/fuzukue.icns"));
    NSImage::initWithData(NSImage::alloc(), &data)
}

// Finder's app exits after handing off to the supervisor. Each GUI runs
// from a version directory outside that bundle, including resident reopens.
#[cfg(target_os = "macos")]
pub(super) fn set_dock_icon() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    if Panel::start_allowed().is_none() || std::env::var_os("FUZUKUE_V2_PROFILE").is_some() {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if let Some(icon) = dock_icon() {
        let app = NSApplication::sharedApplication(mtm);
        // SAFETY: The setter receives a non-nil NSImage on the AppKit main thread.
        unsafe { app.setApplicationIconImage(Some(&icon)) };
    }
}

#[derive(serde::Deserialize, PartialEq, Default)]
struct Status {
    checkout: String,
    branch: String,
    head: String,
    source: Option<String>,
    phase: String,
    detail: String,
    ready: String,
    previous: String,
    #[serde(default)]
    compiled: u32,
    #[serde(default)]
    errors: u32,
    #[serde(default)]
    step: String,
}

impl Status {
    fn rollback_action(&self, locale: Locale, running: &str) -> (String, bool) {
        // Older supervisors can report the running build's short SHA here.
        // The checkout's HEAD may already point at a different commit.
        if self.previous.is_empty() || running.starts_with(&self.previous) {
            return (locale.text("dev-previous-unavailable").to_owned(), false);
        }
        let label = locale.text("dev-action-previous");
        (format!("{label} {}", self.previous), true)
    }
}

pub(super) struct Panel {
    directory: Option<PathBuf>,
    status: Status,
    pub(super) progress: Option<Progress>,
    #[cfg(any(
        feature = "dev-relay",
        all(target_os = "linux", feature = "headless-shot")
    ))]
    remote: bool,
    _watch: Option<Task<()>>,
}

impl Panel {
    fn start_allowed() -> Option<PathBuf> {
        let path = PathBuf::from(std::env::var_os("FUZUKUE_DEV_CONTROL")?);
        (path.is_absolute()
            && client_profile().is_some()
            && cfg!(any(windows, target_os = "macos", target_os = "linux")))
        .then_some(path)
    }

    #[cfg(any(
        all(windows, feature = "dev-relay"),
        all(target_os = "linux", feature = "headless-shot")
    ))]
    pub(super) fn remote() -> Self {
        Self {
            directory: None,
            status: Status::default(),
            remote: true,
            progress: None,
            _watch: None,
        }
    }

    pub(super) fn start(window: &mut Window, cx: &mut Context<Client>) -> Option<Self> {
        #[cfg(all(windows, feature = "dev-relay"))]
        if std::env::var_os("FUZUKUE_REMOTE_ENROLLED").is_some()
            && remote_enrollment::configured().is_some()
        {
            return Some(Self::remote());
        }
        let directory = Self::start_allowed()?;
        let path = directory.join("status.json");
        let read = move || serde_json::from_slice::<Status>(&fs::read(&path).ok()?).ok();
        let status = read()?;
        fs::write(directory.join("connected"), env!("FUZUKUE_CLIENT_BUILD_ID")).ok()?;
        let folder = directory.clone();
        let watch = cx.spawn_in(window, async move |view, cx| loop {
            smol::Timer::after(Duration::from_millis(200)).await;
            if let Some(status) = read() {
                if view
                    .update_in(cx, |client, _window, cx| {
                        let progress = read_progress(&folder);
                        #[cfg(any(
                            feature = "dev-relay",
                            all(target_os = "linux", feature = "headless-shot")
                        ))]
                        if let Some(state) = &progress {
                            if matches!(
                                state.phase,
                                Phase::Waiting | Phase::Confirm | Phase::Switching
                            ) || state.completed.is_some()
                            {
                                report(&folder, state, client.dev_hold(_window, cx), cx);
                            }
                        }
                        if let Some(panel) = &mut client.developer {
                            if panel.status != status || panel.progress != progress {
                                panel.progress = progress;
                                panel.status = status;
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Some(Self {
            directory: Some(directory),
            status,
            progress: None,
            #[cfg(any(
                feature = "dev-relay",
                all(target_os = "linux", feature = "headless-shot")
            ))]
            remote: false,
            _watch: Some(watch),
        })
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn fixture(phase: &str, detail: &str, source: Option<&str>, previous: &str) -> Self {
        Self {
            directory: None,
            _watch: None,
            progress: None,
            remote: false,
            status: Status {
                checkout: "/home/demo/fuzukue".into(),
                branch: "feature/palette".into(),
                head: "10a02aab1203".into(),
                source: source.map(str::to_owned),
                phase: phase.into(),
                detail: detail.into(),
                previous: previous.into(),
                compiled: 0,
                errors: 0,
                step: String::new(),
                ready: if phase == "ready" {
                    "10a02aab12".into()
                } else {
                    String::new()
                },
            },
        }
    }
}

impl Client {
    pub(super) fn developer_menu(&self, cx: &Context<Self>) -> AnyElement {
        let Some(panel) = &self.developer else {
            return div().into_any_element();
        };
        #[cfg(any(
            feature = "dev-relay",
            all(target_os = "linux", feature = "headless-shot")
        ))]
        if panel.remote {
            return self.remote_developer_menu(cx);
        }
        let progress = panel
            .progress
            .as_ref()
            .filter(|state| !matches!(state.phase, Phase::Idle | Phase::Local));
        let s = &panel.status;
        let panel_detail = panel.progress.as_ref().and_then(|state| state.detail);
        let busy = matches!(
            s.phase.as_str(),
            "starting" | "fetch" | "merge" | "services" | "client" | "verify" | "close"
        ) || progress.is_some_and(|p| !p.available());
        let source = s
            .source
            .as_deref()
            .filter(|name| matches!(*name, "origin/main" | "upstream/main"));
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("source", source.unwrap_or_default());
        let mut actions = v_flex().w_full();
        let sync_label = if source.is_some() {
            self.locale.format("dev-action-sync", &args)
        } else {
            self.locale.text("dev-sync-unavailable").to_owned()
        };
        let pending = self.locale.text("dev-action-pending");
        let (previous, can_rollback) =
            s.rollback_action(self.locale, env!("FUZUKUE_CLIENT_BUILD_ID"));
        for (action, label, enabled) in [
            ("head", self.locale.text("dev-action-head").to_owned(), true),
            ("sync", sync_label, source.is_some()),
            (
                "pending",
                format!("{pending} {}", s.ready).trim_end().to_owned(),
                !s.ready.is_empty(),
            ),
            ("previous", previous, can_rollback),
        ] {
            let dir = panel.directory.clone();
            let command = if action == "sync" {
                format!("sync:{}", source.unwrap_or_default())
            } else {
                action.to_owned()
            };
            actions = actions.child(
                touch_button(action)
                    .ghost()
                    .w_full()
                    .justify_start()
                    .role(Role::MenuItem)
                    .label(label)
                    .disabled(!enabled || busy)
                    .on_click(cx.listener(move |client, _, _, cx| {
                        if let Some(dir) = &dir {
                            let temp = dir.join("request.tmp");
                            if let Err(error) = fs::write(&temp, &command)
                                .and_then(|_| fs::rename(temp, dir.join("action")))
                            {
                                if let Some(panel) = &mut client.developer {
                                    panel.status.phase = "error".into();
                                    panel.status.detail = error.to_string();
                                    cx.notify();
                                }
                            }
                        }
                    })),
            );
        }
        let detail = match s.phase.as_str() {
            "error" | "waiting" => serde_json::from_value::<Detail>(s.detail.clone().into()).ok(),
            _ => None,
        };
        let phase = if let Some(detail) = detail {
            self.locale.text(detail_key(detail)).to_owned()
        } else if s.phase == "error" && s.detail.is_empty() {
            self.locale
                .text(failure_key(match s.step.as_str() {
                    "services" => Phase::Services,
                    "client" => Phase::Client,
                    "verify" => Phase::Verify,
                    _ => Phase::Checking,
                }))
                .to_owned()
        } else {
            self.locale
                .format(&format!("dev-status-{}", s.phase), &args)
        };
        let origin = source
            .map(|name| format!("{name} → momota1029/fuzukue"))
            .unwrap_or_else(|| self.locale.text("dev-local-only").to_owned());
        let muted = cx.theme().muted_foreground;
        let warning = matches!(s.phase.as_str(), "error" | "conflict");
        v_flex()
            .id("developer-menu")
            .w_full()
            .flex_none()
            .text_sm()
            .child(
                v_flex()
                    .p_2()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .font_semibold()
                            .child(format!("{}  ·  {:.12}", s.branch, s.head)),
                    )
                    .child(div().text_xs().text_color(muted).child(s.checkout.clone()))
                    .child(div().text_xs().text_color(muted).child(origin)),
            )
            .child(actions)
            .children(progress.map(|state| self.build_log(state, cx)))
            .when(progress.is_none(), |panel| {
                panel.child(
                    v_flex()
                        .p_2()
                        .gap_1()
                        .whitespace_normal()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .when(warning, |status| status.text_color(cx.theme().danger))
                        .child(phase)
                        .when(s.compiled > 0 || s.errors > 0, |panel| {
                            panel.child(
                                div()
                                    .text_xs()
                                    .child(self.build_counts(s.compiled, s.errors)),
                            )
                        })
                        .when(
                            detail.is_none() && !s.detail.is_empty() && s.detail != s.head,
                            |status| {
                                status.child(
                                    div().text_xs().whitespace_normal().child(s.detail.clone()),
                                )
                            },
                        )
                        .when_some(panel_detail, |status, issue| {
                            status.child(
                                div()
                                    .text_color(cx.theme().danger)
                                    .child(self.locale.text(detail_key(issue))),
                            )
                        }),
                )
            })
            .into_any_element()
    }
}

#[cfg(any(
    feature = "dev-relay",
    all(target_os = "linux", feature = "headless-shot")
))]
fn report(directory: &std::path::Path, progress: &Progress, hold: Hold, cx: &mut Context<Client>) {
    use fuzukue_server_protocol::enrollment::dev::control::Control;
    let vote = Control::Check {
        ticket: progress.ticket,
        challenge: progress.challenge,
        hold,
    };
    let write = |name: &str| -> Result<()> {
        let temp = directory.join("host.tmp");
        fs::write(&temp, serde_json::to_vec(&vote)?)?;
        fs::rename(temp, directory.join(name))?;
        Ok(())
    };
    if write("host.json").is_err()
        || progress.phase != Phase::Switching
        || hold != Hold::Clear
        || progress.work
        || progress.peer != Hold::Clear
    {
        return;
    }
    let live = |name: &str| {
        let path = directory.join(name);
        fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age < Duration::from_secs(1))
    };
    // No yield between the local draft check and quitting. Both the worker
    // reservation and the authenticated peer lease must still be live.
    if live("progress.json")
        && live("grant.json")
        && read_progress(directory).as_ref() == Some(progress)
        && fs::read(directory.join("grant.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            == Some(vote.clone())
        && write("host-quit.json").is_ok()
    {
        cx.quit();
    }
}

fn read_progress(directory: &std::path::Path) -> Option<Progress> {
    let state: Progress =
        serde_json::from_slice(&fs::read(directory.join("progress.json")).ok()?).ok()?;
    state.validate().ok()?;
    Some(state)
}

fn failure_key(phase: Phase) -> &'static str {
    match phase {
        Phase::Checking => "dev-head-checkout-error",
        Phase::Services => "dev-head-services-error",
        Phase::Client => "dev-head-client-error",
        Phase::Verify => "dev-head-verify-error",
        _ => "dev-head-failed",
    }
}

pub(super) fn detail_key(detail: Detail) -> &'static str {
    match detail {
        Detail::Checkout => "dev-head-checkout-error",
        Detail::Services => "dev-head-services-error",
        Detail::Client => "dev-head-client-error",
        Detail::Verify => "dev-head-verify-error",
        Detail::Changed => "dev-head-changed",
        Detail::Expired => "dev-head-expired",
        Detail::WorkerStopped => "dev-head-worker-stopped",
        Detail::Coordination => "dev-head-coordination-error",
        Detail::IdentityRetry => "dev-relay-identity-retry",
        Detail::RelayRestart => "dev-relay-restart",
        Detail::RelayTimeout => "dev-relay-timeout",
        Detail::RelayStopped => "dev-relay-stopped",
        Detail::RelayUnavailable => "dev-relay-unavailable",
    }
}

fn phase_key(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "dev-head-idle",
        Phase::Local => "dev-head-local",
        Phase::Checking => "dev-head-checking",
        Phase::Services => "dev-status-services",
        Phase::Client => "dev-status-client",
        Phase::Verify => "dev-status-verify",
        Phase::Waiting => "dev-head-waiting",
        Phase::Confirm => "dev-head-confirm",
        Phase::Switching => "dev-head-switching",
        Phase::Failed => "dev-head-failed",
    }
}

impl Client {
    pub(super) fn dev_waiting_job(&self) -> Option<&serde_json::Value> {
        self.work_jobs().iter().find(|job| {
            job["open"] != false && matches!(
                job["state"].as_str(),
                Some("queued" | "waiting_dependency" | "dependency_held" | "running" | "cancelling" | "approval")
            )
        })
    }

    fn progress_lines(&self, state: &Progress) -> (Vec<String>, Option<String>) {
        let mut lines = Vec::new();
        if let Some(detail) = state.detail {
            if state.phase != Phase::Failed {
                lines.push(self.locale.text(detail_key(detail)).to_owned());
            }
            return (lines, None);
        }
        let show_wait =
            matches!(state.phase, Phase::Waiting | Phase::Confirm) || state.completed.is_some();
        if show_wait {
            for (device, hold) in [("HNO3", state.host), ("ZnO", state.peer)] {
                let key = match hold {
                    Hold::Clear => continue,
                    Hold::Offline => "dev-hold-offline",
                    Hold::Draft => "dev-hold-draft",
                    Hold::Saving => "dev-hold-saving",
                    Hold::Work => "dev-hold-work",
                    Hold::Window => "dev-hold-window",
                };
                lines.push(format!("{device} · {}", self.locale.text(key)));
            }
            let id = state.waiting_job.as_deref().or_else(|| {
                if state.host == Hold::Work || state.peer == Hold::Work {
                    self.dev_waiting_job()?["id"].as_str()
                } else {
                    None
                }
            });
            if let Some(id) = id {
                let label = self.locale.text("dev-hold-job");
                // Resolve titles only from the already visible conversation.
                let job = self.work_jobs().iter().find(|job| job["id"] == id);
                lines.push(job.map_or_else(|| label.to_owned(), |job| self.task_label(job, label)));
                return (lines, Some(id.to_owned()));
            } else if state.work {
                lines.push(self.locale.text("dev-hold-jobs").to_owned());
            }
        }
        (lines, None)
    }

    fn build_counts(&self, compiled: u32, errors: u32) -> String {
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("count", compiled.to_string());
        args.set("errors", errors.to_string());
        self.locale.format("dev-head-log", &args)
    }

    fn build_log(&self, state: &Progress, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (lines, job_id) = self.progress_lines(state);
        let title = self.locale.text(
            if let (Phase::Failed, Some(detail)) = (state.phase, state.detail) {
                detail_key(detail)
            } else if state.phase == Phase::Idle && state.completed.is_some() {
                "dev-head-promoted"
            } else if state.phase == Phase::Failed {
                failure_key(
                    state
                        .log
                        .iter()
                        .rev()
                        .copied()
                        .find(|p| *p != Phase::Failed)
                        .unwrap_or(Phase::Failed),
                )
            } else {
                phase_key(state.phase)
            },
        );
        v_flex()
            .p_2()
            .gap_1()
            .text_sm()
            .whitespace_normal()
            .child(
                div()
                    .font_semibold()
                    .when(state.phase == Phase::Failed, |d| {
                        d.text_color(cx.theme().danger)
                    })
                    .child(title),
            )
            .children(lines.into_iter().map(|line| div().text_sm().child(line)))
            .children(job_id.map(|id| div().text_xs().child(id)))
            .when_some(state.commit.as_ref(), |log, commit| {
                log.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("HEAD · {:.12}", commit)),
                )
            })
            .when(!state.log.is_empty(), |log| {
                let mut previous = Vec::new();
                for phase in &state.log {
                    if matches!(
                        phase,
                        Phase::Checking | Phase::Services | Phase::Client | Phase::Verify
                    ) && !previous.contains(phase)
                    {
                        previous.push(*phase);
                    }
                }
                log.child(
                    div()
                        .mt_1()
                        .text_xs()
                        .text_color(muted)
                        .child(self.build_counts(state.compiled, state.errors)),
                )
                .children(previous.into_iter().map(|p| {
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("· {}", self.locale.text(phase_key(p))))
                }))
            })
            .into_any_element()
    }

    #[cfg(any(
        feature = "dev-relay",
        all(target_os = "linux", feature = "headless-shot")
    ))]
    pub(super) fn dev_progress_notice(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let panel = self.developer.as_ref()?;
        let notice = &self.client_update.dev;
        let remote = notice.snapshot.as_ref().map(|(_, progress)| progress);
        let state = if panel.remote {
            remote
        } else {
            panel.progress.as_ref()
        };
        let requested = panel.remote && notice.requested();
        if !requested
            && state.is_none_or(|p| matches!(p.phase, Phase::Idle | Phase::Local | Phase::Failed))
        {
            return None;
        }
        let key = match state {
            None => "dev-head-reconnect",
            Some(p) if requested && p.completed.is_some() => "dev-head-promoted",
            Some(p) if requested && p.available() => "dev-head-checking",
            Some(p) => phase_key(p.phase),
        };
        let detail = state
            .map(|p| {
                let (mut lines, job_id) = self.progress_lines(p);
                lines.extend(job_id);
                lines.join("\n")
            })
            .filter(|s| !s.is_empty());
        Some(client_push::popup(self.locale.text(key), detail, div(), cx).into_any_element())
    }

    #[cfg(any(
        feature = "dev-relay",
        all(target_os = "linux", feature = "headless-shot")
    ))]
    fn remote_developer_menu(&self, cx: &Context<Self>) -> AnyElement {
        let notice = &self.client_update.dev;
        let snapshot = notice.snapshot.as_ref();
        let enabled = notice.can_request();
        v_flex()
            .id("developer-menu")
            .w_full()
            .gap_2()
            .p_2()
            .text_sm()
            .child(
                div().font_semibold().child(
                    snapshot
                        .map(|(image, _)| format!("HNO3 · {:.12}", image.commit))
                        .unwrap_or_else(|| "HNO3".to_owned()),
                ),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_normal()
                    .child(self.locale.text("dev-head-description")),
            )
            .child(
                touch_button("dev-head-request")
                    .primary()
                    .w_full()
                    .role(Role::MenuItem)
                    .label(self.locale.text("dev-head-request"))
                    .disabled(!enabled)
                    .on_click(cx.listener(|client, _, _, cx| {
                        client.client_update.dev.request_head();
                        cx.notify();
                    })),
            )
            .child(if let Some((_, state)) = snapshot {
                self.build_log(state, cx)
            } else {
                div()
                    .whitespace_normal()
                    .child(self.locale.text("dev-head-reconnect"))
                    .into_any_element()
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn appkit_decodes_the_embedded_dev_dock_icon() {
        assert!(dock_icon().is_some_and(|image| image.isValid()));
    }

    #[test]
    fn rollback_label_uses_the_running_build_even_when_head_has_moved() {
        let running = "56f68288d5352841c6ea0ffd9db31dbec533fb7b";
        let mut status = Status {
            head: "bb262457fa".into(),
            ..Default::default()
        };
        let ja = Locale::JAPANESE;
        let en = Locale::supported("en").unwrap();
        for previous in ["", &running[..10], running] {
            status.previous = previous.into();
            assert_eq!(
                status.rollback_action(ja, running),
                ("戻せる別のコミットがありません".into(), false)
            );
            assert_eq!(
                status.rollback_action(en, running),
                ("No other commit to restore".into(), false)
            );
        }
        status.previous = status.head.clone();
        assert_eq!(
            status.rollback_action(ja, running),
            ("前の版に戻す bb262457fa".into(), true)
        );
        assert_eq!(
            status.rollback_action(en, running),
            ("Roll back bb262457fa".into(), true)
        );
    }
}
