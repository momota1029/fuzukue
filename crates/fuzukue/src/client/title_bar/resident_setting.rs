use super::*;
use fuzukue_i18n::Locale;
use fuzukue_server_protocol::resident;
use std::path::PathBuf;

#[derive(Clone, Copy)]
enum Setting {
    Resident,
    Login,
}

pub(super) struct ResidentSetting {
    locale: Locale,
    client: WeakEntity<Client>,
    root: Option<PathBuf>,
    control: Option<PathBuf>,
    enabled: bool,
    login: Option<bool>,
    saving: bool,
    confirming: bool,
    error: Option<&'static str>,
}

const SAVE_FAILED: &str = "fuzukue-client-resident-save-failed";

impl ResidentSetting {
    pub(super) fn open(locale: Locale, cx: &mut Context<Client>) -> Option<Entity<Self>> {
        let path = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let preview = cfg!(all(target_os = "linux", feature = "headless-shot"))
            && std::env::var_os("FUZUKUE_SHOT_XVFB").is_some();
        let (root, control, login) = if cfg!(windows) {
            (Some(path(resident::PROFILE_ENV)?), None, None)
        } else if cfg!(target_os = "macos") {
            let root = resident::settings_profile()?;
            let control = path("FUZUKUE_DEV_CONTROL")?;
            if control.parent() != Some(root.as_path())
                || crate::client_profile()? != root.join("profile")
            {
                return None;
            }
            (
                Some(root),
                Some(control),
                Some(path("FUZUKUE_DEV_LOGIN_PLIST")?.try_exists()),
            )
        } else if preview {
            // The headless fixture never touches a profile or runs a launcher.
            let mac = std::env::var_os("FUZUKUE_SHOT_SETTINGS_ONLY").is_some();
            (None, None, mac.then_some(Ok(false)))
        } else {
            return None;
        };
        let enabled = root.as_deref().map(resident::enabled).transpose();
        let login = login.transpose();
        let error = (enabled.is_err() || login.is_err()).then_some(SAVE_FAILED);
        let client = cx.weak_entity();
        Some(cx.new(|_| Self {
            locale,
            client,
            root,
            control,
            enabled: enabled.ok().flatten().unwrap_or(false),
            // An unreadable LaunchAgents directory must not hide Stop Dev.
            login: login.unwrap_or(Some(false)),
            saving: false,
            confirming: false,
            error,
        }))
    }

    fn toggle(&mut self, which: Setting, cx: &mut Context<Self>) {
        let value = match which {
            Setting::Resident => !self.enabled,
            Setting::Login => !self.login.unwrap_or_default(),
        };
        self.error = None;
        self.confirming = false;
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(root) = self.root.clone() {
            self.saving = true;
            cx.notify();
            let update = cx.background_spawn(async move {
                match which {
                    Setting::Resident => resident::set_enabled(&root, value),
                    Setting::Login => {
                        let status = std::process::Command::new(root.join("fuzukue-dev"))
                            .args(["--start-at-login", if value { "on" } else { "off" }])
                            .status()?;
                        if status.success() {
                            Ok(())
                        } else {
                            Err(std::io::Error::other("Could not change the Dev login item"))
                        }
                    }
                }
            });
            cx.spawn(async move |view, cx| {
                let result = update.await;
                let _ = view.update(cx, |setting, cx| {
                    setting.saving = false;
                    if let Err(error) = result {
                        eprintln!("Could not change resident server setting: {error}");
                        setting.error = Some(SAVE_FAILED);
                    } else {
                        setting.saved(which, value);
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if self.root.is_none() {
            self.saved(which, value);
            cx.notify();
        }
    }

    fn saved(&mut self, which: Setting, value: bool) {
        match which {
            Setting::Resident => self.enabled = value,
            Setting::Login => self.login = Some(value),
        }
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(control) = &self.control else { return };
        let protected = self
            .client
            .update(cx, |client, cx| {
                cx.windows().len() != 1 || client.pending_client_edits(window, cx)
            })
            .unwrap_or(true);
        if protected {
            self.error = Some("dev-client-protected");
        } else if std::fs::write(control.join("stop-resident"), []).is_err() {
            self.error = Some("fuzukue-client-resident-stop-failed");
        } else {
            // LastWindowClosed ends this client. The supervisor waits for idle.
            window.remove_window();
        }
        cx.notify();
    }
}

impl Render for ResidentSetting {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        let toggle = |id, key, which, value| {
            let label = if value {
                "fuzukue-client-resident-on"
            } else {
                "fuzukue-client-resident-off"
            };
            h_flex()
                .gap_2()
                .justify_between()
                .child(locale.text(key))
                .child(
                    touch_button(id)
                        .selected(value)
                        .label(locale.text(label))
                        .disabled(self.saving)
                        .on_click(cx.listener(move |setting, _, _, cx| setting.toggle(which, cx))),
                )
        };
        v_flex()
            .gap_1()
            .child(toggle(
                "resident-server",
                "fuzukue-client-resident",
                Setting::Resident,
                self.enabled,
            ))
            .when_some(self.login, |panel, login| {
                panel
                    .child(toggle(
                        "resident-login",
                        "fuzukue-client-resident-login",
                        Setting::Login,
                        login,
                    ))
                    .when_else(
                        self.confirming,
                        |panel| {
                            panel
                                .child(
                                    div()
                                        .text_sm()
                                        .whitespace_normal()
                                        .child(locale.text("fuzukue-client-resident-confirm")),
                                )
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .justify_end()
                                        .child(
                                            touch_button("resident-stop-cancel")
                                                .label(locale.text("fuzukue-client-cancel"))
                                                .on_click(cx.listener(|setting, _, _, cx| {
                                                    setting.confirming = false;
                                                    setting.error = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            touch_button("resident-stop-confirm")
                                                .label(locale.text("fuzukue-client-resident-wait"))
                                                .on_click(cx.listener(|setting, _, window, cx| {
                                                    setting.stop(window, cx)
                                                })),
                                        ),
                                )
                        },
                        |panel| {
                            panel.child(
                                touch_button("resident-stop")
                                    .label(locale.text("fuzukue-client-resident-stop"))
                                    .disabled(self.saving)
                                    .on_click(cx.listener(|setting, _, _, cx| {
                                        setting.confirming = true;
                                        cx.notify();
                                    })),
                            )
                        },
                    )
            })
            .when_some(self.error, |panel, key| {
                panel.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(locale.text(key)),
                )
            })
    }
}
