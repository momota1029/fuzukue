use super::*;
use crate::sizes::touch_button;
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex, ActiveTheme as _, Icon,
    },
    div, px, AnyElement,
};

impl Client {
    // The footer remains available even when no linked text is visible or
    // every passage has disappeared from the current edition.
    pub(crate) fn questions_button(
        &self,
        document: &Document,
        viewer: &Entity<Viewer>,
        cx: &Context<Self>,
    ) -> Option<Button> {
        let state = self.manuscript_comments.get(&document.id)?;
        let link = state.links().last()?;
        let manuscript = viewer.read(cx).comment_manuscript(cx)?;
        let title = self.locale.text("research-manuscript-links");
        let key = link.draft.id.clone();
        let id = document.id.clone();
        Some(
            touch_button("manuscript-questions")
                .ghost()
                .flex_none()
                .icon(Icon::default().data(include_bytes!("../../../assets/icons/book-open.svg")))
                .label(state.links().len().to_string())
                .disabled(manuscript.is_composing() || state.sending)
                .tooltip(title)
                .accessibility_label(title)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.inspect_question(&id, &key, window, cx)
                })),
        )
    }

    pub(super) fn question_inspector(
        &self,
        document: &Document,
        viewer: &Entity<Viewer>,
        state: &Comments,
        link: &Link,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let muted = cx.theme().muted_foreground;
        let source = viewer.read(cx);
        let manuscript = source.comment_manuscript(cx).unwrap();
        let selection = manuscript.selection().range();
        let key = &link.draft.id;
        let thread = link.thread();
        let position = state.pinned_position(source, key, link.anchor(), cx);
        let linked = self.research.linked(thread, key);
        let status = if state.sending {
            "research-updating"
        } else if !link.confirmed && linked.status != "research-unsupported" {
            "research-save-unknown"
        } else {
            linked.status
        };
        let mut detail = v_flex()
            .id(format!("question-inspector-{key}"))
            .max_h(px(280.))
            .overflow_y_scroll()
            .gap_1()
            .line_height(px(21.))
            .child(div().text_color(muted).whitespace_normal().child(format!(
                "{} · {}",
                l.text("research-chat"),
                self.research_destination(thread)
            )))
            .child(self.identity_button("inspector",thread,cx))
            .children(self.identity_label("inspector",thread,cx))
            .child(
                div().font_semibold().whitespace_normal().child(
                    linked
                        .question
                        .filter(|_| link.confirmed)
                        .map_or(&link.draft.note, |q| &q.content.text)
                        .clone(),
                ),
            )
            .child(
                div()
                    .pl_2()
                    .border_l_2()
                    .border_color(cx.theme().border)
                    .text_color(muted)
                    .whitespace_normal()
                    .child(link.draft.anchor.quote()),
            )
            .when(link.unsaved, |col| {
                col.child(
                    div()
                        .text_color(muted)
                        .child(l.text("research-manuscript-working")),
                )
            })
            .when(link.attachment.is_some(), |col| {
                col.child(div().text_color(muted).whitespace_normal().child(format!(
                    "{} · {}",
                    l.text("research-manuscript-attached"),
                    link.anchor().quote()
                )))
            })
            .children(
                position
                    .label(l)
                    .map(|label| div().id("question-stale").font_semibold().child(label)),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(div().font_semibold().child(l.text(status)))
                    .when(linked.question.is_some_and(|q| q.content.archived), |row| {
                        row.child(l.text("research-archive"))
                    })
                    .when(
                        linked
                            .question
                            .is_some_and(|q| q.latest_cursor > q.content.reviewed_through),
                        |row| row.child(l.text("research-unseen")),
                    ),
            );
        if let Some(post) = linked.pending.filter(|p| p.manuscript && !state.sending) {
            let label = if post.accepted.is_some() {
                "research-accepted"
            } else {
                "research-uncertain"
            };
            if label != status {
                detail = detail.child(div().font_semibold().child(l.text(label)));
            }
            detail = detail.child(
                div()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(l.text("research-manuscript-recover")),
            );
        }
        if let Some(q) = linked.question.filter(|_| link.confirmed) {
            detail = detail.children(self.source_links("manuscript", thread, q, None, cx));
        }
        if let Some(brief) = linked.brief.filter(|_| link.confirmed) {
            detail = detail.child(div().whitespace_normal().child(brief.to_owned()));
        }
        let disabled = state.sending || manuscript.is_composing();
        let mut actions = h_flex().gap_1().flex_wrap();
        if state.links().len() > 1 {
            let links = state.links();
            let i = links.iter().position(|l| l.draft.id == *key).unwrap();
            let next = links[(i + 1) % links.len()].draft.id.clone();
            let id = document.id.clone();
            actions = actions.child(
                touch_button("question-next")
                    .ghost()
                    .label(format!(
                        "{}  {}/{}",
                        l.text("research-manuscript-next"),
                        i + 1,
                        links.len()
                    ))
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.inspect_question(&id, &next, window, cx)
                    })),
            );
        }
        if !link.confirmed {
            let id = document.id.clone();
            let key = key.clone();
            actions = actions.child(
                touch_button("question-retry")
                    .outline()
                    .label(l.text("research-manuscript-retry"))
                    .disabled(
                        disabled
                            || linked.status == "research-unsupported"
                            || !self.threads.iter().any(|t| t.id == thread),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pin_question(&id, &key, true, None, window, cx)
                    })),
            );
        } else if position != Position::Current {
            let id = document.id.clone();
            let key = key.clone();
            actions = actions.child(
                touch_button("question-attach")
                    .outline()
                    .label(l.text("editor-comment-reattach"))
                    .disabled(
                        disabled || selection.start == selection.end || source.rename_pending(),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.attach_question(&id, &key, window, cx)
                    })),
            );
        } else {
            let source = viewer.clone();
            let anchor = link.anchor().clone();
            actions = actions.child(
                touch_button("question-jump")
                    .ghost()
                    .label(l.text("editor-comment-jump"))
                    .disabled(disabled)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        source.update(cx, |v, cx| v.jump_to_question(&anchor, window, cx));
                    })),
            );
        }
        if link.confirmed
            && linked.question.is_some_and(|q| link.unsent(q))
            && linked
                .pending
                .is_none_or(|p| p.manuscript && p.accepted.is_none())
            && link.attachment.is_none()
        {
            actions = actions.child(self.ask_button(
                document,
                key,
                linked.pending.is_some(),
                disabled
                    || position != Position::Current
                    || source.saving()
                    || source.rename_pending()
                    || !self.threads.iter().any(|t| t.id == thread),
                cx,
            ));
        }
        let target = thread.to_owned();
        actions = actions.child(
            touch_button("question-refresh")
                .ghost()
                .icon(Icon::default().data(include_bytes!("../../../assets/icons/rotate-ccw.svg")))
                .tooltip(l.text("research-refresh"))
                .accessibility_label(l.text("research-refresh"))
                .disabled(disabled)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.load_threads(None, window, cx);
                    this.refresh_linked_questions(target.clone(), cx)
                })),
        );
        if let Some((cursor, result)) = linked.result.filter(|_| link.confirmed) {
            let result = result.to_owned();
            let target = thread.to_owned();
            actions = actions.child(
                touch_button("question-result")
                    .outline()
                    .label(l.text("research-result"))
                    .disabled(disabled || !self.tabs_available())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_research_link(&target, cursor, Some(result.clone()), window, cx)
                    })),
            );
        }
        let target = thread.to_owned();
        let key = key.clone();
        actions = actions.child(
            touch_button("question-open")
                .outline()
                .label(l.text("research-open"))
                .disabled(disabled || !self.tabs_available())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_linked_question(&target, &key, window, cx)
                })),
        );
        v_flex()
            .gap_1()
            .child(detail)
            .child(actions)
            .into_any_element()
    }

    pub(crate) fn question_passage(
        &self,
        thread: &str,
        id: &str,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        // Resolve only against a currently open editable manuscript, never
        // by reading a path or displaying cached text for a closed document.
        let (tab, state, link) = self.tabs.iter().find_map(|tab| {
            let document = tab.document.as_ref()?;
            let state = self.manuscript_comments.get(&document.id)?;
            let book = state
                .book
                .as_ref()
                .filter(|b| b.locator == document.locator)?;
            let link = book
                .links
                .iter()
                .find(|link| link.thread() == thread && link.draft.id == id)?;
            Some((tab, state, link))
        })?;
        let viewer = tab.viewer.as_ref()?.clone();
        viewer.read(cx).comment_manuscript(cx)?;
        let position = state.pinned_position(viewer.read(cx), id, link.anchor(), cx);
        let l = self.locale;
        let anchor = link.anchor().clone();
        let target = tab.opening.target.clone();
        let document = tab.document.as_ref()?.id.clone();
        let thread = thread.to_owned();
        let question = id.to_owned();
        Some(
            v_flex()
                .gap_1()
                .pl_2()
                .border_l_2()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(if link.unsaved {
                            l.text("research-manuscript-working")
                        } else {
                            l.text("research-manuscript-quote")
                        }),
                )
                .child(div().whitespace_normal().child(link.draft.anchor.quote()))
                .when(link.attachment.is_some(), |col| {
                    col.child(div().whitespace_normal().child(format!(
                        "{} · {}",
                        l.text("research-manuscript-attached"),
                        anchor.quote()
                    )))
                })
                .children(position.label(l))
                .child(
                    h_flex().child(
                        touch_button(format!("research-passage-{id}"))
                            .ghost()
                            .disabled(!self.tabs_available())
                            .label(l.text(if position == Position::Current {
                                "editor-comment-jump"
                            } else {
                                "research-manuscript-inspect"
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if !this.tabs_available() || window.has_marked_text(cx) {
                                    return;
                                }
                                let Some(index) = this.tab_index(&target) else {
                                    return;
                                };
                                if this.tabs[index].viewer.as_ref() != Some(&viewer) {
                                    return;
                                }
                                this.focus_tab(index, window, cx);
                                this.reveal_question_when_ready(
                                    &document, &thread, &question, window, cx,
                                );
                            })),
                    ),
                )
                .into_any_element(),
        )
    }
}
