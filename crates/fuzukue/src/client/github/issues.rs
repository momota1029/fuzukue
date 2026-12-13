use std::net::SocketAddr;

use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{
    GitHubAccount, GitHubComment, GitHubIssue, GitHubIssueLink, Request, Response,
};
use gpui_kit::{
    AnyElement, AsyncWindowContext, Context, Entity, Focusable as _, Render, Window,
    base::{Disableable as _, StyledExt as _},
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

use super::{literal_text, message, request, response_error, status_line};
use crate::{
    Client,
    sizes::{CONTROL_HEIGHT, dialog_title, touch_button, touch_textarea},
};

struct IssueThreads {
    address: SocketAddr,
    locale: Locale,
    thread: String,
    reference: Entity<InputState>,
    reply: Entity<TextareaState>,
    links: Vec<GitHubIssueLink>,
    account_id: Option<u64>,
    repositories: Vec<String>,
    enabled: Vec<String>,
    detail: Option<Detail>,
    reply_open: bool,
    pending: bool,
    posted: bool,
    error: Option<&'static str>,
}

struct Detail {
    issue: GitHubIssue,
    comments: Vec<GitHubComment>,
    account: GitHubAccount,
}

impl Client {
    pub(in crate::github) fn open_issue_threads(
        &self,
        thread: String,
        link: Option<GitHubIssueLink>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let locale = self.locale;
        let reference = cx
            .new(|cx| InputState::new(window, cx).placeholder(locale.text("github-v2-reference")));
        let reply = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 5));
        let address = self.address;
        let view = cx.new(|cx| {
            let mut state = IssueThreads {
                address,
                locale,
                thread: thread.clone(),
                reference,
                reply,
                links: Vec::new(),
                account_id: self.github.account.as_ref().map(|a| a.id),
                repositories: Vec::new(),
                enabled: Vec::new(),
                detail: None,
                reply_open: false,
                pending: false,
                posted: false,
                error: None,
            };
            let operation = match link {
                Some(link) => Request::GetGitHubIssue {
                    thread_id: thread,
                    link,
                },
                None => Request::ListGitHubIssues { thread_id: thread },
            };
            state.send(operation, window, cx);
            state
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .w(px(680.))
                .close_button(false)
                .title(dialog_title(
                    locale.text("github-v2-issues"),
                    locale.text("fuzukue-client-close"),
                ))
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
    }
}

impl IssueThreads {
    fn send(&mut self, operation: Request, window: &Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        let address = self.address;
        window
            .spawn(cx, {
                let view = cx.weak_entity();
                async move |cx: &mut AsyncWindowContext| {
                    let result = request(address, &operation).await;
                    let _ = cx.update(|window, cx| {
                        view.update(cx, |this, cx| {
                            this.pending = false;
                            match result {
                                Ok(Response::GitHubIssues {
                                    links,
                                    repositories,
                                    enabled,
                                }) => {
                                    this.repositories = repositories;
                                    this.enabled = enabled;
                                    this.links = links;
                                    this.detail = None;
                                }
                                Ok(Response::GitHubIssue {
                                    issue,
                                    comments,
                                    account,
                                }) => {
                                    if this
                                        .detail
                                        .as_ref()
                                        .is_none_or(|detail| detail.issue.link != issue.link)
                                    {
                                        this.reply_open = false;
                                        this.posted = false;
                                        this.reply.update(cx, |input, cx| {
                                            input.set_value("", window, cx);
                                        });
                                    }
                                    this.detail = Some(Detail {
                                        issue,
                                        comments,
                                        account,
                                    });
                                }
                                Ok(Response::GitHubReplyPosted { comment }) => {
                                    if let Some(detail) = &mut this.detail {
                                        detail.comments.push(comment);
                                    }
                                    this.reply.update(cx, |input, cx| {
                                        input.set_value("", window, cx);
                                    });
                                    this.reply_open = false;
                                    this.posted = true;
                                }
                                Ok(response) => this.error = Some(response_error(&response)),
                                Err(error) => this.error = Some(error),
                            }
                            cx.notify();
                        })
                    });
                }
            })
            .detach();
        cx.notify();
    }

    fn render_detail(&self, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let locale = self.locale;
        let url = detail.issue.link.url();
        let number = detail.issue.link.number;
        let link = detail.issue.link.clone();
        let account_id = detail.account.id;
        let reply_label = locale.text("github-reply");
        let state = locale.text(if detail.issue.closed {
            "github-closed"
        } else {
            "github-open"
        });
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        v_flex()
            .id("github-issue-detail")
            .gap_3()
            .min_w_0()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        touch_button("github-issue-back")
                            .ghost()
                            .label(locale.text("github-v2-back"))
                            .disabled(self.pending)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.send(
                                    Request::ListGitHubIssues {
                                        thread_id: this.thread.clone(),
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        touch_button("github-issue-refresh")
                            .ghost()
                            .label(locale.text("github-v2-refresh"))
                            .disabled(self.pending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.send(
                                    Request::GetGitHubIssue {
                                        thread_id: this.thread.clone(),
                                        link: link.clone(),
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        touch_button("github-issue-browser")
                            .ghost()
                            .label(locale.text("workbench-open-on-github"))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            )
            .child(
                div()
                    .text_xl()
                    .font_semibold()
                    .child(format!("#{number} {}", detail.issue.title)),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(format!("{state} · @{}", detail.issue.author)),
            )
            .children((!detail.issue.labels.is_empty()).then(|| {
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(detail.issue.labels.join(" · "))
            }))
            .child(literal_text(&detail.issue.body))
            .children(detail.comments.iter().map(|comment| {
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(comment_heading(comment)),
                    )
                    .child(literal_text(&comment.body))
            }))
            .children(
                self.posted
                    .then(|| status_line(locale, "github-reply-posted")),
            )
            .children((!self.reply_open).then(|| {
                touch_button("github-open-reply")
                    .outline()
                    .label(reply_label)
                    .disabled(self.pending)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.posted = false;
                        this.reply_open = true;
                        let reply = this.reply.clone();
                        window.defer(cx, move |window, cx| {
                            reply.focus_handle(cx).focus(window, cx)
                        });
                        cx.notify();
                    }))
            }))
            .children(self.reply_open.then(|| {
                let link = detail.issue.link.clone();
                let sender = message(
                    locale,
                    "github-report-connected",
                    "login",
                    &detail.account.login,
                );
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(sender))
                    .child(
                        div()
                            .id("github-reply-box")
                            .child(touch_textarea(&self.reply, reply_label).disabled(self.pending)),
                    )
                    .child(
                        touch_button("github-send-reply")
                            .primary()
                            .label(if self.pending {
                                locale.text("github-posting")
                            } else {
                                reply_label
                            })
                            .disabled(self.pending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let body = this.reply.read(cx).value().to_string();
                                if body.trim().is_empty() {
                                    this.error = Some("github-v2-empty");
                                    cx.notify();
                                } else {
                                    this.send(
                                        Request::ReplyToGitHubIssue {
                                            thread_id: this.thread.clone(),
                                            link: link.clone(),
                                            account_id,
                                            body,
                                        },
                                        window,
                                        cx,
                                    );
                                }
                            })),
                    )
            }))
            .into_any_element()
    }

    fn render_links(&self, cx: &mut Context<Self>) -> AnyElement {
        let locale = self.locale;
        let label = locale.text("github-v2-reference");
        v_flex()
            .id("github-issue-links")
            .children(self.repositories.iter().map(|repo| {
                let enabled = self.enabled.contains(repo);
                let repo = repo.clone();
                let label = locale.text(if enabled {
                    "github-v2-disable"
                } else {
                    "github-v2-enable"
                });
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(div().text_sm().child(repo.clone()))
                    .when(enabled, |row| {
                        row.child(
                            div()
                                .font_semibold()
                                .child(locale.text("github-v2-enabled")),
                        )
                    })
                    .child(
                        touch_button(format!("github-intake-{repo}"))
                            .ghost()
                            .label(label)
                            .disabled(self.pending || (!enabled && self.account_id.is_none()))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.send(
                                    Request::SetGitHubIntake {
                                        thread_id: this.thread.clone(),
                                        repo: repo.clone(),
                                        account_id: if enabled { None } else { this.account_id },
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    )
            }))
            .gap_3()
            .child(
                v_flex().gap_1().child(label).child(
                    Input::new(&self.reference)
                        .h(CONTROL_HEIGHT)
                        .aria_label(label)
                        .disabled(self.pending),
                ),
            )
            .child(
                touch_button("github-link")
                    .primary()
                    .label(locale.text("github-link"))
                    .disabled(self.pending)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let reference = this.reference.read(cx).value().to_string();
                        this.send(
                            Request::LinkGitHubIssue {
                                thread_id: this.thread.clone(),
                                reference,
                            },
                            window,
                            cx,
                        );
                    })),
            )
            .children(
                (self.links.is_empty() && !self.pending)
                    .then(|| status_line(locale, "github-v2-no-links")),
            )
            .children(self.links.iter().map(|link| {
                let open = link.clone();
                let unlink = link.clone();
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        touch_button(format!("github-issue-{}-{}", link.repo, link.number))
                            .ghost()
                            .label(format!("{} #{}", link.repo, link.number))
                            .disabled(self.pending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.send(
                                    Request::GetGitHubIssue {
                                        thread_id: this.thread.clone(),
                                        link: open.clone(),
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        touch_button(format!("github-unlink-{}-{}", link.repo, link.number))
                            .ghost()
                            .label(locale.text("github-unlink"))
                            .disabled(self.pending)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.send(
                                    Request::UnlinkGitHubIssue {
                                        thread_id: this.thread.clone(),
                                        link: unlink.clone(),
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    )
            }))
            .into_any_element()
    }
}

impl Render for IssueThreads {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.detail {
            Some(detail) => self.render_detail(detail, cx),
            None => self.render_links(cx),
        };
        div()
            .id("github-issue-scroll")
            .w_full()
            .max_h(window.viewport_size().height * 0.72)
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .gap_2()
                    .w_full()
                    .children(self.error.map(|error| {
                        div()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(self.locale.text(error))
                    }))
                    .children(
                        (self.pending && self.detail.is_none())
                            .then(|| status_line(self.locale, "github-report-loading")),
                    )
                    .child(content),
            )
    }
}

pub(crate) fn comment_heading(comment: &GitHubComment) -> String {
    if comment.author.is_empty() {
        comment.created_at.clone()
    } else {
        format!("@{} · {}", comment.author, comment.created_at)
    }
}
