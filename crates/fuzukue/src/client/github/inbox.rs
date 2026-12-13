use std::{net::SocketAddr, time::Duration};

use fuzukue_i18n::Locale;
use fuzukue_server_protocol::{GitHubInboxItem, Request, Response};
use gpui_kit::{
    AsyncWindowContext, Context, Render, WeakEntity, Window,
    base::{Disableable as _, StyledExt as _},
    component::{
        ActiveTheme as _, WindowExt as _, button::ButtonVariants as _, h_flex,
        scroll::ScrollableElement as _, v_flex,
    },
    div,
    prelude::*,
    px,
};

use super::{issues::comment_heading, literal_text, request, response_error};
use crate::{
    Client, RightArea,
    sizes::{dialog_title, touch_button},
};

impl Client {
    pub(crate) fn watch_github_inbox(&mut self, cx: &mut Context<Self>) {
        self.github.inbox_task = (self.right_area == Some(RightArea::Inbox)).then(|| {
            cx.spawn(async move |view, cx| {
                loop {
                    smol::Timer::after(Duration::from_secs(10)).await;
                    let running = view
                        .update(cx, |client, cx| {
                            if client.right_area != Some(RightArea::Inbox) {
                                return false;
                            }
                            if let Some(thread) = client.selected.clone() {
                                client.refresh_github_inbox(&thread, cx);
                            }
                            true
                        })
                        .unwrap_or(false);
                    if !running {
                        break;
                    }
                }
            })
        });
    }

    pub(crate) fn refresh_github_inbox(&mut self, thread: &str, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.get_mut(thread) else {
            return;
        };
        draft.attachments.github_inbox_request += 1;
        let sequence = draft.attachments.github_inbox_request;
        let address = self.address;
        let thread = thread.to_owned();
        cx.spawn(async move |view, cx| {
            let operation = Request::ListGitHubInbox {
                thread_id: thread.clone(),
            };
            if let Ok(Response::GitHubInbox { items }) =
                super::wire::command(address, &operation).await
            {
                let _ = view.update(cx, |client, cx| {
                    let Some(draft) = client.drafts.get_mut(&thread) else {
                        return;
                    };
                    if draft.attachments.github_inbox_request == sequence
                        && draft.attachments.github_inbox != items
                    {
                        draft.attachments.github_inbox = items;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn github_inbox_rows(
        &self,
        items: &[GitHubInboxItem],
        cx: &Context<Self>,
    ) -> Vec<impl IntoElement> {
        let locale = self.locale;
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        items
            .iter()
            .map(|item| {
                let item = item.clone();
                let issue = format!("{} #{}", item.issue.repo, item.issue.number);
                let opening = item.issue_title.is_some();
                let review_key = if opening {
                    "github-v2-review-issue"
                } else {
                    "github-v2-review"
                };
                let author = comment_heading(&item.comment);
                let preview = item
                    .comment
                    .body
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or_default();
                let excerpt = if let Some((at, _)) = preview.char_indices().nth(120) {
                    format!("{}…", &preview[..at])
                } else {
                    preview.to_owned()
                };
                v_flex()
                    .min_w_0()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .child(if opening {
                        let url = item.issue.url();
                        touch_button(format!("github-inbox-link-{}", item.comment.id))
                            .ghost()
                            .label(issue)
                            .tooltip(url.clone())
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .into_any_element()
                    } else {
                        div().text_sm().font_semibold().child(issue).into_any_element()
                    })
                    .children(
                        item.issue_title
                            .clone()
                            .map(|title| div().text_sm().font_semibold().child(title)),
                    )
                    .child(div().text_xs().text_color(muted).child(author))
                    .child(div().text_sm().child(excerpt))
                    .child(
                        touch_button(format!("github-inbox-review-{opening}-{}", item.comment.id))
                            .ghost()
                            .label(locale.text(review_key))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(thread) = this.selected.clone() {
                                    this.review_github_comment(thread, item.clone(), window, cx);
                                }
                            })),
                    )
            })
            .collect()
    }

    fn review_github_comment(
        &self,
        thread: String,
        item: GitHubInboxItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let locale = self.locale;
        let view = cx.weak_entity();
        let address = self.address;
        let review_key = if item.issue_title.is_some() {
            "github-v2-review-issue"
        } else {
            "github-v2-review"
        };
        let review = cx.new(|_| Review {
            address,
            item,
            thread,
            view,
            locale,
            pending: false,
            error: None,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .w(px(580.))
                .close_button(false)
                .overlay_closable(false)
                .title(dialog_title(
                    locale.text(review_key),
                    locale.text("fuzukue-client-close"),
                ))
                .on_ok(|_, _, _| false)
                .child(review.clone())
        });
    }
}

struct Review {
    address: SocketAddr,
    thread: String,
    item: GitHubInboxItem,
    view: WeakEntity<Client>,
    locale: Locale,
    pending: bool,
    error: Option<&'static str>,
}

impl Review {
    fn forward(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        let address = self.address;
        let thread = self.thread.clone();
        let comment_id = self.item.comment.id;
        let opening = self.item.issue_title.is_some();
        let operation = if opening {
            Request::ForwardGitHubIssue {
                thread_id: thread.clone(),
                issue_id: comment_id,
            }
        } else {
            Request::ForwardGitHubComment {
                thread_id: thread.clone(),
                comment_id,
            }
        };
        let review = cx.weak_entity();
        window
            .spawn(cx, async move |cx: &mut AsyncWindowContext| {
                let result = request(address, &operation).await;
                let _ = cx.update(|window, cx| {
                    review.update(cx, |this, cx| {
                        this.pending = false;
                        match result {
                            Ok(Response::ExternalEventAccepted { thread_id })
                                if thread_id == thread =>
                            {
                                let _ = this.view.update(cx, |client, cx| {
                                    if let Some(draft) = client.drafts.get_mut(&thread) {
                                        draft.attachments.github_inbox.retain(|item| {
                                            item.comment.id != comment_id
                                                || item.issue_title.is_some() != opening
                                        });
                                        client.refresh_github_inbox(&thread, cx);
                                    }
                                });
                                window.close_dialog(cx);
                            }
                            Ok(response) => this.error = Some(response_error(&response)),
                            Err(error) => this.error = Some(error),
                        }
                        cx.notify();
                    })
                });
            })
            .detach();
        cx.notify();
    }
}

impl Render for Review {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = self.locale;
        let muted = cx.theme().muted_foreground;
        let url = self.item.issue.url();
        let opening = self.item.issue_title.is_some();
        let comment_url = if opening {
            url
        } else {
            format!("{url}#issuecomment-{}", self.item.comment.id)
        };
        div()
            .id("github-inbox-comment")
            .w_full()
            .max_h(window.viewport_size().height * 0.72)
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(div().font_semibold().child(format!(
                        "{} #{}",
                        self.item.issue.repo, self.item.issue.number
                    )))
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(comment_heading(&self.item.comment)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(locale.text(if opening {
                                "github-v2-untrusted-issue"
                            } else {
                                "github-v2-untrusted"
                            })),
                    )
                    .children(self.item.issue_title.as_deref().map(literal_text))
                    .child(literal_text(&self.item.comment.body))
                    .children(self.error.map(|error| {
                        div()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(locale.text(error))
                    }))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                touch_button("github-inbox-forward")
                                    .primary()
                                    .disabled(self.pending)
                                    .label(locale.text("github-v2-forward"))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.forward(window, cx)),
                                    ),
                            )
                            .child(
                                touch_button("github-inbox-browser")
                                    .ghost()
                                    .label(locale.text("workbench-open-on-github"))
                                    .on_click(move |_, _, cx| cx.open_url(&comment_url)),
                            ),
                    ),
            )
    }
}
