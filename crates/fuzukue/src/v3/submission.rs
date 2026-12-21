//! An explicit, local review. Only the submit button can start a GitHub write.
use super::{catalog::Origin, forge};
use crate::appearance::rgb;
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonCustomVariant, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        v_flex,
    },
    div,
    prelude::*,
    px, Context, Entity, EventEmitter, HighlightStyle, SharedString, StyledText, Window,
};
use similar::TextDiff;
use std::{ops::Range, time::Duration};

const INK: u32 = 0x203138;
const MUTED: u32 = 0x657876;
const GREEN: u32 = 0x126759;
const RULE: u32 = 0xe1e8e5;
const RED: u32 = 0xa2372b;

pub struct Close;
impl EventEmitter<Close> for Submission {}

enum Status {
    Ready,
    Sending,
    Sent(String),
    Failed(String),
}

/// Keep the reviewed source pinned even when the active app changes.
pub(super) struct Change {
    source: String,
    patch: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    problem: Option<&'static str>,
}

impl Change {
    pub(super) fn preview(&self) -> StyledText {
        StyledText::new(self.patch.clone()).with_highlights(self.highlights.clone())
    }

    pub(super) fn new(digest: &str, old: String, source: String) -> Self {
        let problem = if fuzukue_v3::stamp(&old) != digest {
            Some(tr!("v3-refresh-app"))
        } else if old == source {
            Some(tr!("v3-no-changes"))
        } else {
            None
        };
        let patch = TextDiff::configure()
            .timeout(Duration::from_millis(100))
            .diff_lines(&old, &source)
            .unified_diff()
            .context_radius(3)
            .to_string();
        let mut highlights = Vec::new();
        let mut offset = 0;
        for line in patch.split_inclusive('\n') {
            let start = offset;
            offset += line.len();
            let color = match line.as_bytes()[0] {
                b'+' => GREEN,
                b'-' => RED,
                b'@' => MUTED,
                _ => continue,
            };
            highlights.push((
                start..offset,
                HighlightStyle {
                    color: Some(rgb(color).into()),
                    ..Default::default()
                },
            ));
        }
        Self {
            source,
            patch: patch.into(),
            highlights,
            problem,
        }
    }
}

pub struct Submission {
    origin: Option<Origin>,
    change: Option<Change>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    status: Status,
}

fn problem(title: &str, body: &str) -> Option<&'static str> {
    if title.trim().is_empty() || body.trim().is_empty() {
        Some(tr!("v3-title-required"))
    } else if title.chars().count() > 128 || title.chars().any(char::is_control) {
        Some(tr!("v3-title-limit"))
    } else if body.len() > 60_000 {
        Some(tr!("v3-body-limit"))
    } else {
        None
    }
}

impl Submission {
    pub fn new(
        origin: Option<Origin>,
        change: Option<(String, String)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(w, cx).placeholder(tr!("v3-summary")));
        let body = cx.new(|cx| {
            TextareaState::new(w, cx).placeholder(if change.is_some() {
                tr!("v3-pr-description")
            } else {
                tr!("v3-issue-description")
            })
        });
        cx.subscribe(&title, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        cx.subscribe(&body, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        Self {
            change: change
                .zip(origin.as_ref())
                .map(|((old, source), base)| Change::new(&base.digest, old, source)),
            origin,
            title,
            body,
            status: Status::Ready,
        }
    }

    fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.status, Status::Ready | Status::Failed(_)) || w.has_marked_text(cx) {
            return;
        }
        let title = self.title.read(cx).value().to_string();
        let body = self.body.read(cx).value().to_string();
        if problem(&title, &body).is_some()
            || self.change.as_ref().is_some_and(|c| c.problem.is_some())
        {
            return;
        }
        let origin = self.origin.clone();
        let source = self.change.as_ref().map(|c| c.source.clone());
        self.status = Status::Sending;
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = smol::unblock(move || match (origin, source) {
                (Some(origin), Some(source)) => forge::draft(&origin, &source, &title, &body),
                (Some(origin), None) => forge::issue(&origin, &title, &body),
                (None, _) => forge::core_issue(&title, &body),
            })
            .await;
            let _ = view.update(cx, |this, cx| {
                this.status = match result {
                    Ok(url) => Status::Sent(url),
                    Err(error) => Status::Failed(format!("{error:#}")),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Submission {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draft = self.change.is_some();
        let sending = matches!(self.status, Status::Sending);
        let locked = sending || matches!(self.status, Status::Sent(_));
        let invalid = self
            .change
            .as_ref()
            .and_then(|c| c.problem)
            .or_else(|| problem(&self.title.read(cx).value(), &self.body.read(cx).value()));
        let (label, description) = if draft {
            (tr!("v3-create-pr"), tr!("v3-pr-warning"))
        } else {
            (tr!("v3-create-issue"), tr!("v3-issue-info"))
        };
        let (color, message) = match &self.status {
            Status::Ready => (MUTED, invalid.unwrap_or(tr!("v3-review")).to_string()),
            Status::Sending => (GREEN, tr!("v3-submitting").to_owned()),
            Status::Sent(url) => (GREEN, tr!("v3-created", url = url)),
            Status::Failed(error) => (RED, tr!("v3-submit-unconfirmed", error = error)),
        };
        let mut form = v_flex()
            .flex_none()
            .min_w_0()
            .gap(px(9.))
            .child(div().text_size(px(15.)).font_semibold().child(format!(
                "GitHub  /  {}",
                self.origin.as_ref().map_or(forge::CORE, |o| &o.slug)
            )))
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .whitespace_normal()
                    .child(description),
            )
            .when(draft, |form| {
                let origin = self.origin.as_ref().unwrap();
                let branch = origin
                    .fork
                    .as_ref()
                    .map(|fork| &fork.slug)
                    .unwrap_or(&origin.slug);
                form.child(
                    v_flex()
                        .gap_1()
                        .bg(rgb(0xf0f8f5))
                        .rounded_md()
                        .p_2()
                        .child(
                            div()
                                .whitespace_normal()
                                .child(tr!("v3-pr-branch", branch = branch)),
                        )
                        .child(div().whitespace_normal().child(tr!(
                            "v3-pr-target",
                            repo = origin.slug,
                            branch = origin.branch
                        ))),
                )
            })
            .child(div().mt(px(8.)).font_semibold().child(tr!("v3-title")))
            .child(
                Input::new(&self.title)
                    .id("v3-submit-title")
                    .aria_label(tr!("v3-title"))
                    .disabled(locked)
                    .h(px(36.)),
            )
            .child(div().mt(px(4.)).font_semibold().child(tr!("v3-body")))
            .child(
                div()
                    .id("v3-submit-body")
                    .h(px(if draft { 112. } else { 210. }))
                    .child(
                        Textarea::new(&self.body)
                            .aria_label(tr!("v3-body"))
                            .disabled(locked)
                            .h_full(),
                    ),
            );
        if let Some(change) = &self.change {
            let origin = self.origin.as_ref().unwrap();
            form = form
                .child(
                    div()
                        .mt(px(10.))
                        .font_semibold()
                        .child(tr!("v3-changes", path = origin.file)),
                )
                .child(div().text_color(rgb(MUTED)).whitespace_normal().child(tr!(
                    "v3-pr-base",
                    base = origin.branch,
                    sha = format!("{:.12}", origin.commit)
                )))
                .child(
                    div()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(RULE))
                        .p(px(12.))
                        .bg(rgb(0xf8faf9))
                        .whitespace_normal()
                        .line_height(px(20.))
                        .text_size(px(13.))
                        .child(change.preview()),
                );
        }
        let style = ButtonCustomVariant::new(cx)
            .color(rgb(GREEN).into())
            .foreground(rgb(0xffffff).into())
            .hover(rgb(0x0e584b).into())
            .active(rgb(0x08463b).into());
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(rgb(0xffffff))
            .text_color(rgb(INK))
            .text_size(px(14.))
            .line_height(px(22.))
            .child(
                h_flex()
                    .justify_between()
                    .flex_none()
                    .border_b_1()
                    .border_color(rgb(RULE))
                    .px(px(22.))
                    .py(px(14.))
                    .child(div().text_size(px(18.)).font_semibold().child(if draft {
                        tr!("v3-pr-review")
                    } else {
                        tr!("v3-issue-review")
                    }))
                    .child(
                        Button::new("v3-submit-close")
                            .ghost()
                            .label(tr!("v3-close"))
                            .disabled(sending)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !matches!(this.status, Status::Sending) {
                                    cx.emit(Close)
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .id("v3-submit-form")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(22.))
                    .child(form),
            )
            .child(
                h_flex()
                    .gap(px(16.))
                    .flex_none()
                    .border_t_1()
                    .border_color(rgb(RULE))
                    .px(px(22.))
                    .py(px(14.))
                    .child(
                        div()
                            .id("v3-submit-status")
                            .min_w_0()
                            .flex_1()
                            .max_h(px(100.))
                            .overflow_y_scroll()
                            .text_color(rgb(color))
                            .whitespace_normal()
                            .child(message),
                    )
                    .when(!matches!(self.status, Status::Sent(_)), |footer| {
                        footer.child(
                            Button::new("v3-submit-send")
                                .custom(style)
                                .label(label)
                                .accessibility_label(label)
                                .h(px(36.))
                                .disabled(locked || invalid.is_some())
                                .on_click(cx.listener(|this, _, w, cx| this.submit(w, cx))),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_both_fields_and_enforce_character_and_byte_limits() {
        assert!(problem("　", "a").is_some());
        assert!(problem("a", " \n").is_some());
        assert!(problem("two\nlines", "a").is_some());
        assert!(problem(&"文".repeat(129), "a").is_some());
        assert!(problem(&"文".repeat(128), &"字".repeat(20_000)).is_none());
        assert!(problem("a", &"字".repeat(20_001)).is_some());
    }

    #[test]
    fn diff_tracks_exact_source_and_rejects_wrong_base() {
        let old = "前\n共通\n";
        let source = "後\n共通\n";
        let digest = fuzukue_v3::stamp(old);
        let change = Change::new(&digest, old.into(), source.into());
        assert!(change.problem.is_none());
        assert_eq!(change.source, source);
        assert!(change.patch.contains("-前\n+後\n"));
        assert!(Change::new(&digest, old.into(), old.into())
            .problem
            .is_some());
        assert!(Change::new(&digest, "別".into(), source.into())
            .problem
            .is_some());
    }
}
