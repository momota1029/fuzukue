use fuzukue_i18n::{FluentArgs, Locale};
use fuzukue_server_protocol::{GitHubAccount, GitHubIssueLink, Request, Response, negotiation};
use gpui_kit::{
    ClipboardItem, Context, Entity, Render, Window,
    base::Disableable as _,
    component::{
        ActiveTheme as _, WindowExt as _,
        button::ButtonVariants as _,
        h_flex,
        input::{Input, InputState, TextareaState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use std::net::SocketAddr;

use super::{message, request, response_error, status_line};
use crate::{
    Client,
    sizes::{CONTROL_HEIGHT, touch_button, touch_textarea},
};

struct Report {
    address: SocketAddr,
    locale: Locale,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    repo: Option<String>,
    account: Option<GitHubAccount>,
    checking: bool,
    sending: bool,
    issue: Option<GitHubIssueLink>,
    error: Option<&'static str>,
}

impl Client {
    pub(in crate::github) fn open_report(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let locale = self.locale;
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(format!("{} ", locale.text("github-report-title-prefix")))
        });
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(5, 12)
                .default_value(template(locale))
        });
        let address = self.address;
        let form = cx.new(|cx| {
            let mut form = Report {
                address,
                locale,
                title,
                body,
                repo: None,
                account: None,
                checking: false,
                sending: false,
                issue: None,
                error: None,
            };
            form.check_account(cx);
            form
        });
        window.open_dialog(cx, move |dialog, _, cx| {
            let cancel = form.clone();
            let close = form.clone();
            let label = locale.text("fuzukue-client-close");
            dialog
                .w(px(640.))
                .close_button(false)
                .overlay_closable(false)
                .title(
                    h_flex()
                        .justify_between()
                        .gap_2()
                        .child(locale.text("github-report-menu"))
                        .child(
                            touch_button("close")
                                .ghost()
                                .icon(gpui_kit::component::IconName::Close)
                                .accessibility_label(label)
                                .tooltip(label)
                                .disabled(form.read(cx).sending)
                                .on_click(move |_, window, cx| {
                                    if !close.read(cx).sending {
                                        window.close_dialog(cx);
                                    }
                                }),
                        ),
                )
                .on_cancel(move |_, _, cx| !cancel.read(cx).sending)
                .on_ok(|_, _, _| false)
                .child(form.clone())
        });
    }
}

fn template(locale: Locale) -> String {
    let unknown = locale.text("github-report-unknown");
    let revision = env!("FUZUKUE_CLIENT_BUILD_ID");
    let mut args = FluentArgs::new();
    args.set("version", env!("CARGO_PKG_VERSION"));
    args.set(
        "revision",
        if revision.is_empty() {
            unknown
        } else {
            revision
        },
    );
    args.set("os", std::env::consts::OS);
    args.set("protocol", negotiation::CURRENT.to_string());
    args.set("kind", unknown);
    locale.format("github-report-template", &args)
}

impl Report {
    fn check_account(&mut self, cx: &mut Context<Self>) {
        self.checking = true;
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let result = request(address, &Request::GitHubStatus).await;
            let _ = view.update(cx, |form, cx| {
                form.checking = false;
                match result {
                    Ok(Response::GitHubStatus {
                        account,
                        report_repo,
                    }) => {
                        form.account = account;
                        form.repo = Some(report_repo);
                        form.error = None;
                    }
                    Ok(response) => form.error = Some(response_error(&response)),
                    Err(error) => form.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let (Some(account), Some(repo)) = (&self.account, &self.repo) else {
            return;
        };
        if self.sending || self.checking || self.issue.is_some() {
            return;
        }
        let title = self.title.read(cx).value().to_string();
        let body = self.body.read(cx).value().to_string();
        if title.trim().is_empty() || body.trim().is_empty() {
            self.error = Some("github-report-empty");
            cx.notify();
            return;
        }
        self.sending = true;
        self.error = None;
        let operation = Request::CreateGitHubReport {
            account_id: account.id,
            repo: repo.clone(),
            title,
            body,
        };
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let result = request(address, &operation).await;
            let _ = view.update(cx, |form, cx| {
                form.sending = false;
                match result {
                    Ok(Response::GitHubReportCreated { issue }) => form.issue = Some(issue),
                    Ok(response) => {
                        let error = response_error(&response);
                        if error == "github-report-account-changed" {
                            form.account = None;
                        }
                        form.error = Some(error);
                    }
                    Err(error) => form.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_browser(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = &self.repo else { return };
        let title = self.title.read(cx).value();
        let body = self.body.read(cx).value();
        let Ok(mut url) = url::Url::parse(&format!("https://github.com/{repo}/issues/new")) else {
            return;
        };
        url.query_pairs_mut()
            .append_pair("title", &title)
            .append_pair("body", &body);
        if url.as_str().len() > 7500 {
            url.set_query(None);
            url.query_pairs_mut().append_pair("title", &title);
            if url.as_str().len() > 7500 {
                url.set_query(None);
            }
            self.error = Some("github-report-long-body");
            cx.notify();
        }
        cx.open_url(url.as_str());
    }
}

impl Render for Report {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        let title_label = locale.text("github-report-title");
        let body_label = locale.text("github-report-body");
        let mut form = v_flex().id("github-report-dialog").w_full().gap_3();
        if let Some(issue) = &self.issue {
            let url = issue.url();
            return form
                .child(locale.text("github-report-sent"))
                .child(
                    touch_button("github-report-created")
                        .ghost()
                        .label(url.clone())
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
                .into_any_element();
        }
        form = form
            .children(self.repo.as_ref().map(|repo| {
                div()
                    .text_sm()
                    .child(message(locale, "github-report-repo", "repo", repo))
            }))
            .child(div().text_sm().child(if self.checking {
                locale.text("github-report-loading").to_owned()
            } else {
                self.account.as_ref().map_or_else(
                    || locale.text("github-v2-auth-cli").into(),
                    |account| message(locale, "github-report-connected", "login", &account.login),
                )
            }))
            .child(status_line(locale, "github-report-preview"))
            .child(
                v_flex().gap_1().child(title_label).child(
                    div().id("github-report-title-input").child(
                        Input::new(&self.title)
                            .h(CONTROL_HEIGHT)
                            .aria_label(title_label)
                            .disabled(self.sending),
                    ),
                ),
            )
            .child(
                v_flex().gap_1().child(body_label).child(
                    div()
                        .id("github-report-body-input")
                        .child(touch_textarea(&self.body, body_label).disabled(self.sending)),
                ),
            )
            .children(self.error.map(|error| {
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(locale.text(error))
            }));
        // The actions stay outside the scrolling form so Send is always
        // reachable without scrolling past a long report body.
        let actions = h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(self.account.is_some().then(|| {
                        touch_button("github-report-send")
                            .primary()
                            .label(locale.text(if self.sending {
                                "github-report-sending"
                            } else {
                                "github-report-send"
                            }))
                            .disabled(self.sending || self.checking)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
                    }))
                    .children((self.account.is_none() && !self.checking).then(|| {
                        touch_button("github-report-refresh")
                            .label(locale.text("github-auth-retry"))
                            .on_click(cx.listener(|this, _, _, cx| this.check_account(cx)))
                    }))
                    .children((self.account.is_none() && self.repo.is_some()).then(|| {
                        touch_button("github-report-browser")
                            .label(locale.text("github-report-browser"))
                            .on_click(cx.listener(|this, _, _, cx| this.open_browser(cx)))
                    }))
                    .children((self.error == Some("github-report-long-body")).then(|| {
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                touch_button("github-report-copy-title")
                                    .label(locale.text("github-report-copy-title"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            this.title.read(cx).value().to_string(),
                                        ));
                                    })),
                            )
                            .child(
                                touch_button("github-report-copy-body")
                                    .label(locale.text("github-report-copy-body"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            this.body.read(cx).value().to_string(),
                                        ));
                                    })),
                            )
                    }));
        v_flex()
            .w_full()
            .gap_3()
            .child(
                div()
                    .id("github-report-scroll")
                    .w_full()
                    .max_h(window.viewport_size().height * 0.72 - CONTROL_HEIGHT)
                    .overflow_y_scrollbar()
                    .child(form),
            )
            .child(actions)
            .into_any_element()
    }
}
