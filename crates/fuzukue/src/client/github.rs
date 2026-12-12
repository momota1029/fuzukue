mod inbox;
mod issues;
mod report;

pub(super) use issues::comment_heading;

use std::{io::Read as _, net::SocketAddr, sync::Arc, time::Duration};

use fuzukue_i18n::{FluentArgs, Locale};
use fuzukue_server_protocol::{GitHubAccount, Request, Response};
use gpui_kit::{
    Anchor, AnyElement, App, Context, RenderImage, RenderOnce, Task, Window,
    base::{Disableable as _, Selectable, StyledExt as _},
    component::{
        Icon,
        button::{Button, ButtonVariants as _},
        popover::Popover,
        v_flex,
    },
    div, img,
    prelude::*,
    px,
};

use super::{Client, sizes::touch_button, wire};

#[derive(Default)]
pub(super) struct GitHubUi {
    account: Option<GitHubAccount>,
    account_error: Option<&'static str>,
    avatar: Option<Arc<RenderImage>>,
    account_task: Option<Task<()>>,
    inbox_task: Option<Task<()>>,
}

#[derive(IntoElement)]
struct AccountButton {
    button: Button,
    avatar: Option<Arc<RenderImage>>,
}

impl Selectable for AccountButton {
    fn selected(mut self, selected: bool) -> Self {
        self.button = self.button.selected(selected);
        self
    }

    fn is_selected(&self) -> bool {
        self.button.is_selected()
    }
}

impl RenderOnce for AccountButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .relative()
            .child(self.button)
            .children(self.avatar.map(|avatar| {
                div()
                    .absolute()
                    .top(px(10.))
                    .left(px(10.))
                    .size(px(24.))
                    .rounded_full()
                    .overflow_hidden()
                    .child(img(avatar).size_full().rounded_full())
            }))
    }
}

impl Client {
    pub(super) fn github_account(&self, cx: &Context<Self>) -> Popover {
        let locale = self.locale;
        let view = cx.weak_entity();
        let load = view.clone();
        let label = locale.text("fuzukue-client-github-account");
        let button = touch_button("title-github")
            .ghost()
            .rounded_full()
            .tooltip(label)
            .accessibility_label(label)
            .when(self.github.avatar.is_none(), |button| {
                button.icon(Icon::default().path("icons/github.svg"))
            });
        Popover::new("title-github-account")
            .anchor(Anchor::TopRight)
            .trigger(AccountButton {
                button,
                avatar: self.github.avatar.clone(),
            })
            .on_open_change(move |open, _, cx| {
                if *open {
                    let _ = load.update(cx, |this, cx| this.refresh_github_account(cx));
                }
            })
            .content(move |_, _, cx| {
                let popup = cx.weak_entity();
                let Ok(content) = view.update(cx, |this, cx| {
                    let report = cx.weak_entity();
                    let issues = report.clone();
                    let report_popup = popup.clone();
                    let issues_popup = popup.clone();
                    v_flex()
                        .id("github-account-menu")
                        .w(px(250.))
                        .gap_2()
                        .child(div().text_sm().font_semibold().child(label))
                        .child(div().text_sm().child(this.github_account_status()))
                        .child(
                            touch_button("github-report-menu")
                                .ghost()
                                .label(locale.text("github-report-menu"))
                                .on_click(move |_, window, cx| {
                                    let _ = report_popup
                                        .update(cx, |menu, cx| menu.dismiss(window, cx));
                                    let _ =
                                        report.update(cx, |this, cx| this.open_report(window, cx));
                                }),
                        )
                        .child(
                            touch_button("github-issue-threads")
                                .ghost()
                                .label(locale.text("github-v2-issues"))
                                .disabled(this.selected.is_none())
                                .on_click(move |_, window, cx| {
                                    let _ = issues_popup
                                        .update(cx, |menu, cx| menu.dismiss(window, cx));
                                    let _ = issues.update(cx, |this, cx| {
                                        if let Some(thread) = this.selected.clone() {
                                            this.open_issue_threads(thread, None, window, cx);
                                        }
                                    });
                                }),
                        )
                        .child(
                            touch_button("github-profile-settings")
                                .ghost()
                                .label(locale.text("fuzukue-client-github-profile-settings"))
                                .on_click(move |_, window, cx| {
                                    let _ = popup.update(cx, |menu, cx| menu.dismiss(window, cx));
                                    cx.open_url("https://github.com/settings/profile");
                                }),
                        )
                        .into_any_element()
                }) else {
                    return div().into_any_element();
                };
                content
            })
    }

    pub(super) fn refresh_github_account(&mut self, cx: &mut Context<Self>) {
        if self.github.account_task.is_some() {
            return;
        }
        let address = self.address;
        self.github.account_task = Some(cx.spawn(async move |view, cx| {
            let status = request(address, &Request::GitHubStatus).await;
            let avatar_id = view
                .update(cx, |this, cx| {
                    let previous = this.github.account.as_ref().map(|account| account.id);
                    let (account, error) = match status {
                        Ok(Response::GitHubStatus { account, .. }) => (account, None),
                        Ok(response) => (None, Some(response_error(&response))),
                        Err(error) => (None, Some(error)),
                    };
                    let id = account.as_ref().map(|account| account.id);
                    this.github.account = account;
                    this.github.account_error = error;
                    if id != previous {
                        this.github.avatar = None;
                    }
                    cx.notify();
                    id.filter(|id| *id > 0 && this.github.avatar.is_none())
                })
                .ok()
                .flatten();
            let avatar = if let Some(id) = avatar_id {
                smol::unblock(move || load_avatar(id)).await
            } else {
                None
            };
            let _ = view.update(cx, |this, cx| {
                if this.github.account.as_ref().map(|account| account.id) == avatar_id
                    && avatar.is_some()
                {
                    this.github.avatar = avatar;
                }
                this.github.account_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn github_account_status(&self) -> String {
        if let Some(account) = &self.github.account {
            message(
                self.locale,
                "github-report-connected",
                "login",
                &account.login,
            )
        } else if let Some(error) = self.github.account_error {
            self.locale.text(error).into()
        } else if self.github.account_task.is_some() {
            self.locale.text("github-report-loading").into()
        } else {
            self.locale.text("github-v2-auth-cli").into()
        }
    }
}

fn load_avatar(id: u64) -> Option<Arc<RenderImage>> {
    let response = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(4))
        .redirects(0)
        .build()
        .get(&format!(
            "https://avatars.githubusercontent.com/u/{id}?s=64"
        ))
        .call()
        .ok()?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(256 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(256);
    limits.max_image_height = Some(256);
    limits.max_alloc = Some(1024 * 1024);
    reader.limits(limits);
    Some(super::image_render::from_rgba(
        reader.decode().ok()?.into_rgba8(),
    ))
}

async fn request(address: SocketAddr, request: &Request) -> Result<Response, &'static str> {
    let mut connection = wire::Connection::open(address, request)
        .await
        .map_err(|_| "github-report-offline")?;
    smol::future::race(
        async {
            connection
                .receive()
                .await
                .map_err(|_| "github-report-offline")
        },
        async {
            smol::Timer::after(Duration::from_secs(65)).await;
            Err("github-report-offline")
        },
    )
    .await
}

fn response_error(response: &Response) -> &'static str {
    match response {
        Response::Error { code, .. } => match code.as_str() {
            "invalid_request" => "github-report-disabled",
            "github_repo_denied" => "github-v2-repo-denied",
            "github_account_changed" => "github-report-account-changed",
            "github_disconnected" => "github-v2-auth-cli",
            "github_reference" => "github-v2-reference-error",
            "github_empty" => "github-v2-empty",
            "not_found" => "github-v2-missing",
            _ => "github-v2-failed",
        },
        _ => "github-report-response-error",
    }
}

fn message(locale: Locale, key: &str, variable: &'static str, value: &str) -> String {
    let mut args = FluentArgs::new();
    args.set(variable, value);
    locale.format(key, &args)
}

fn status_line(locale: Locale, status: &'static str) -> AnyElement {
    div()
        .text_sm()
        .child(locale.text(status))
        .into_any_element()
}

fn literal_text(text: &str) -> AnyElement {
    div()
        .min_w_0()
        .text_sm()
        .child(text.to_owned())
        .into_any_element()
}
