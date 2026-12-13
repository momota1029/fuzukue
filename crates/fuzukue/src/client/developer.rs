use super::*;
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
    pub(super) fn developer_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.developer.as_ref()?;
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
        let mut row = h_flex().gap_2().flex_wrap();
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
            row = row.child(
                touch_button(action)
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
        let title = self.locale.text("dev-title");
        let phase = self
            .locale
            .format(&format!("dev-status-{}", s.phase), &args);
        let origin = source
            .map(|name| format!("{name} → momota1029/fuzukue"))
            .unwrap_or_else(|| self.locale.text("dev-local-only").to_owned());
        Some(
            v_flex()
                .px_3()
                .py_2()
                .gap_1()
                .child(format!(
                    "{title}  ·  {}  ·  {}  {:.12}  ·  {origin}",
                    s.checkout, s.branch, s.head
                ))
                .child(row)
                .child(format!("{phase}  {}", s.detail))
                .into_any_element(),
        )
    }
}
