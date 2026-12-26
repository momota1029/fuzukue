//! The model choice is a draft in the roles dialog. Credentials and spending
//! limits belong to the server and are changed only by their own save buttons.
use super::*;
use fuzukue_v3::router::{RouterAction, RouterModel, RouterState};

const GREEN: u32 = 0x126759;
const MUTED: u32 = 0x566f6d;
const ERROR: u32 = 0xa2372b;
const SOFT: u32 = 0xeff6f4;
const PAGE: usize = 5;

type Target = (WeakEntity<Panel>, Picker);

pub(super) struct Scope {
    endpoint: Endpoint,
    server: String,
    file: String,
    demo: bool,
}

impl Scope {
    pub(super) fn new(desk: &Desk, common: bool) -> Self {
        Self {
            endpoint: desk.config.endpoint.clone(),
            server: desk.servers.name(desk.servers.current).to_owned(),
            file: if common {
                String::new()
            } else {
                desk.file.clone()
            },
            demo: desk.demo,
        }
    }

    pub(super) fn open(&self, target: Option<Target>, w: &mut Window, cx: &mut gpui_kit::App) {
        let title = format!("OpenRouter  ·  {}", self.server);
        let settings = cx.new(|cx| Settings::new(self, target, w, cx));
        w.open_dialog(cx, move |d, w, _| {
            let clear = settings.clone();
            d.title(title.clone())
                .w((w.viewport_size().width - px(40.)).min(px(714.)))
                .on_ok(|_, _, _| false)
                .on_close(move |_, w, cx| {
                    clear
                        .read(cx)
                        .secret
                        .clone()
                        .update(cx, |e, cx| e.set_value("", w, cx));
                })
                .child(settings.clone())
        });
    }
}

struct Settings {
    endpoint: Endpoint,
    file: String,
    demo: bool,
    target: Option<Target>,
    state: RouterState,
    ready: bool,
    busy: bool,
    notice: &'static str,
    failed: bool,
    secret: Entity<InputState>,
    removing: bool,
    monthly: Entity<InputState>,
    chat: Entity<InputState>,
    free_only: bool,
    catalog: bool,
    query: Entity<InputState>,
    free_filter: bool,
    page: usize,
}

fn priorities() -> [(&'static str, &'static str); 4] {
    [
        ("fuzukue/auto-balanced", tr!("v3-router-balanced")),
        ("fuzukue/auto-cost", tr!("v3-router-cost")),
        ("fuzukue/auto-speed", tr!("v3-router-speed")),
        ("fuzukue/auto-quality", tr!("v3-router-quality")),
    ]
}

pub(super) fn priority_name(model: &str) -> Option<&'static str> {
    priorities()
        .into_iter()
        .find(|(id, _)| *id == model)
        .map(|(_, name)| name)
}

fn limit(input: &str) -> Result<Option<f64>> {
    let text = input.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let value = text.parse::<f64>()?;
    anyhow::ensure!(value.is_finite() && value > 0. && value <= 1e9);
    Ok(Some(value))
}

fn price(usd: f64) -> String {
    if usd == 0. {
        return "$0".into();
    }
    if usd.abs() < 0.000001 {
        return format!("${usd:e}");
    }
    format!("${usd:.6}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn matches(model: &RouterModel, query: &str, free: bool) -> bool {
    (!free || model.free)
        && (query.is_empty()
            || model.id.to_lowercase().contains(query)
            || model.name.to_lowercase().contains(query))
}

fn can_use_id(state: &RouterState, id: &str) -> bool {
    if id.is_empty() || id.contains("sk-or-") || AgentRun::external(id) {
        return false;
    }
    if state.free_only
        && priority_name(id).is_none()
        && !state.models.iter().any(|m| m.id == id && m.free)
    {
        return false;
    }
    AgentRun {
        model: format!("openrouter:{id}"),
        ..Default::default()
    }
    .validate()
    .is_ok()
}

// A remote server may return arbitrary text. Never echo its error, especially
// in response to a request carrying a credential.
fn problem(message: &str) -> &'static str {
    match message {
        "OpenRouter: forbidden" => tr!("v3-router-forbidden"),
        "OpenRouter: vault" => tr!("v3-router-unavailable"),
        "OpenRouter: invalid key" => tr!("v3-router-invalid"),
        "OpenRouter: environment" => tr!("v3-router-environment"),
        "OpenRouter: budget" => tr!("v3-router-invalid-limit"),
        "OpenRouter: catalog" => tr!("v3-router-no-catalog"),
        "OpenRouter: test" => tr!("v3-router-test-error"),
        "OpenRouter: stale" => tr!("v3-router-stale"),
        _ => tr!("v3-router-error"),
    }
}

impl Settings {
    fn new(scope: &Scope, target: Option<Target>, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(tr!("v3-router-search"))
                .validate(|text, _| !text.contains("sk-or-"))
        });
        cx.subscribe(&query, |s, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                s.page = 0;
                cx.notify();
            }
        })
        .detach();
        let secret = cx.new(|cx| {
            InputState::new(w, cx)
                .masked(true)
                .placeholder(tr!("v3-router-key-placeholder"))
                .validate(|text, _| text.len() <= 2048)
        });
        cx.subscribe(&secret, |s, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                s.removing = false;
                cx.notify();
            }
        })
        .detach();
        let mut budget = || {
            cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder(tr!("v3-router-unlimited"))
                    .validate(|text, _| text.len() <= 24 && !text.contains("sk-or-"))
            })
        };
        let mut settings = Self {
            endpoint: scope.endpoint.clone(),
            file: scope.file.clone(),
            demo: scope.demo,
            catalog: target.is_some(),
            target,
            state: RouterState::default(),
            ready: false,
            busy: false,
            notice: "",
            failed: false,
            secret,
            removing: false,
            monthly: budget(),
            chat: budget(),
            free_only: false,
            query,
            free_filter: false,
            page: 0,
        };
        settings.request(RouterAction::Status, w, cx);
        settings
    }

    fn can_manage(&self) -> bool {
        self.ready
            && self.state.can_manage
            && (roots::key(&self.endpoint).is_some() || self.endpoint.manages_workspaces())
    }

    fn switch_page(&mut self, catalog: bool, w: &mut Window, cx: &mut Context<Self>) {
        if w.has_marked_text(cx) || self.catalog == catalog {
            return;
        }
        self.catalog = catalog;
        self.removing = false;
        self.notice = "";
        // set_value also discards the input's undo/redo history.
        self.secret.update(cx, |e, cx| e.set_value("", w, cx));
        if self.ready && self.needs_catalog() {
            self.request(RouterAction::Refresh, w, cx);
        }
        cx.notify();
    }

    fn needs_catalog(&self) -> bool {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        self.catalog
            && self.can_manage()
            && (self.state.models.is_empty()
                || !(0..3600).contains(&now.saturating_sub(self.state.updated)))
            && !cfg!(feature = "headless-shot")
    }

    fn save_key(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy
            || !self.can_manage()
            || w.has_marked_text(cx)
            || !matches!(self.state.source.as_str(), "none" | "vault")
        {
            return;
        }
        let secret = self.secret.read(cx).value().trim().to_owned();
        self.secret.update(cx, |e, cx| e.set_value("", w, cx));
        if !secret.starts_with("sk-or-")
            || secret.len() <= 12
            || !secret.bytes().all(|b| b.is_ascii_graphic())
        {
            self.failed = true;
            self.notice = tr!("v3-router-invalid");
            cx.notify();
            return;
        }
        self.request(RouterAction::Save { secret }, w, cx);
    }

    fn save_policy(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Ok(monthly), Ok(chat)) = (
            limit(&self.monthly.read(cx).value()),
            limit(&self.chat.read(cx).value()),
        ) else {
            self.failed = true;
            self.notice = tr!("v3-router-invalid-limit");
            cx.notify();
            return;
        };
        self.request(
            RouterAction::Policy {
                monthly,
                chat,
                free_only: self.free_only,
            },
            w,
            cx,
        );
    }

    fn request(&mut self, action: RouterAction, w: &mut Window, cx: &mut Context<Self>) {
        let status = matches!(action, RouterAction::Status);
        let read = status || matches!(action, RouterAction::Refresh);
        if self.busy || (!status && (!self.can_manage() || w.has_marked_text(cx))) {
            return;
        }
        let success = match action {
            RouterAction::Status | RouterAction::Refresh => "",
            RouterAction::Test => tr!("v3-router-tested"),
            RouterAction::Save { .. } => tr!("v3-router-saved"),
            RouterAction::Delete => tr!("v3-router-deleted"),
            RouterAction::Policy { .. } => tr!("v3-router-policy-saved"),
        };
        let update_limits = status || matches!(action, RouterAction::Policy { .. });
        let endpoint = self.endpoint.clone();
        let file = self.file.clone();
        let key = roots::key(&endpoint).unwrap_or_default();
        let revision = if read {
            String::new()
        } else {
            self.state.revision.clone()
        };
        self.busy = true;
        self.removing = false;
        self.notice = "";
        cx.notify();
        cx.spawn_in(w, async move |panel, cx| {
            let result = smol::unblock(move || {
                let call = |action, revision| match endpoint.connection().call(Request::Router {
                    key: key.clone(),
                    file: file.clone(),
                    action,
                    revision,
                }) {
                    Ok(Reply::Router { state }) => Ok(*state),
                    Ok(_) => Err(tr!("v3-router-error")),
                    Err(err) => Err(problem(&err.to_string())),
                };
                match call(action, revision) {
                    Ok(state) => (Some(state), None),
                    // Never replay a write whose acknowledgement may have been lost.
                    Err(reason) if !read => {
                        (call(RouterAction::Status, String::new()).ok(), Some(reason))
                    }
                    Err(reason) => (None, Some(reason)),
                }
            })
            .await;
            let _ = panel.update_in(cx, |s, w, cx| {
                let (state, failure) = result;
                s.busy = false;
                s.failed = failure.is_some();
                s.notice = failure.unwrap_or(success);
                if let Some(state) = state {
                    // A key operation changes the revision too. Keep unsaved
                    // budget edits unless the actual server policy changed.
                    if update_limits
                        || s.state.monthly != state.monthly
                        || s.state.chat != state.chat
                        || s.state.free_only != state.free_only
                    {
                        for (input, value) in [(&s.monthly, state.monthly), (&s.chat, state.chat)] {
                            input.update(cx, |e, cx| {
                                e.set_value(
                                    value.map(|v| v.to_string()).unwrap_or_default(),
                                    w,
                                    cx,
                                );
                            });
                        }
                        s.free_only = state.free_only;
                    }
                    s.state = state;
                    s.ready = true;
                    if !s.can_manage() || !matches!(s.state.source.as_str(), "vault" | "none") {
                        s.secret.update(cx, |e, cx| e.set_value("", w, cx));
                    }
                    if status && s.needs_catalog() {
                        s.request(RouterAction::Refresh, w, cx);
                    }
                } else if status || !read {
                    s.ready = false;
                    s.state = RouterState::default();
                    s.secret.update(cx, |e, cx| e.set_value("", w, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose(&self, id: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some((panel, role)) = &self.target else {
            return;
        };
        if w.has_marked_text(cx) || !can_use_id(&self.state, id) {
            return;
        }
        let _ = panel.update(cx, |s, cx| s.pick(*role, Provider::OpenRouter, id, w, cx));
        w.close_dialog(cx);
    }
}

fn note(text: impl Into<String>) -> gpui_kit::Div {
    div()
        .text_size(px(13.))
        .text_color(rgb(MUTED))
        .whitespace_normal()
        .child(text.into())
}

fn metric(title: &'static str, amount: Option<f64>) -> impl IntoElement {
    v_flex()
        .rounded_md()
        .p_2()
        .bg(rgb(SOFT))
        .min_w_0()
        .flex_1()
        .child(note(title))
        .child(
            div()
                .font_semibold()
                .text_color(rgb(GREEN))
                .child(amount.map(price).unwrap_or_else(|| "—".to_owned())),
        )
}

impl Settings {
    fn connection(&self, cx: &Context<Self>) -> impl IntoElement {
        let source = self.state.source.as_str();
        let connected = matches!(source, "environment" | "vault");
        let manage = self.can_manage();
        let body = v_flex()
            .flex_none()
            .gap_3()
            .w_full()
            .when(self.state.shared, |d| {
                d.child(
                    div()
                        .bg(rgb(0xfff5de))
                        .p_2()
                        .rounded_md()
                        .child(note(tr!("v3-router-shared"))),
                )
            })
            .when(self.demo, |d| d.child(note(tr!("v3-router-demo"))))
            .when(!manage, |d| d.child(note(tr!("v3-router-forbidden"))));
        if !manage {
            return body;
        }
        body.child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(div().font_semibold().child(tr!("v3-router-key")))
                .child(note(match source {
                    "environment" => tr!("v3-router-env-label"),
                    "vault" => tr!("v3-router-vault-label"),
                    "unavailable" => tr!("v3-router-locked-label"),
                    _ => tr!("v3-router-missing"),
                }))
                .child(div().flex_1())
                .when(!self.removing, |row| {
                    row.child(
                        Button::new("router-keys-page")
                            .ghost()
                            .label(tr!("v3-router-keys-page"))
                            .on_click(|_, _, cx| {
                                cx.open_url("https://openrouter.ai/settings/keys")
                            }),
                    )
                })
                .when(connected, |row| {
                    row.child(
                        Button::new("router-test")
                            .label(tr!("v3-router-test"))
                            .disabled(
                                self.busy
                                    || self.removing
                                    || !self.secret.read(cx).value().is_empty(),
                            )
                            .on_click(
                                cx.listener(|s, _, w, cx| s.request(RouterAction::Test, w, cx)),
                            ),
                    )
                })
                .when(source == "vault" && !self.removing, |row| {
                    row.child(
                        Button::new("router-delete")
                            .ghost()
                            .label(tr!("v3-delete"))
                            .disabled(self.busy || !self.secret.read(cx).value().is_empty())
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.secret.update(cx, |e, cx| e.set_value("", w, cx));
                                s.removing = true;
                                cx.notify();
                            })),
                    )
                }),
        )
        .when(self.removing, |d| {
            d.child(
                h_flex()
                    .gap_2()
                    .child(note(tr!("v3-router-delete-prompt")).flex_1())
                    .child(
                        Button::new("router-delete-cancel")
                            .label(tr!("v3-cancel"))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.removing = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("router-delete-yes")
                            .danger()
                            .label(tr!("v3-router-delete"))
                            .on_click(
                                cx.listener(|s, _, w, cx| s.request(RouterAction::Delete, w, cx)),
                            ),
                    ),
            )
        })
        .when(source == "environment", |d| {
            d.child(note(tr!("v3-router-environment")))
        })
        .when(source == "unavailable", |d| {
            d.child(note(tr!("v3-router-unavailable")))
        })
        .when(matches!(source, "none" | "vault") && !self.removing, |d| {
            d.child(
                h_flex()
                    .gap_2()
                    .child(
                        div().min_w_0().flex_1().child(
                            Field::new(&self.secret)
                                .id("router-secret")
                                .disabled(self.busy)
                                .aria_label(tr!("v3-router-key")),
                        ),
                    )
                    .child(
                        Button::new("router-save-key")
                            .primary()
                            .label(if source == "vault" {
                                tr!("v3-router-replace")
                            } else {
                                tr!("v3-router-save")
                            })
                            .disabled(self.busy || self.secret.read(cx).value().trim().is_empty())
                            .on_click(cx.listener(|s, _, w, cx| s.save_key(w, cx))),
                    ),
            )
            .child(note(tr!("v3-router-vault-help")))
        })
        .when_some(self.state.account.as_ref(), |d, account| {
            d.child(
                h_flex()
                    .gap_2()
                    .child(metric(tr!("v3-router-balance"), account.balance))
                    .child(metric(tr!("v3-router-remaining"), account.remaining))
                    .child(metric(tr!("v3-router-month-usage"), account.monthly))
                    .child(metric(tr!("v3-router-usage"), Some(account.usage))),
            )
            .child(note(tr!("v3-router-account-help")))
        })
        .child(div().h(px(1.)).bg(rgb(0xdfe6e3)))
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(div().font_semibold().child(tr!("v3-router-limits")))
                .child(div().flex_1())
                .child(
                    Button::new("router-free-only")
                        .label(format!(
                            "{}{}",
                            if self.free_only { "✓ " } else { "" },
                            tr!("v3-router-free-only")
                        ))
                        .when(self.free_only, |b| b.primary())
                        .disabled(self.busy)
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.free_only = !s.free_only;
                            s.notice = "";
                            cx.notify();
                        })),
                ),
        )
        .child(
            h_flex()
                .gap_3()
                .child(self.limit_field(
                    &self.monthly,
                    tr!("v3-router-month-limit"),
                    self.state.month_spent,
                ))
                .when(!self.file.is_empty(), |row| {
                    row.child(self.limit_field(
                        &self.chat,
                        tr!("v3-router-chat-limit"),
                        self.state.chat_spent,
                    ))
                }),
        )
        .when(self.state.pending > 0., |d| {
            d.child(note(tr!(
                "v3-router-pending",
                amount = price(self.state.pending)
            )))
        })
        .when(self.state.estimated, |d| {
            d.child(note(tr!("v3-router-estimate")).text_color(rgb(ERROR)))
        })
        .child(
            h_flex()
                .gap_3()
                .child(note(tr!("v3-router-limit-help")).min_w_0().flex_1())
                .child(
                    Button::new("router-save-policy")
                        .primary()
                        .label(tr!("v3-router-save-policy"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|s, _, w, cx| s.save_policy(w, cx))),
                ),
        )
    }

    fn limit_field(
        &self,
        field: &Entity<InputState>,
        title: &'static str,
        amount: f64,
    ) -> impl IntoElement {
        v_flex()
            .gap_1()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .justify_between()
                    .child(div().text_sm().child(title))
                    .child(note(tr!("v3-router-spent", amount = price(amount)))),
            )
            .child(Field::new(field).aria_label(title).disabled(self.busy))
    }

    fn models(&self, cx: &Context<Self>) -> impl IntoElement {
        let query = self.query.read(cx).value();
        let user_id = query.trim();
        let filter = user_id.to_lowercase();
        let free = self.state.free_only || self.free_filter;
        let options: Vec<_> = self
            .state
            .models
            .iter()
            .filter(|m| matches(m, &filter, free))
            .collect();
        let pages = options.len().div_ceil(PAGE).max(1);
        let page = self.page.min(pages - 1);
        let mut body = v_flex()
            .w_full()
            .flex_none()
            .gap_2()
            .when(self.ready && self.state.shared, |d| {
                d.child(note(tr!("v3-router-shared")))
            })
            .when(!self.ready && !self.busy, |d| {
                d.child(note(tr!("v3-model-old")))
            })
            .when(
                self.can_manage() && !matches!(self.state.source.as_str(), "vault" | "environment"),
                |d| d.child(note(tr!("v3-router-setup-first")).text_color(rgb(ERROR))),
            );
        if let Some((_, role)) = &self.target {
            let mut presets = h_flex().gap_1().flex_wrap().child(
                div()
                    .font_semibold()
                    .mr_1()
                    .child(tr!("v3-router-auto", role = role.label())),
            );
            for (id, label) in priorities() {
                presets = presets.child(
                    Button::new(id)
                        .label(label)
                        .disabled(!self.ready || self.state.models.is_empty())
                        .on_click(cx.listener(move |s, _, w, cx| s.choose(id, w, cx))),
                );
            }
            body = body.child(presets).child(note(tr!("v3-router-auto-help")));
        } else {
            body = body.child(note(tr!("v3-router-browse")));
        }
        let id = user_id.to_owned();
        body = body
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Field::new(&self.query)
                                .id("router-search")
                                .aria_label(tr!("v3-router-search")),
                        ),
                    )
                    .when(self.target.is_some(), |r| {
                        r.child(
                            Button::new("router-use-id")
                                .label(tr!("v3-router-use-id"))
                                .disabled(!can_use_id(&self.state, &id) || self.busy)
                                .on_click(cx.listener(move |s, _, w, cx| s.choose(&id, w, cx))),
                        )
                    })
                    .child(
                        Button::new("router-filter")
                            .label(tr!("v3-router-filter"))
                            .when(free, |b| b.primary())
                            .disabled(self.state.free_only)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.free_filter = !s.free_filter;
                                s.page = 0;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("router-refresh")
                            .label(tr!("v3-dev-refresh"))
                            .disabled(self.busy || !self.can_manage())
                            .on_click(
                                cx.listener(|s, _, w, cx| s.request(RouterAction::Refresh, w, cx)),
                            ),
                    ),
            )
            .child(note(tr!("v3-router-prices")))
            .when(options.is_empty() && !self.busy, |d| {
                d.child(div().p_3().bg(rgb(SOFT)).rounded_md().child(note(
                    if !self.can_manage() && self.state.models.is_empty() {
                        tr!("v3-router-read-only")
                    } else if self.state.models.is_empty() {
                        tr!("v3-router-empty")
                    } else {
                        tr!("v3-router-no-match")
                    },
                )))
            });
        for model in options.iter().skip(page * PAGE).take(PAGE) {
            let id = model.id.clone();
            let cost = if model.free {
                tr!("v3-router-free").to_owned()
            } else {
                let mut amounts = format!("{}  /  {}", price(model.input), price(model.output));
                if model.request > 0. {
                    amounts.push_str(&tr!("v3-router-per-call", amount = price(model.request)));
                }
                amounts
            };
            body = body.child(
                h_flex()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .bg(rgb(0xf6f8f7))
                    .rounded_md()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .truncate()
                                    .child(model.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(MUTED))
                                    .truncate()
                                    .child(id.clone()),
                            ),
                    )
                    .child(
                        v_flex()
                            .items_end()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(rgb(GREEN))
                                    .child(cost),
                            )
                            .child(note(tr!("v3-router-context", tokens = model.context))),
                    )
                    .when(self.target.is_some(), |row| {
                        row.child(
                            Button::new(format!("router-pick-{id}"))
                                .label(tr!("v3-model-choose"))
                                .tooltip(id.clone())
                                .accessibility_label(format!("{} · {id}", tr!("v3-model-choose")))
                                .disabled(self.busy || !can_use_id(&self.state, &id))
                                .on_click(cx.listener(move |s, _, w, cx| s.choose(&id, w, cx))),
                        )
                    }),
            );
        }
        body.child(
            h_flex()
                .gap_2()
                .child(note(tr!("v3-router-count", count = options.len())))
                .child(div().flex_1())
                .when(pages > 1, |r| {
                    r.child(
                        Button::new("router-prev")
                            .label("‹")
                            .disabled(page == 0)
                            .accessibility_label(tr!("v3-router-prev"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.page = page.saturating_sub(1);
                                cx.notify();
                            })),
                    )
                    .child(note(format!("{} / {pages}", page + 1)))
                    .child(
                        Button::new("router-next")
                            .label("›")
                            .disabled(page + 1 >= pages)
                            .accessibility_label(tr!("v3-review-next"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.page = page + 1;
                                cx.notify();
                            })),
                    )
                }),
        )
    }
}

impl Render for Settings {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tabs = h_flex().gap_2().flex_wrap();
        for (catalog, title) in [
            (false, tr!("v3-router-connection")),
            (true, tr!("v3-router-models")),
        ] {
            tabs = tabs.child(
                Button::new(if catalog {
                    "router-models"
                } else {
                    "router-connection"
                })
                .label(title)
                .when(self.catalog == catalog, |b| b.primary())
                .on_click(cx.listener(move |s, _, w, cx| s.switch_page(catalog, w, cx))),
            );
        }
        let content = v_flex()
            .id(if self.catalog {
                "router-catalog"
            } else {
                "router-account"
            })
            .max_h((w.viewport_size().height - px(275.)).max(px(100.)))
            .overflow_y_scroll()
            .when(self.catalog, |d| d.child(self.models(cx)))
            .when(!self.catalog && self.ready, |d| {
                d.child(self.connection(cx))
            });
        v_flex()
            .gap_3()
            .child(
                tabs.child(div().flex_1())
                    .child(note(self.endpoint.address().to_string())),
            )
            .child(content)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        note(if self.busy {
                            tr!("v3-loading")
                        } else {
                            self.notice
                        })
                        .text_color(rgb(if self.failed && !self.busy {
                            ERROR
                        } else {
                            GREEN
                        }))
                        .min_w_0()
                        .flex_1(),
                    )
                    .when(!self.ready && !self.busy, |r| {
                        r.child(
                            Button::new("router-retry")
                                .label(tr!("v3-reload"))
                                .on_click(cx.listener(|s, _, w, cx| {
                                    s.request(RouterAction::Status, w, cx)
                                })),
                        )
                    })
                    .child(
                        Button::new("router-close")
                            .label(if self.target.is_some() {
                                tr!("v3-back")
                            } else {
                                tr!("v3-close")
                            })
                            .on_click(cx.listener(|s, _, w, cx| {
                                s.secret.update(cx, |e, cx| e.set_value("", w, cx));
                                w.close_dialog(cx)
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_ids_follow_the_persisted_free_policy_and_do_not_change_provider() {
        let state = RouterState {
            free_only: true,
            models: vec![
                RouterModel {
                    id: "org/tiny".into(),
                    name: "Tiny Model".into(),
                    free: true,
                    ..Default::default()
                },
                RouterModel {
                    id: "other/paid:free".into(),
                    name: "Paid".into(),
                    free: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert!(matches(&state.models[0], "tiny model", true));
        assert!(matches(&state.models[0], "org/", false));
        assert!(!matches(&state.models[1], "paid", true));
        assert!(can_use_id(&state, "org/tiny"));
        for id in ["unknown/model", "other/paid:free"] {
            assert!(!can_use_id(&state, id));
        }
        for (id, _) in priorities() {
            assert!(can_use_id(&state, id));
            assert_eq!(
                Provider::OpenRouter.model(id).unwrap(),
                format!("openrouter:{id}")
            );
        }
        let state = RouterState::default();
        assert!(can_use_id(&state, "example/model"));
        for id in [
            "",
            "/model",
            "provider/",
            "provider",
            "openrouter:provider/id",
            "claude:a/b",
            "sk-or-test/value",
        ] {
            assert!(!can_use_id(&state, id));
        }
    }

    #[test]
    fn amounts_remain_positive_and_sub_cent_values_are_visible() {
        assert_eq!(limit(" ").unwrap(), None);
        assert_eq!(limit(" 0.003 ").unwrap(), Some(0.003));
        for raw in ["NaN", "-1", "0", "inf", "1e999", "12,3"] {
            assert!(limit(raw).is_err());
        }
        assert_eq!(price(0.00001), "$0.00001");
        assert_ne!(price(0.00000005), "$0");
        assert_eq!(price(10.), "$10");
        assert_eq!(price(1.25), "$1.25");
    }

    #[test]
    fn remote_error_text_never_reaches_the_dialog() {
        assert_eq!(problem("OpenRouter: invalid key"), tr!("v3-router-invalid"));
        assert_eq!(
            problem("OpenRouter: invalid key: sk-or-secret"),
            tr!("v3-router-error")
        );
    }
}
