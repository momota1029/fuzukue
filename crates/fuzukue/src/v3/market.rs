//! The public catalog supports a local copy or an explicitly confirmed personal fork.
use super::{catalog, forge::ForkPlan};
use crate::appearance::rgb;
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        input::{Editor, EditorState, Input, InputEvent, InputState},
        v_flex, Icon, Sizable as _,
    },
    div,
    prelude::*,
    px, Context, Entity, EventEmitter, Window,
};
use std::{path::PathBuf, sync::Arc};

const INK: u32 = 0x203138;
const MUTED: u32 = 0x657876;
const GREEN: u32 = 0x126759;
const SOFT: u32 = 0xe5f3ee;
const RULE: u32 = 0xe1e8e5;

pub enum Event {
    Close,
    Enabled(PathBuf),
}

impl EventEmitter<Event> for Market {}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Ready,
    Fetching,
    Inspecting,
    Reading,
    Enabling,
}

pub struct Market {
    profile: PathBuf,
    repo: Entity<InputState>,
    loaded: Option<String>,
    fork: Option<Arc<ForkPlan>>,
    files: Vec<String>,
    selected: Option<(Arc<catalog::Selection>, Entity<EditorState>)>,
    state: State,
    error: Option<String>,
}

impl Market {
    pub fn new(profile: PathBuf, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let repo = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder("owner/repo")
                .default_value(super::starter::UPSTREAM)
        });
        cx.subscribe(&repo, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.clear();
                cx.notify();
            }
        })
        .detach();
        Self {
            profile,
            repo,
            loaded: None,
            fork: None,
            files: Vec::new(),
            selected: None,
            state: State::Ready,
            error: None,
        }
    }

    fn clear(&mut self) {
        self.loaded = None;
        self.fork = None;
        self.files.clear();
        self.selected = None;
        self.error = None;
    }

    fn fetch(&mut self, fork: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.state != State::Ready || w.has_marked_text(cx) {
            return;
        }
        self.clear();
        let slug = self.repo.read(cx).value().trim().to_owned();
        if catalog::validate_slug(&slug).is_err() {
            self.error = Some(tr!("v3-repo-format").into());
            cx.notify();
            return;
        }
        self.state = if fork {
            State::Inspecting
        } else {
            State::Fetching
        };
        cx.notify();
        let profile = self.profile.clone();
        cx.spawn(async move |view, cx| {
            let (slug, result) = smol::unblock(move || {
                let result = if fork {
                    ForkPlan::inspect(&slug).map(|plan| (plan.files(), Some(Arc::new(plan))))
                } else {
                    catalog::fetch(&profile, &slug).map(|files| (files, None))
                };
                (slug, result)
            })
            .await;
            let _ = view.update(cx, |this, cx| {
                this.state = State::Ready;
                if this.repo.read(cx).value().trim() == slug {
                    match result {
                        Ok((files, plan)) => {
                            this.fork = plan;
                            this.loaded = Some(slug);
                            this.files = files;
                        }
                        Err(e) if fork => {
                            this.error = Some(tr!("v3-fork-error", e = format!("{e:#}")))
                        }
                        Err(_) => this.error = Some(tr!("v3-fetch-error").into()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(slug), Some(path)) = (self.loaded.clone(), self.files.get(index).cloned()) else {
            return;
        };
        if self.state != State::Ready || w.has_marked_text(cx) {
            return;
        }
        self.state = State::Reading;
        self.selected = None;
        self.error = None;
        cx.notify();
        let profile = self.profile.clone();
        let fork = self.fork.clone();
        cx.spawn_in(w, async move |view, cx| {
            let result = smol::unblock(move || match fork {
                Some(plan) => plan.preview(&path),
                None => catalog::preview(&profile, &slug, &path),
            })
            .await;
            let _ = view.update_in(cx, |this, w, cx| {
                this.state = State::Ready;
                match result {
                    Ok(app) if this.loaded.as_ref() == Some(&app.origin.slug) => {
                        let code = cx.new(|cx| {
                            EditorState::new(w, cx)
                                .soft_wrap(true)
                                .line_number(true)
                                .default_value(app.source.clone())
                        });
                        this.selected = Some((Arc::new(app), code));
                    }
                    Ok(_) => {}
                    Err(_) => this.error = Some(tr!("v3-file-error").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn enable(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some((selected, _)) = &self.selected else {
            return;
        };
        if self.state != State::Ready
            || w.has_marked_text(cx)
            || self.repo.read(cx).value().trim() != selected.origin.slug
        {
            return;
        }
        let selection = selected.clone();
        let profile = self.profile.clone();
        self.state = State::Enabling;
        self.error = None;
        cx.notify();
        let fork = self.fork.clone();
        cx.spawn(async move |view, cx| {
            let result = smol::unblock(move || match fork {
                Some(plan) => plan.enable(&profile, &selection),
                None => selection.enable(&profile),
            })
            .await;
            let _ = view.update(cx, |this, cx| match result {
                Ok(path) => cx.emit(Event::Enabled(path)),
                Err(error) => {
                    this.state = State::Ready;
                    if this.fork.is_some() {
                        this.clear();
                        this.error = Some(tr!("v3-enable-stopped", error = format!("{error:#}")));
                    } else {
                        this.error = Some(tr!("v3-enable-error").into());
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn status(&self) -> &'static str {
        match self.state {
            State::Fetching => tr!("v3-fetching"),
            State::Inspecting => tr!("v3-checking-fork"),
            State::Enabling if self.fork.is_some() => tr!("v3-saving-fork"),
            State::Reading => tr!("v3-opening-file"),
            State::Enabling => tr!("v3-saving-local"),
            State::Ready if self.selected.is_some() && self.fork.is_some() => {
                tr!("v3-review-fork")
            }
            State::Ready if self.selected.is_some() => {
                tr!("v3-enable-one")
            }
            State::Ready if self.loaded.is_some() && self.files.is_empty() => {
                tr!("v3-no-yu")
            }
            State::Ready if self.loaded.is_some() => {
                tr!("v3-review-file")
            }
            State::Ready => {
                tr!("v3-fetch-info")
            }
        }
    }
}

impl Render for Market {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.state != State::Ready;
        let enable_label = match &self.fork {
            Some(plan) if plan.existing() => tr!("v3-enable-existing"),
            Some(_) => tr!("v3-enable-fork"),
            None => tr!("v3-enable"),
        };
        let can_fetch = !busy && !self.repo.read(cx).value().trim().is_empty();
        let green = ButtonCustomVariant::new(cx)
            .color(rgb(GREEN).into())
            .foreground(rgb(0xffffff).into())
            .hover(rgb(0x0e584b).into())
            .active(rgb(0x08463b).into());
        let mut body = h_flex()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(RULE))
            .rounded(px(8.));
        if !self.files.is_empty() {
            let mut list = v_flex()
                .id("v3-market-files")
                .w(px(218.))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .p(px(10.))
                .gap(px(4.))
                .bg(rgb(0xf7f9f8))
                .border_r_1()
                .border_color(rgb(RULE))
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child(tr!("v3-file-total", count = self.files.len())),
                );
            for (index, file) in self.files.iter().enumerate() {
                let chosen = self
                    .selected
                    .as_ref()
                    .is_some_and(|(s, _)| s.origin.file == *file);
                list = list.child(
                    div()
                        .id(format!("v3-market-file-{index}"))
                        .w_full()
                        .flex_none()
                        .rounded_md()
                        .px_2()
                        .py_2()
                        .text_size(px(13.))
                        .whitespace_normal()
                        .child(file.clone())
                        .when(chosen, |d| {
                            d.bg(rgb(SOFT)).text_color(rgb(GREEN)).font_semibold()
                        })
                        .when(!busy, |d| d.cursor_pointer().hover(|s| s.bg(rgb(SOFT))))
                        .on_click(cx.listener(move |this, _, w, cx| this.select(index, w, cx))),
                );
            }
            body = body.child(list);
        }
        if let Some((app, code)) = &self.selected {
            let origin = &app.origin;
            body = body.child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .child(
                        v_flex()
                            .id("v3-market-filename")
                            .flex_none()
                            .p_3()
                            .gap_1()
                            .max_h(px(100.))
                            .overflow_y_scroll()
                            .border_b_1()
                            .border_color(rgb(RULE))
                            .child(
                                div()
                                    .whitespace_normal()
                                    .font_semibold()
                                    .child(origin.file.clone()),
                            )
                            .child(
                                div()
                                    .whitespace_normal()
                                    .text_size(px(12.))
                                    .text_color(rgb(MUTED))
                                    .child(format!("{}　·　{:.12}", origin.branch, origin.commit)),
                            ),
                    )
                    .child(
                        div()
                            .id("v3-market-preview")
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .child(
                                Editor::new(code)
                                    .aria_label(tr!("v3-source"))
                                    .readonly(true),
                            ),
                    ),
            );
        } else {
            let message = match self.state {
                State::Fetching => tr!("v3-fetching-repo"),
                State::Inspecting => tr!("v3-checking-target"),
                State::Reading => tr!("v3-reading-file"),
                _ if !self.files.is_empty() => tr!("v3-choose-app"),
                _ if self.loaded.is_some() => tr!("v3-app-missing"),
                _ => tr!("v3-add-github"),
            };
            body = body.child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        h_flex()
                            .size(px(52.))
                            .rounded_full()
                            .justify_center()
                            .bg(rgb(SOFT))
                            .text_color(rgb(GREEN))
                            .child(
                                Icon::default()
                                    .data(include_bytes!("../../assets/icons/folder-git.svg"))
                                    .with_size(px(24.)),
                            ),
                    )
                    .child(div().font_semibold().text_size(px(16.)).child(message))
                    .when(self.loaded.is_none() && !busy, |panel| {
                        panel.child(div().text_color(rgb(MUTED)).child(tr!("v3-select-app")))
                    }),
            );
        }
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(rgb(0xffffff))
            .text_color(rgb(INK))
            .text_size(px(14.))
            .line_height(px(22.))
            .child(
                h_flex()
                    .flex_none()
                    .justify_between()
                    .px(px(22.))
                    .py(px(14.))
                    .border_b_1()
                    .border_color(rgb(RULE))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_semibold()
                            .child(tr!("v3-add-app")),
                    )
                    .child(
                        Button::new("v3-market-close")
                            .ghost()
                            .label(tr!("v3-close"))
                            .disabled(self.state == State::Enabling)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.state != State::Enabling {
                                    cx.emit(Event::Close)
                                }
                            })),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .gap_3()
                    .p(px(22.))
                    .child(div().font_semibold().child(tr!("v3-public-repo")))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_2()
                            .child(div().text_color(rgb(MUTED)).child("github.com/"))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.repo)
                                        .id("v3-market-repo")
                                        .aria_label(tr!("v3-repository"))
                                        .disabled(busy)
                                        .h(px(36.)),
                                ),
                            )
                            .child(
                                Button::new("v3-market-fetch")
                                    .label(tr!("v3-fetch"))
                                    .h(px(36.))
                                    .disabled(!can_fetch)
                                    .on_click(
                                        cx.listener(|this, _, w, cx| this.fetch(false, w, cx)),
                                    ),
                            )
                            .child(
                                Button::new("v3-market-fork")
                                    .label(tr!("v3-check-fork"))
                                    .h(px(36.))
                                    .disabled(!can_fetch)
                                    .on_click(
                                        cx.listener(|this, _, w, cx| this.fetch(true, w, cx)),
                                    ),
                            ),
                    )
                    .when_some(self.fork.as_ref(), |pane, plan| {
                        let note = if plan.existing() {
                            tr!("v3-reuse-fork")
                        } else {
                            tr!("v3-enable-warning")
                        };
                        let target = tr!(
                            "v3-fork-target",
                            source = plan.upstream,
                            fork = plan.destination()
                        );
                        pane.child(
                            v_flex()
                                .flex_none()
                                .bg(rgb(SOFT))
                                .rounded_md()
                                .p_3()
                                .gap_1()
                                .child(
                                    div()
                                        .font_semibold()
                                        .whitespace_normal()
                                        .text_color(rgb(GREEN))
                                        .child(target),
                                )
                                .child(div().whitespace_normal().child(note))
                                .child(
                                    div()
                                        .whitespace_normal()
                                        .text_color(rgb(MUTED))
                                        .child(tr!("v3-app-version")),
                                ),
                        )
                    })
                    .child(body),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_3()
                    .px(px(22.))
                    .py(px(14.))
                    .border_t_1()
                    .border_color(rgb(RULE))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_color(rgb(if self.error.is_some() {
                                0xa2372b
                            } else {
                                MUTED
                            }))
                            .child(
                                self.error
                                    .clone()
                                    .unwrap_or_else(|| self.status().to_owned()),
                            ),
                    )
                    .child(
                        Button::new("v3-market-enable")
                            .custom(green)
                            .label(enable_label)
                            .h(px(36.))
                            .disabled(busy || self.selected.is_none())
                            .on_click(cx.listener(|this, _, w, cx| this.enable(w, cx))),
                    ),
            )
    }
}
