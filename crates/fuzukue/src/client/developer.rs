use super::*;
use gpui_kit::{base::StyledExt as _, Role};
use std::fs;

#[derive(serde::Deserialize, PartialEq)]
struct Status {
    checkout: String,
    branch: String,
    head: String,
    source: Option<String>,
    phase: String,
    detail: String,
    ready: String,
    previous: String,
}

pub(super) struct Panel {
    directory: Option<PathBuf>,
    status: Status,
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

    pub(super) fn start(cx: &mut Context<Client>) -> Option<Self> {
        let directory = Self::start_allowed()?;
        let path = directory.join("status.json");
        let read = move || serde_json::from_slice::<Status>(&fs::read(&path).ok()?).ok();
        let status = read()?;
        fs::write(directory.join("connected"), env!("FUZUKUE_CLIENT_BUILD_ID")).ok()?;
        let watch = cx.spawn(async move |view, cx| loop {
            smol::Timer::after(Duration::from_millis(500)).await;
            if let Some(status) = read() {
                if view
                    .update(cx, |client, cx| {
                        if let Some(panel) = &mut client.developer {
                            if panel.status != status {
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
            _watch: Some(watch),
        })
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn fixture(phase: &str, detail: &str, source: Option<&str>) -> Self {
        Self {
            directory: None,
            _watch: None,
            status: Status {
                checkout: "/home/demo/fuzukue".into(),
                branch: "feature/palette".into(),
                head: "10a02aab1203".into(),
                source: source.map(str::to_owned),
                phase: phase.into(),
                detail: detail.into(),
                previous: "cfa33c124a".into(),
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
        let s = &panel.status;
        let busy = matches!(
            s.phase.as_str(),
            "starting" | "fetch" | "merge" | "services" | "client" | "close"
        );
        let source = s
            .source
            .as_deref()
            .filter(|name| matches!(*name, "origin/main" | "upstream/main"));
        let mut args = fuzukue_i18n::FluentArgs::new();
        args.set("source", source.unwrap_or_default());
        let mut actions = v_flex().w_full();
        for (action, target) in [
            ("head", ""),
            ("sync", ""),
            ("pending", s.ready.as_str()),
            ("previous", s.previous.as_str()),
        ] {
            let dir = panel.directory.clone();
            let key = format!("dev-action-{action}");
            let sync = action == "sync";
            let enabled = action == "head" || (sync && source.is_some()) || !target.is_empty();
            let label = if sync && source.is_none() {
                self.locale.text("dev-sync-unavailable").to_owned()
            } else {
                self.locale.format(&key, &args)
            };
            let command = if sync {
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
                    .label(format!("{label} {target}").trim_end().to_owned())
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
        let phase = self
            .locale
            .format(&format!("dev-status-{}", s.phase), &args);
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
                    .child(div().font_semibold().child(format!("{}  ·  {:.12}", s.branch, s.head)))
                    .child(div().text_xs().text_color(muted).child(s.checkout.clone()))
                    .child(div().text_xs().text_color(muted).child(origin)),
            )
            .child(actions)
            .child(
                v_flex()
                    .p_2()
                    .gap_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .when(warning, |status| status.text_color(cx.theme().danger))
                    .child(phase)
                    .when(!s.detail.is_empty() && s.detail != s.head, |status| {
                        status.child(div().text_xs().whitespace_normal().child(s.detail.clone()))
                    }),
            )
            .into_any_element()
    }
}
