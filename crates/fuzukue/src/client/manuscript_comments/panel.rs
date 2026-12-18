use super::*;
use crate::sizes::{touch_button, touch_textarea};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex, ActiveTheme as _, Icon,
    },
    div, px, AnyElement,
};
use std::collections::BTreeMap;

impl Client {
    pub(crate) fn comments_button(
        &self,
        document: &Document,
        viewer: &Entity<Viewer>,
        cx: &Context<Self>,
    ) -> Option<Button> {
        let state = self.manuscript_comments.get(&document.id)?;
        viewer.read(cx).comment_manuscript(cx)?;
        let id = document.id.clone();
        let count = state.book.as_ref().map_or(0, |b| b.entries.len());
        let label = format!("{} ({count})", self.locale.text("editor-reader-comments"));
        Some(
            touch_button("manuscript-comments")
                .ghost()
                .flex_none()
                .icon(
                    Icon::default()
                        .data(include_bytes!("../../../assets/icons/message-square.svg")),
                )
                .when(count != 0, |button| button.label(count.to_string()))
                .tooltip(label.clone())
                .accessibility_label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(state) = this.manuscript_comments.get_mut(&id) {
                        if state.review.is_some() || state.sending {
                            return;
                        }
                        state.open = true;
                        state.inspecting = None;
                        state.notice = None;
                        this.load_threads(None, window, cx);
                        cx.notify();
                    }
                })),
        )
    }

    fn destination(&self, thread: Option<&str>) -> String {
        let Some(thread) = thread else {
            return self.locale.text("editor-comment-unbound").into();
        };
        format!("{} · {}", self.locale.text("editor-comment-destination"), self.research_destination(thread))
    }

    pub(crate) fn comment_panel(
        &self,
        document: &Document,
        viewer: &Entity<Viewer>,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let state = self
            .manuscript_comments
            .get(&document.id)
            .filter(|s| s.open)?;
        let manuscript = viewer.read(cx).comment_manuscript(cx)?;
        let locale = self.locale;
        let id = document.id.clone();
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let mut panel = v_flex()
            .id("manuscript-comment-panel")
            .w_full()
            .flex_shrink_0()
            .bg(cx.theme().background)
            .border_t_1()
            .border_color(border)
            .px_3()
            .pb_2()
            .gap_1()
            .text_sm();
        if let Some(review) = &state.review {
            return Some(
                panel
                    .child(self.handoff_preview(review, state, cx))
                    .into_any_element(),
            );
        }
        let count = state.book.as_ref().map_or(0, |b| b.entries.len());
        let mut heading =
            h_flex()
                .w_full()
                .gap_2()
                .min_h(px(42.))
                .child(div().font_semibold().child(if state.editing() {
                    locale.text("editor-comment-draft").to_owned()
                } else if state.inspecting.is_some() {
                    locale.text("research-manuscript-links").to_owned()
                } else {
                    format!("{} · {count}", locale.text("editor-reader-comments"))
                }));
        if state.editing.is_none() {
            heading = heading.child(div().flex_1());
            if state.inspecting.is_some() {
                let back = id.clone();
                heading = heading.child(
                    touch_button("question-back")
                        .ghost()
                        .label(locale.text("editor-reader-comments"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let state = this.manuscript_comments.get_mut(&back).unwrap();
                            state.inspecting = None;
                            state.notice = None;
                            cx.notify();
                        })),
                );
            } else if let Some(link) = state.links().last() {
                let key = link.draft.id.clone();
                let target = id.clone();
                heading = heading.child(
                    touch_button("question-list")
                        .ghost()
                        .label(format!(
                            "{} · {}",
                            locale.text("research-manuscript-links"),
                            state.links().len()
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.inspect_question(&target, &key, window, cx)
                        })),
                );
            }
            heading = heading.child(
                touch_button("comment-close")
                    .ghost()
                    .label(locale.text("editor-reader-close-comments"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let state = this.manuscript_comments.get_mut(&id).unwrap();
                        if window.has_marked_text(cx) {
                            return;
                        }
                        state.open = false;
                        state.inspecting = None;
                        state.choosing = false;
                        if let Some(Ok(viewer)) = this.active_document() {
                            if let Some(focus) = viewer.read(cx).tab_focus(cx) {
                                focus.focus(window, cx);
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        panel = panel.child(heading);
        if let Some(notice) = state
            .notice
            .filter(|key| *key != "research-save-unknown" || state.inspecting.is_none())
        {
            panel = panel.child(div().child(locale.text(notice)));
        }
        let Some(book) = &state.book else {
            return Some(
                panel
                    .child(locale.text("editor-comment-read-error"))
                    .into_any_element(),
            );
        };
        if let Some(link) = state
            .links()
            .iter()
            .find(|l| Some(&l.draft.id) == state.inspecting.as_ref())
        {
            return Some(
                panel
                    .child(self.question_inspector(document, viewer, state, link, cx))
                    .into_any_element(),
            );
        }
        if let Some(edit) = &state.editing {
            let disabled = edit.input.read(cx).value().trim().is_empty();
            let draft = &edit.draft;
            let position = state.pinned_position(viewer.read(cx), &draft.id, &draft.anchor, cx);
            let target = document.id.clone();
            let key = draft.id.clone();
            let available = self
                .threads
                .iter()
                .any(|t| Some(&t.id) == draft.thread.as_ref());
            let dirty = viewer.read(cx).has_unsaved_changes(cx);
            let choose = if draft.thread.is_none() {
                let choices = self.research_choices();
                let client = cx.weak_entity();
                let id = document.id.clone();
                let draft_id = draft.id.clone();
                Some(
                    touch_button("question-choose")
                        .outline()
                        .label(locale.text("editor-comment-choose"))
                        .dropdown_menu_with_anchor(
                            gpui_kit::Anchor::TopLeft,
                            move |mut menu, _, _| {
                                for (thread, name) in &choices {
                                    let name = name.clone();
                                    let thread = thread.clone();
                                    let client = client.clone();
                                    let id = id.clone();
                                    let key = draft_id.clone();
                                    menu =
                                        menu.item(
                                            PopupMenuItem::element(move |_, _| {
                                                h_flex()
                                                    .min_h(px(44.))
                                                    .child(div().truncate().child(name.clone()))
                                            })
                                            .on_click(move |_, window, cx| {
                                                let _ = client.update(cx, |this, cx| {
                                                    if let Some(edit) = this
                                                        .manuscript_comments
                                                        .get_mut(&id)
                                                        .and_then(|s| s.editing.as_mut())
                                                        .filter(|e| e.draft.id == key)
                                                    {
                                                        edit.draft.thread = Some(thread.clone());
                                                        edit.input
                                                            .read(cx)
                                                            .focus_handle(cx)
                                                            .focus(window, cx);
                                                        cx.notify();
                                                    }
                                                });
                                            }),
                                        );
                                }
                                menu
                            },
                        ),
                )
            } else {
                None
            };
            return Some(
                panel
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(div().min_w_0().text_color(muted).whitespace_normal().child(
                                draft.thread.as_deref().map_or_else(
                                    || locale.text("editor-comment-unbound").to_owned(),
                                    |thread| {
                                        format!(
                                            "{} · {}",
                                            locale.text("research-chat"),
                                            self.research_destination(thread)
                                        )
                                    },
                                ),
                            ))
                            .children(draft.thread.as_deref().map(|id|self.identity_button("comment",id,cx)))
                            .children(draft.thread.as_deref().and_then(|id|self.identity_label("comment",id,cx)))
                            .children(choose),
                    )
                    .child(
                        div()
                            .text_color(muted)
                            .whitespace_normal()
                            .child(locale.text(if self.research.supported == Some(false) {
                                "research-unsupported"
                            } else if draft.thread.is_some() && !available {
                                "editor-comment-unavailable"
                            } else if dirty {
                                "research-manuscript-dirty"
                            } else {
                                "research-manuscript-scope"
                            })),
                    )
                    .children(position.label(locale))
                    .child(
                        div()
                            .id("comment-quote")
                            .max_h(px(120.))
                            .line_height(px(20.))
                            .overflow_y_scroll()
                            .pl_2()
                            .border_l_2()
                            .border_color(cx.theme().primary)
                            .whitespace_normal()
                            .child(draft.anchor.quote()),
                    )
                    .child(
                        div()
                            .id("comment-input")
                            .border_1()
                            .border_color(border)
                            .rounded_md()
                            .px_2()
                            .child(touch_textarea(
                                &edit.input,
                                locale.text("editor-comment-placeholder"),
                            )),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .flex_wrap()
                            .gap_2()
                            .when(position != Position::Current, |row| {
                                let id = document.id.clone();
                                let key = draft.id.clone();
                                let range = manuscript.selection().range();
                                row.child(
                                    touch_button("question-attach")
                                        .outline()
                                        .label(locale.text("editor-comment-reattach"))
                                        .disabled(
                                            range.start == range.end || manuscript.is_composing(),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.attach_question(&id, &key, window, cx)
                                        })),
                                )
                            })
                            .child(
                                touch_button("comment-cancel")
                                    .ghost()
                                    .label(locale.text("editor-reader-cancel-comment"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.finish_comment(false, window, cx)
                                    })),
                            )
                            .child(
                                touch_button("question-pin")
                                    .outline()
                                    .disabled(
                                        disabled
                                            || !available
                                            || self.research.supported == Some(false)
                                            || position != Position::Current
                                            || state.sending
                                            || self.tab_busy
                                            || self.close_request.is_some()
                                            || manuscript.is_composing()
                                            || viewer.read(cx).rename_pending(),
                                    )
                                    .label(locale.text("research-manuscript-pin"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.pin_question(&target, &key, false, None, window, cx)
                                    })),
                            )
                            .child(self.ask_button(
                                document,
                                &draft.id,
                                false,
                                disabled
                                    || !available
                                    || position != Position::Current
                                    || state.sending
                                    || manuscript.is_composing()
                                    || viewer.read(cx).saving()
                                    || viewer.read(cx).rename_pending(),
                                cx,
                            ))
                            .child(
                                touch_button("comment-save")
                                    .primary()
                                    .disabled(disabled)
                                    .label(locale.text("editor-reader-save-comment"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.finish_comment(true, window, cx)
                                    })),
                            ),
                    )
                    .into_any_element(),
            );
        }
        let mut rows = v_flex()
            .id("comment-list")
            .max_h(px(324.))
            .overflow_y_scroll()
            .gap_2();
        if state.choosing {
            rows = rows.child(locale.text("editor-comment-choose"));
            for (i, thread) in self.threads.iter().enumerate() {
                let id = document.id.clone();
                let target = thread.id.clone();
                rows = rows.child(
                    touch_button(format!("comment-target-{i}"))
                        .ghost()
                        .justify_start()
                        .child(
                            div()
                                .truncate()
                                .child(self.research_destination(&target)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let state = this.manuscript_comments.get_mut(&id).unwrap();
                            if state.save(Change::Bind(target.clone())) {
                                if state.origin.is_none() {
                                    state.origin = Some(target.clone());
                                }
                                state.choosing = false;
                            }
                            cx.notify();
                        })),
                );
            }
            if self.threads.is_empty() {
                rows = rows.child(locale.text("editor-comment-unavailable"));
            }
            let id = document.id.clone();
            rows = rows.child(
                touch_button("comment-stop-choosing")
                    .outline()
                    .label(locale.text("editor-reader-cancel-comment"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.manuscript_comments.get_mut(&id).unwrap().choosing = false;
                        cx.notify();
                    })),
            );
            return Some(panel.child(rows).into_any_element());
        }
        if book.entries.is_empty() {
            rows = rows.child(
                div()
                    .text_color(muted)
                    .child(locale.text("editor-comment-empty")),
            );
        }
        let mut groups = BTreeMap::new();
        for (index, draft) in book.entries.iter().enumerate() {
            groups
                .entry(draft.thread.as_deref())
                .or_insert_with(Vec::new)
                .push((index, draft));
        }
        for (group, (thread, entries)) in groups.into_iter().enumerate() {
            let id = document.id.clone();
            let action = if let Some(thread) = thread {
                let available = self.threads.iter().any(|t| t.id == thread);
                let thread = thread.to_owned();
                touch_button(format!("comment-send-{group}"))
                    .primary()
                    .disabled(
                        !available
                            || state.sending
                            || self.tab_busy
                            || self.close_request.is_some()
                            || viewer.read(cx).rename_pending(),
                    )
                    .label(locale.text(if state.sending {
                        "fuzukue-client-document-command-sending"
                    } else {
                        "editor-comment-send"
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.send_comments(&id, &thread, window, cx)
                    }))
            } else {
                touch_button("comment-choose")
                    .outline()
                    .disabled(state.sending)
                    .label(locale.text("editor-comment-choose"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.manuscript_comments.get_mut(&id).unwrap().choosing = true;
                        this.load_threads(None, window, cx);
                        cx.notify();
                    }))
            };
            rows = rows.child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_color(muted)
                            .child(self.destination(thread))
                            .children(thread.map(|id|self.identity_button(&format!("batch-{group}"),id,cx)))
                            .children(thread.and_then(|id|self.identity_label(&format!("batch-{group}"),id,cx))),
                    )
                    .child(action),
            );
            for (index, draft) in entries {
                let position = state.position(viewer.read(cx), draft, cx);
                let jump = matches!(position, Position::Current | Position::Changed(Some(_)));
                let source = viewer.clone();
                let shared = std::rc::Rc::new(draft.clone());
                let jump_target = shared.clone();
                let id = document.id.clone();
                let editing = shared.clone();
                let deleting = shared.clone();
                let remove_id = document.id.clone();
                let mut actions = h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        touch_button(format!("comment-jump-{index}"))
                            .ghost()
                            .disabled(!jump || manuscript.is_composing())
                            .label(locale.text("editor-comment-jump"))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                source.update(cx, |viewer, cx| {
                                    viewer.jump_to_comment(&jump_target.anchor, window, cx)
                                })
                            })),
                    )
                    .child(
                        touch_button(format!("comment-edit-{index}"))
                            .ghost()
                            .disabled(state.sending)
                            .label(locale.text("editor-comment-edit"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_comment(&id, (*editing).clone(), window, cx)
                            })),
                    )
                    .child(
                        touch_button(format!("comment-delete-{index}"))
                            .ghost()
                            .disabled(state.sending)
                            .label(locale.text("editor-reader-delete-comment"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.manuscript_comments
                                    .get_mut(&remove_id)
                                    .unwrap()
                                    .save(Change::Delete((*deleting).clone()));
                                cx.notify();
                            })),
                    );
                if position != Position::Current {
                    let attaching = shared;
                    let id = document.id.clone();
                    let source = viewer.clone();
                    let selection = manuscript.selection().range();
                    actions = actions.child(
                        touch_button(format!("comment-reattach-{index}"))
                            .outline()
                            .disabled(
                                state.sending
                                    || selection.start == selection.end
                                    || manuscript.is_composing(),
                            )
                            .label(locale.text("editor-comment-reattach"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(anchor) = source.read(cx).comment_selection(cx) {
                                    let mut draft = (*attaching).clone();
                                    draft.anchor = anchor;
                                    this.manuscript_comments
                                        .get_mut(&id)
                                        .unwrap()
                                        .save(Change::Save(draft));
                                    cx.notify();
                                }
                            })),
                    );
                }
                let content = v_flex()
                    .min_w_0()
                    .flex_grow(1.)
                    .flex_basis(px(316.))
                    .gap_1()
                    .line_height(px(20.))
                    .children(position.label(locale).map(|label| {
                        div()
                            .id(if position == Position::Missing {
                                format!("comment-missing-{index}")
                            } else {
                                format!("comment-moved-{index}")
                            })
                            .font_semibold()
                            .child(label)
                    }))
                    .child(
                        div()
                            .pl_2()
                            .border_l_2()
                            .border_color(border)
                            .whitespace_normal()
                            .text_color(muted)
                            .child(draft.anchor.quote()),
                    )
                    .child(div().whitespace_normal().child(draft.note.clone()));
                rows = rows.child(
                    h_flex()
                        .w_full()
                        .flex_shrink_0()
                        .flex_wrap()
                        .gap_1()
                        .py_1()
                        .border_t_1()
                        .border_color(border)
                        .child(content)
                        .child(actions),
                );
            }
        }
        Some(panel.child(rows).into_any_element())
    }
}
