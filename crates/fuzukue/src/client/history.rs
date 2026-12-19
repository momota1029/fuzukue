use crate::sizes::touch_button;

use fuzukue_server_protocol::{HistoryCommit, Request, Response};
use gpui_kit::{
    component::{
        button::ButtonVariants as _,
        h_flex, v_flex, ActiveTheme as _,
    },
    div, list,
    prelude::*,
    px, AnyElement, Context, ListAlignment, ListState, WeakEntity,
};

use super::{wire, Client};

const GIT_PAGE: usize = 128;

pub(super) struct History {
    pub(super) git: ListState,
    commits: Vec<HistoryCommit>,
    loading: bool,
    more_commits: bool,
    pub(super) github: Option<String>,
}

impl History {
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn shot_count(&self) -> Option<usize> {
        (!self.loading).then_some(self.commits.len())
    }

    pub(super) fn new(view: WeakEntity<Client>) -> Self {
        let git = ListState::new(0, ListAlignment::Top, px(64.));
        git.set_scroll_handler(move |event, _, cx| {
            if event.visible_range.end + 16 >= event.count {
                let _ = view.update(cx, |view, cx| view.load_commits(false, cx));
            }
        });
        Self {
            git,
            commits: Vec::new(),
            loading: false,
            more_commits: false,
            github: None,
        }
    }

}

impl Client {
    pub(super) fn load_commits(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.desk_load_commits(refresh, cx);
    }

    pub(super) fn desk_load_commits(
        &mut self,
        refresh: bool,
        cx: &mut Context<Self>,
    ) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::Status;
        if self.history.loading {
            return Status::Busy;
        }
        if !refresh && !self.history.more_commits {
            return Status::OutOfRange;
        }
        self.history.loading = true;
        let skip = if refresh {
            0
        } else {
            self.history.commits.len()
        };
        let head = if refresh {
            None
        } else {
            self.history.commits.first().map(|row| row.hash.clone())
        };
        let address = self.address;
        cx.spawn(async move |view, cx| {
            let response = wire::command(address, &Request::ListGitHistory { skip, head }).await;
            let _ = view.update(cx, |view, cx| {
                view.history.loading = false;
                match response {
                    Ok(Response::GitHistory {
                        commits,
                        github_url,
                    }) => {
                        let history = &mut view.history;
                        history.github = github_url;
                        if refresh {
                            let added = history.commits.first().and_then(|previous| {
                                commits.iter().position(|row| row.hash == previous.hash)
                            });
                            if let Some(added) = added {
                                let at_top = history.git.logical_scroll_top().item_ix == 0;
                                history.git.splice_with_height_estimates(
                                    0..0,
                                    std::iter::repeat_n(crate::sizes::ROW_HEIGHT, added),
                                );
                                history
                                    .commits
                                    .splice(0..0, commits.into_iter().take(added));
                                if at_top {
                                    history.git.scroll_to(gpui_kit::ListOffset {
                                        item_ix: 0,
                                        offset_in_item: px(0.),
                                    });
                                }
                            } else {
                                history.more_commits = commits.len() == GIT_PAGE;
                                history
                                    .git
                                    .reset_with_uniform_height(commits.len(), crate::sizes::ROW_HEIGHT);
                                history.commits = commits;
                            }
                        } else {
                            history.more_commits = commits.len() == GIT_PAGE;
                            history.git.splice_with_height_estimates(
                                skip..skip,
                                std::iter::repeat_n(crate::sizes::ROW_HEIGHT, commits.len()),
                            );
                            history.commits.extend(commits);
                        }
                    }
                    _ => {
                        view.history.more_commits = false;
                        view.document_error =
                            Some(view.locale.text("fuzukue-client-git-unavailable").into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        Status::Queued
    }

    pub(super) fn history_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let view = cx.entity();
        let git = list(self.history.git.clone(), move |index, _, cx| {
            let client = view.read(cx);
            let Some(commit) = client.history.commits.get(index) else {
                return div().into_any_element();
            };
            let date = chrono::DateTime::from_timestamp(commit.timestamp, 0)
                .map(|time| {
                    time.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d")
                        .to_string()
                })
                .unwrap_or_default();
            div()
                .id(format!("git-history-row-{index}"))
                .flex()
                .items_center()
                .h(crate::sizes::ROW_HEIGHT)
                .min_w_0()
                .px_2()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(commit.hash.chars().take(7).collect::<String>()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .child(commit.subject.clone()),
                )
                .child(div().text_xs().text_color(muted).child(date))
                .into_any_element()
        });
        v_flex()
            .id("history-panel")
            .h_full()
            .min_h_0()
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        h_flex().justify_between().gap(crate::sizes::TARGET_GAP).px_2().py_1().text_sm()
                            .child(self.locale.text("fuzukue-client-git-history"))
                            .children(self.history.github.as_ref()
                                .filter(|url| url.starts_with("https://github.com/"))
                                .map(|url| {
                                    let url = url.clone();
                                    touch_button("github-open-repository").ghost()
                                        .label(self.locale.text("workbench-open-on-github"))
                                        .on_click(move |_, _, cx| cx.open_url(&url))
                                }))
                            .child(self.close_right_area_button("git-history-close", cx)),
                    )
                    .when(
                        self.history.commits.is_empty() && !self.history.loading,
                        |area| {
                            area.child(
                                div()
                                    .px_2()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(self.locale.text("fuzukue-client-git-empty")),
                            )
                        },
                    )
                    .child(
                        div()
                            .id("git-history-list")
                            .flex_1()
                            .min_h_0()
                            .child(git.size_full()),
                    ),
            )
            .into_any_element()
    }
}
