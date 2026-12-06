use fuzukue_server_protocol::{HistoryCommit, Request, Response};
use gpui_kit::{
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, ActiveTheme as _, Sizable as _,
    },
    div, list,
    prelude::*,
    px, AnyElement, Context, FollowMode, ListAlignment, ListState, WeakEntity,
};

use super::{wire, Client};

const GIT_PAGE: usize = 128;
const ROW_HEIGHT: f32 = 28.;

pub(super) struct History {
    pub(super) edits: ListState,
    pub(super) git: ListState,
    edit_count: usize,
    commits: Vec<HistoryCommit>,
    loading: bool,
    more_commits: bool,
    pub(super) github: Option<String>,
}

impl History {
    pub(super) fn new(view: WeakEntity<Client>) -> Self {
        let edits = ListState::new(0, ListAlignment::Bottom, px(64.));
        edits.set_follow_mode(FollowMode::Tail);
        let git = ListState::new(0, ListAlignment::Top, px(64.));
        git.set_scroll_handler(move |event, _, cx| {
            if event.visible_range.end + 16 >= event.count {
                let _ = view.update(cx, |view, cx| view.load_commits(false, cx));
            }
        });
        Self {
            edits,
            git,
            edit_count: 0,
            commits: Vec::new(),
            loading: false,
            more_commits: false,
            github: None,
        }
    }

    pub(super) fn reset_edits(&mut self) {
        self.edits.reset(0);
        self.edits.set_follow_mode(FollowMode::Tail);
        self.edit_count = 0;
    }

    pub(super) fn sync_edits(&mut self, count: usize) {
        if count < self.edit_count {
            self.reset_edits();
        }
        if count > self.edit_count {
            self.edits.splice_with_height_estimates(
                self.edit_count..self.edit_count,
                std::iter::repeat_n(px(ROW_HEIGHT), count - self.edit_count),
            );
            self.edit_count = count;
        }
    }
}

impl Client {
    pub(super) fn load_commits(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if self.history.loading || (!refresh && !self.history.more_commits) {
            return;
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
                                    std::iter::repeat_n(px(ROW_HEIGHT), added),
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
                                    .reset_with_uniform_height(commits.len(), px(ROW_HEIGHT));
                                history.commits = commits;
                            }
                        } else {
                            history.more_commits = commits.len() == GIT_PAGE;
                            history.git.splice_with_height_estimates(
                                skip..skip,
                                std::iter::repeat_n(px(ROW_HEIGHT), commits.len()),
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
    }

    pub(super) fn history_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let count = self
            .transcript
            .as_ref()
            .map_or(0, |transcript| transcript.file_edits.len());
        self.history.sync_edits(count);
        let view = cx.entity();
        let git_view = view.clone();
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let git = list(self.history.git.clone(), move |index, _, cx| {
            let client = git_view.read(cx);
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
                .h(px(ROW_HEIGHT))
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
        let edits = list(self.history.edits.clone(), move |index, _, cx| {
            let client = view.read(cx);
            let Some((job, path)) = client
                .transcript
                .as_ref()
                .and_then(|t| t.file_edits.get(index))
            else {
                return div().into_any_element();
            };
            div()
                .id(format!("file-edit-row-{index}"))
                .flex()
                .items_center()
                .h(px(ROW_HEIGHT))
                .min_w_0()
                .px_2()
                .gap_2()
                .child(
                    div().text_xs().text_color(muted).child(
                        job.trim_start_matches("job-")
                            .chars()
                            .take(8)
                            .collect::<String>(),
                    ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .child(path.clone()),
                )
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
                    .border_b_1()
                    .border_color(border)
                    .child(
                        h_flex().justify_between().gap_1().px_2().py_1().text_sm()
                            .child(self.locale.text("fuzukue-client-git-history"))
                            .children(self.history.github.as_ref()
                                .filter(|url| url.starts_with("https://github.com/"))
                                .map(|url| {
                                    let url = url.clone();
                                    Button::new("github-open-repository").ghost().xsmall()
                                        .label(self.locale.text("workbench-open-on-github"))
                                        .on_click(move |_, _, cx| cx.open_url(&url))
                                })),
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
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .text_sm()
                            .child(self.locale.text("fuzukue-client-file-history")),
                    )
                    .when(count == 0, |area| {
                        area.child(
                            div()
                                .px_2()
                                .text_xs()
                                .text_color(muted)
                                .child(self.locale.text("fuzukue-client-file-history-empty")),
                        )
                    })
                    .child(
                        div()
                            .id("file-edit-list")
                            .flex_1()
                            .min_h_0()
                            .child(edits.size_full()),
                    ),
            )
            .into_any_element()
    }
}
