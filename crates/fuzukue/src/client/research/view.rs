mod home;
mod take_break_view;
mod organize;
mod plans;
pub(crate) use organize::Drag;
mod overview;
mod resume;

use super::{model::State, *};
use crate::sizes::touch_button;
use gpui_kit::component::input::Textarea;
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::ButtonVariants as _,
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        v_flex, ActiveTheme as _, Icon, IconName, Sizable as _,
    },
    div,
    prelude::*,
    px, relative, Anchor, AnyElement,
};

fn ink(cx: &Context<Client>) -> gpui_kit::Hsla {
    gpui_kit::rgb(if cx.theme().is_dark() { 0x83cbbc } else { 0x25695f }).into()
}

impl Client {
    pub(crate) fn research_destination(&self, thread: &str) -> String {
        self.desk_chats()
            .remove(thread)
            .unwrap_or_else(|| self.locale.text("editor-comment-unavailable").to_owned())
    }

    pub(crate) fn research_choices(&self) -> Vec<(String, String)> {
        let labels = self.desk_chats();
        self.threads
            .iter()
            .map(|t| (t.id.clone(), labels[&t.id].clone()))
            .collect()
    }

    pub(crate) fn identity_button(&self, key: &str, id: &str, cx: &Context<Self>) -> AnyElement {
        let label = self.locale.text("desk-identity");
        let value = (key.to_owned(), id.to_owned());
        touch_button(format!("verify-{key}"))
            .ghost()
            .label("ⓘ")
            .accessibility_label(label)
            .tooltip(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.research.identity = if this.research.identity.as_ref() == Some(&value) {
                    None
                } else {
                    Some(value.clone())
                };
                cx.notify();
            }))
            .into_any_element()
    }

    pub(crate) fn identity_label(&self, key: &str, id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        self.research.identity.as_ref().is_some_and(|(k, value)| k == key && value == id).then(|| {
            let mut text = String::new();
            for (index, ch) in id.chars().enumerate() {
                if index > 0 && index % 22 == 0 {
                    text.push('\u{200b}');
                }
                text.push(ch);
            }
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .whitespace_normal()
                .child(text)
                .into_any_element()
        })
    }

    pub(crate) fn research_panel(&self, width: gpui_kit::Pixels, cx: &Context<Self>) -> AnyElement {
        let l = self.locale;
        let muted = cx.theme().muted_foreground;
        let accent = ink(cx);
        if self.research.breaks.open {
            return self.break_view(width, cx);
        }
        let narrow = width < px(520.);
        if !self.research.questions {
            if let Some(session) = &self.research.plan {
                return self.plan_view(session, narrow, cx);
            }
            return self.research_home(width, cx);
        }
        let thread = self.research.thread.as_deref().unwrap_or("");
        let board = self.research.board();
        let resuming = self.research.resume.active;
        let choices = self.research_choices();
        let view = cx.weak_entity();
        let current = self.research.thread.clone();
        let button = touch_button("research-destination")
            .ghost()
            .min_w_0()
            .w_full()
            .tooltip(self.research_destination(thread))
            .child(
                h_flex()
                    .min_w_0()
                    .w_full()
                    .gap_2()
                    .child(div().min_w_0().flex_1().truncate().child(if thread.is_empty() {
                        l.text("research-choose").to_string()
                    } else {
                        overview::compact_label(&self.research_destination(thread), if narrow { 16 } else { 52 })
                    }))
                    .child(Icon::new(IconName::ChevronDown)),
            )
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                let client = view.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        h_flex().min_h(px(44.)).child(l.text("fuzukue-client-new-thread"))
                    })
                    .on_click(move |_, window, cx| {
                        let _ = client.update(cx, |this, cx| this.create_research_thread(window, cx));
                    }),
                );
                for (id, name) in &choices {
                    let id = id.clone();
                    let name = name.clone();
                    let client = view.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            h_flex()
                                .max_w(px(300.))
                                .min_h(px(44.))
                                .child(div().min_w_0().whitespace_normal().child(name.clone()))
                        })
                        .checked(current.as_ref() == Some(&id))
                        .on_click(move |_, window, cx| {
                            let _ =
                                client.update(cx, |this, cx| this.research_thread(id.clone(), window, cx));
                        }),
                    );
                }
                menu
            });
        let mut panel = v_flex()
            .w_full()
            .max_w(px(790.))
            .mx_auto()
            .px_4()
            .py_5()
            .gap_3()
            .flex_none()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(
                                touch_button("desk-back")
                                    .ghost()
                                    .icon(Icon::default().data(include_bytes!("../../../assets/icons/arrow-left.svg")))
                                    .tooltip(l.text("research-title"))
                                    .accessibility_label(l.text("research-title"))
                                    .on_click(cx.listener(|this, _, window, cx| this.desk_home(window, cx))),
                            )
                            .child(
                                div()
                                    .id("research-heading")
                                    .text_xl()
                                    .font_semibold()
                                    .when(narrow, |title| title.text_lg())
                                    .child(l.text("desk-questions")),
                            ),
                    )
                    .when(
                        board.is_some_and(|b| b.editor.is_none() && b.preview.is_none()),
                        |row| {
                            row.child(
                                touch_button("research-new")
                                    .primary()
                                    .icon(IconName::Plus)
                                    .accessibility_label(l.text("research-new"))
                                    .when(!narrow, |b| b.label(l.text("research-new")))
                                    .when(narrow, |b| {
                                        b.tooltip(l.text("research-new"))
                                            .label(l.text("research-short-new"))
                                    })
                                    .disabled(board.is_some_and(|b| b.writing.is_some()))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.edit_research(None, window, cx)
                                    })),
                            )
                        },
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .flex_none()
                            .child(l.text("research-chat")),
                    )
                    .child(div().flex_1().min_w_0().overflow_hidden().child(button))
                    .when(!thread.is_empty(),|row|row.child(self.identity_button("board",thread,cx)))
                    .child(
                        touch_button("research-refresh")
                            .ghost()
                            .icon(
                                Icon::default().data(include_bytes!("../../../assets/icons/rotate-ccw.svg")),
                            )
                            .tooltip(l.text("research-refresh"))
                            .accessibility_label(l.text("research-refresh"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.load_threads(None, window, cx);
                                this.refresh_research(cx);
                            })),
                    ),
            );
        panel=panel.children(self.identity_label("board",thread,cx));
        let mut mode = "list";
        if let Some(board) = board {
            let connection = board.status();
            let status = match connection {
                Connection::Ready => "research-current-status",
                Connection::Stale => "research-stale",
                Connection::Disconnected => "research-disconnected",
                Connection::Unsupported => "research-unsupported",
                Connection::Unknown => "research-unknown",
            };
            let mut stamp = l.text(status).to_owned();
            if let Some((_, time)) = board.checked.as_ref().filter(|_| connection != Connection::Ready) {
                stamp.push_str(&format!(" · {} {time}", l.text("research-checked")));
            }
            let count = board
                .entries
                .iter()
                .filter(|e| !e.question.content.archived)
                .count();
            panel = panel.child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .pb_2()
                    .children(
                        [
                            (false, "research-current", count),
                            (true, "research-archive", board.entries.len() - count),
                        ]
                        .into_iter()
                        .map(|(archived, key, n)| {
                            touch_button(key)
                                .ghost()
                                .when(!resuming && board.archived == archived, |btn| {
                                    btn.bg(accent.opacity(0.10)).text_color(accent)
                                })
                                .label(format!("{}  {n}", l.text(key)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.research.resume.active = false;
                                    if let Some(board) = this.research.board_mut() {
                                        board.pinned = None;
                                        board.archived = archived;
                                        board.preview = None;
                                        board.expanded = None;
                                    }
                                    cx.notify();
                                }))
                        }),
                    )
                    .child(
                        touch_button("research-resume")
                            .ghost()
                            .when(resuming, |btn| btn.bg(accent.opacity(0.10)).text_color(accent))
                            .label(l.text("research-resume"))
                            .on_click(cx.listener(|this, _, window, cx| this.show_resume(window, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(if connection == Connection::Ready {
                                muted
                            } else {
                                cx.theme().danger
                            })
                            .child(stamp),
                    ),
            );
            for key in [board.disk_error.then_some("research-disk"), board.error]
                .into_iter()
                .flatten()
            {
                panel = panel.child(div().text_sm().text_color(cx.theme().danger).child(l.text(key)));
            }
            if resuming {
                mode = "resume";
                panel = panel.child(self.resume_view(board, thread, cx));
            } else if let Some((id, post)) = &board.preview {
                mode = "preview";
                let id = id.clone();
                let thread = thread.to_owned();
                let post = post.clone();
                panel = panel.child(
                    v_flex()
                        .w_full()
                        .gap_3()
                        .border_1()
                        .border_color(cx.theme().primary)
                        .rounded_lg()
                        .p_4()
                        .child(div().text_sm().font_semibold().child(l.text("research-confirm")))
                        .child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .whitespace_normal()
                                .child(self.research_destination(&thread)),
                        )
                        .child(
                            div()
                                .whitespace_normal()
                                .line_height(relative(1.6))
                                .child(post.text.clone()),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .child(
                                    touch_button("research-back")
                                        .ghost()
                                        .label(l.text("research-back"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(b) = this.research.board_mut() {
                                                b.preview = None;
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    touch_button("research-send")
                                        .primary()
                                        .label(l.text("research-send"))
                                        .disabled(!board.ready())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.send_research(&thread, &id, &post, cx)
                                        })),
                                ),
                        ),
                );
            } else if let (Some(editor), Some(draft)) = (&board.editor, &board.local.draft) {
                mode = "edit";
                let conflict = draft.revision != 0
                    && board.ready()
                    && board
                        .entry(&draft.id)
                        .is_none_or(|e| e.question.revision != draft.revision);
                let disabled = board.writing.as_ref() == Some(&draft.id);
                panel = panel.child(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .border_1()
                        .border_color(cx.theme().border)
                        .rounded_lg()
                        .p_3()
                        .child(div().font_semibold().text_sm().child(l.text("research-draft")))
                        .child(
                            Textarea::new(&editor.text)
                                .aria_label(l.text("research-question"))
                                .disabled(disabled),
                        )
                        .child(div().text_sm().text_color(muted).child(l.text("research-points")))
                        .child(
                            Textarea::new(&editor.points)
                                .aria_label(l.text("research-points"))
                                .disabled(disabled),
                        )
                        .child(self.draft_sources(board, draft, thread, cx))
                        .when(conflict, |box_| {
                            box_.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().danger)
                                    .child(l.text("research-conflict")),
                            )
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap_2()
                                .justify_end()
                                .child(
                                    touch_button("research-discard")
                                        .ghost()
                                        .label(l.text("research-discard"))
                                        .disabled(disabled)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(b) = this.research.board_mut() {
                                                b.editor = None;
                                                let new = b.local.draft.take().filter(|d| d.revision == 0);
                                                b.error = None;
                                                if b.persist() {
                                                    if let (Some(d), Some(thread)) = (new, this.research.thread.clone()) {
                                                        this.forget_new_draft(&thread, &d.id);
                                                    }
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    touch_button("research-save")
                                        .primary()
                                        .label(l.text(if conflict {
                                            "research-copy"
                                        } else {
                                            "research-save"
                                        }))
                                        .disabled(!board.ready() || draft.text.trim().is_empty())
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.save_research(conflict, window, cx)
                                        })),
                                ),
                        ),
                );
            }
            if !resuming && board.preview.is_none() {
                let mut entries: Vec<_> = board.entries.iter()
                    .filter(|e| e.question.content.archived == board.archived).collect();
                if let Some(id) = &board.pinned {
                    entries.sort_by_key(|e| e.question.question_id != *id);
                }
                if entries.is_empty() && board.editor.is_none() && board.ready() {
                    panel = panel.child(
                        v_flex()
                            .w_full()
                            .p_5()
                            .gap_2()
                            .rounded_lg()
                            .bg(accent.opacity(0.05))
                            .child(div().font_semibold().child(l.text(if board.archived {
                                "research-no-archive"
                            } else {
                                "research-start"
                            })))
                            .when(!board.archived, |row| {
                                row.child(div().text_sm().text_color(muted).child(l.text("research-intro")))
                            }),
                    );
                }
                panel =
                    panel.children(entries.into_iter().map(|entry| self.research_card(board, entry, thread, narrow, cx)));
            }
        } else {
            panel = panel.child(
                v_flex()
                    .gap_3()
                    .w_full()
                    .py_5()
                    .child(l.text("research-start"))
                    .child(div().text_sm().text_color(muted).child(l.text("research-choose")))
                    .child(
                        touch_button("research-create")
                            .primary()
                            .label(l.text("fuzukue-client-new-thread"))
                            .disabled(!self.tabs_available())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.create_research_thread(window, cx)),
                            ),
                    ),
            );
        }
        let scroll = format!("research-{thread}-{mode}-{}-{}", board.is_some_and(|b| b.archived),
            board.and_then(|b| b.pinned.as_deref()).unwrap_or(""));
        let page = v_flex().size_full().min_h_0().child(panel);
        if let Some(board) = board.filter(|_| mode == "list") {
            return page.id(scroll).overflow_y_scroll()
                .track_scroll(&board.scroll)
                .vertical_scrollbar(&board.scroll)
                .into_any_element();
        }
        page.overflow_y_scrollbar().id(scroll).into_any_element()
    }

    fn create_research_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs_available() {
            self.load_threads_for(
                Some(self.locale.text("fuzukue-client-new-thread").into()),
                true,
                window,
                cx,
            );
        }
    }

    fn research_card(
        &self,
        board: &Board,
        entry: &Entry,
        thread: &str,
        narrow: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let q = &entry.question;
        let id = &q.question_id;
        let expanded = board.expanded.as_ref() == Some(id);
        let state = entry.state();
        let pending = board.local.pending.get(id);
        let unseen = q.latest_cursor > q.content.reviewed_through;
        let muted = cx.theme().muted_foreground;
        let color = match state {
            State::Failed | State::Disconnected => cx.theme().danger,
            State::Waiting | State::Stale => cx.theme().warning,
            State::Complete => ink(cx),
            State::Accepted | State::Running => gpui_kit::rgb(0x5183b5).into(),
            _ => muted,
        };
        let status = if board.writing.as_ref() == Some(id) {
            "research-updating"
        } else if let Some(post) = pending {
            if post.accepted.is_some() {
                "research-accepted"
            } else {
                "research-uncertain"
            }
        } else {
            state.label()
        };
        let key = id.clone();
        let details = l.text(if expanded {
            "research-collapse"
        } else {
            "research-details"
        });
        let latest = entry.history.posts.last_key_value();
        // A manuscript message includes a TeX quote even at the original revision.
        let previous = latest.is_some_and(|(_, h)| h.revision != q.revision && h.text != q.content.text);
        let direct_result =
            latest.and_then(|(&cursor, h)| h.results.last().map(|(_, result)| (cursor, result.clone())));
        let mut card = v_flex()
            .w_full()
            .min_w_0()
            .flex_none()
            .gap_2()
            .rounded_lg()
            .p_4()
            .border_1()
            .border_color(cx.theme().border)
            .when(expanded, |card| card.bg(cx.theme().muted.opacity(0.25)))
            .child(
                h_flex()
                    .gap_2()
                    .w_full()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .gap_2()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .bg(color.opacity(0.09))
                            .child(div().size(px(7.)).rounded_full().bg(color))
                            .child(div().text_sm().font_semibold().child(l.text(status))),
                    )
                    .when(board.status() != Connection::Ready, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(l.text("research-previous")),
                        )
                    })
                    .when(q.latest_cursor != 0, |row| {
                        row.child(div().text_xs().text_color(muted).child(l.text(if unseen {
                            if narrow {
                                "research-short-unseen"
                            } else {
                                "research-unseen"
                            }
                        } else {
                            "research-reviewed"
                        })))
                    })
                    .child(div().flex_1())
                    .when(expanded, |row| row.child(self.move_menu(
                        format!("research-move-{id}"), &q.content.text,
                        Card::Question { thread: thread.to_owned(), id: id.clone() }, cx,
                    )))
                    .children(direct_result.filter(|_| !expanded).map(|(cursor, result)| {
                        let chat = thread.to_owned();
                        touch_button(format!("research-latest-{id}"))
                            .ghost()
                            .text_color(ink(cx))
                            .label(l.text(if narrow {
                                "research-short-result"
                            } else {
                                "research-result"
                            }))
                            .disabled(!self.tabs_available())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_research_link(&chat, cursor, Some(result.clone()), window, cx)
                            }))
                    }))
                    .child(
                        touch_button(format!("research-details-{id}"))
                            .ghost()
                            .accessibility_label(details)
                            .when(narrow, |b| {
                                b.tooltip(details).icon(if expanded {
                                    IconName::ChevronUp
                                } else {
                                    IconName::ChevronDown
                                })
                            })
                            .when(!narrow, |b| b.label(details))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(b) = this.research.board_mut() {
                                    b.expanded = (!expanded).then(|| key.clone());
                                }
                                if !expanded {
                                    if let Some(thread) = this.research.thread.clone() {
                                        this.remember_question(&thread, &key, None, None);
                                    }
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(px(17.))
                    .font_semibold()
                    .line_height(relative(1.5))
                    .whitespace_normal()
                    .when(!expanded, |d| {
                        d.line_clamp(if narrow { 3 } else { 2 }).text_ellipsis()
                    })
                    .child(q.content.text.clone()),
            )
            .when(previous, |card| {
                card.child(
                    div()
                        .text_sm()
                        .text_color(ink(cx))
                        .child(l.text("research-amended")),
                )
            });
        if expanded {
            if let Some(links) = self.source_links("desk", thread, q, None, cx) {
                card = card.child(links);
            }
            if let Some(source) = self.question_passage(thread, id, cx) {
                card = card.child(source);
            }
            for point in &q.content.open_points {
                card = card.child(div().text_sm().text_color(muted).child(format!("·  {point}")));
            }
        }
        for (&cursor, h) in entry
            .history
            .posts
            .iter()
            .rev()
            .take(if expanded { usize::MAX } else { 1 })
        {
            if expanded && (entry.history.posts.len() > 1 || h.text != q.content.text) {
                card = card.child(div().text_sm().text_color(muted).child(format!(
                    "{}  ·  {}",
                    l.text(h.state().label()),
                    h.text
                )));
            }
            let finished = matches!(h.state(), State::Complete | State::Failed | State::Cancelled);
            let start = if expanded {
                if finished && !h.milestones.is_empty() {
                    card = card.child(div().text_xs().text_color(muted)
                        .child(l.text("research-past-progress")));
                }
                0
            } else if finished {
                h.milestones.len()
            } else {
                h.milestones.len().saturating_sub(1)
            };
            for message in &h.milestones[start..] {
                card = card.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .border_l_2()
                        .border_color(color)
                        .pl_2()
                        .when(!expanded, |d| d.line_clamp(2).text_ellipsis())
                        .child(message.clone()),
                );
            }
            if !h.milestones.is_empty() || !h.outcomes.is_empty() {
                let chat = thread.to_owned();
                let topic = take_break::Topic::Question(id.clone(), cursor);
                card = card.child(h_flex().child(touch_button(format!("break-{id}-{cursor}"))
                    .ghost().text_color(ink(cx)).label(l.text("break-title"))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.open_break(Some(chat.clone()), Some(topic.clone()), w, cx)
                    }))));
            }
            // Expanded reports keep each check beside its own summary, even
            // when multiple workers finish on the same handoff.
            if !h.brief().is_empty()
                && !(expanded && h.outcomes.iter().any(|o| o.summary == h.brief()))
            {
                card = card.child(
                    div()
                        .text_size(px(15.))
                        .line_height(relative(1.55))
                        .text_color(cx.theme().foreground.opacity(0.82))
                        .whitespace_normal()
                        .when(!expanded, |d| d.line_clamp(2).text_ellipsis())
                        .child(h.brief().to_owned()),
                );
            }
            if expanded {
                for outcome in &h.outcomes {
                    card = card.child(self.worker_report(thread, id, outcome, cx));
                }
                if !h.reply().is_empty() && h.reply() != h.brief() {
                    card = card.child(div().text_sm().whitespace_normal().child(h.reply().to_owned()));
                }
                card = card.child(self.handoff_actions("research", thread, id, cursor, h, cx));
            }
        }
        if expanded {
            let sent = id.clone();
            if pending.is_some_and(|p| p.manuscript) {
                card = card.child(div().text_sm().whitespace_normal()
                    .child(l.text("research-manuscript-recover")));
            }
            let edit = id.clone();
            let review = q.clone();
            let archive = q.clone();
            let can_change = board.ready() && board.local.draft.as_ref().is_none_or(|d| d.id != *id);
            card = card.child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_1()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_2()
                    .when(!pending.is_some_and(|p| p.manuscript) && (!q.content.archived || pending.is_some()), |row| {
                        row.child(
                            touch_button(format!("research-preview-{id}"))
                                .outline()
                                .label(l.text(if pending.is_some() {
                                    "research-retry"
                                } else {
                                    "research-preview"
                                }))
                                .disabled(!can_change || pending.is_some_and(|p| p.accepted.is_some()))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.preview_research(&sent, cx)),
                                ),
                        )
                    })
                    .when(!q.content.archived, |row| {
                        row.child(
                            touch_button(format!("research-edit-{id}"))
                                .ghost()
                                .label(l.text("research-edit"))
                                .disabled(board.editor.is_some() || board.writing.is_some())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.edit_research(Some(&edit), window, cx)
                                })),
                        )
                    })
                    .when(unseen, |row| {
                        row.child(
                            touch_button(format!("research-review-{id}"))
                                .ghost()
                                .label(l.text("research-review"))
                                .disabled(!can_change)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.mark_research(&review, true, cx)),
                                ),
                        )
                    })
                    .child(
                        touch_button(format!("research-store-{id}"))
                            .ghost()
                            .label(l.text(if q.content.archived {
                                "research-restore"
                            } else {
                                "research-store"
                            }))
                            .disabled(!can_change)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.mark_research(&archive, false, cx)),
                            ),
                    ),
            );
        }
        card.into_any_element()
    }

    fn worker_report(
        &self, thread: &str, id: &str, outcome: &model::Outcome, cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let muted = cx.theme().muted_foreground;
        let mut report = v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(div().text_xs().text_color(muted).child(l.text("research-report")))
            .child(div().whitespace_normal().line_height(relative(1.55)).child(outcome.summary.clone()));
        for (n, evidence) in outcome.evidence.iter().enumerate() {
            // Evidence is opaque metadata. Only ResultLinked can open an artifact.
            let key = format!("evidence-{thread}-{id}-{}-{n}", outcome.cursor);
            let kind = match evidence.kind.as_str() {
                "check" => l.text("desk-check"),
                "test_log" => l.text("desk-test-log"),
                other => other,
            };
            report = report
                .child(
                    h_flex()
                        .id(key.clone())
                        .gap_1()
                        .text_sm()
                        .text_color(muted)
                        .child(kind.to_owned())
                        .child(self.identity_button(&key, &evidence.id, cx)),
                )
                .children(self.identity_label(&key, &evidence.id, cx));
        }
        report.into_any_element()
    }

    fn handoff_actions(
        &self, origin: &str, thread: &str, id: &str, cursor: u64,
        handoff: &model::Handoff, cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let chat = thread.to_owned();
        h_flex()
            .flex_wrap()
            .w_full()
            .gap_2()
            .child(
                touch_button(format!("{origin}-chat-{id}-{cursor}"))
                    .outline()
                    .label(l.text("research-open-chat"))
                    .disabled(!self.tabs_available())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_research_link(&chat, cursor, None, window, cx)
                    })),
            )
            .children(handoff.results.iter().enumerate().map(|(index, (event, result))| {
                let chat = thread.to_owned();
                let result = result.clone();
                let card = Card::Result { thread: chat.clone(), id: id.to_owned(), cursor, result: result.clone() };
                h_flex().id(format!("{origin}-artifact-{id}-{event}"))
                    .on_drag(Drag::new(self, card.clone(), l.text("research-short-result").into()), Drag::preview)
                    .child(touch_button(format!("{origin}-result-{id}-{event}"))
                    .outline()
                    .label(if handoff.results.len() > 1 {
                        format!("{}  {}", l.text("research-result"), index + 1)
                    } else {
                        l.text("research-result").to_owned()
                    })
                    .tooltip(format!("{} · {result}", l.text("desk-identity")))
                    .disabled(!self.tabs_available())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_research_link(&chat, cursor, Some(result.clone()), window, cx)
                    })))
                    .child(self.move_menu(format!("{origin}-move-{id}-{event}"), l.text("research-short-result"), card, cx))
            }))
            .into_any_element()
    }

    pub(crate) fn open_research_link(
        &mut self,
        thread: &str,
        cursor: u64,
        result: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.tabs_available() || window.has_marked_text(cx) || (self.research.active && if self.research.breaks.open {
            self.research.breaks.current.as_deref() != Some(thread)
        } else {
            self.research.thread.as_deref() != Some(thread)
        }) {
            return;
        }
        // Only the exact linked message can identify the question.
        let question = self.research.boards.get(thread).and_then(|board| {
            let mut matches = board.entries.iter().filter(|e| e.history.posts.contains_key(&cursor));
            let entry = matches.next()?;
            matches.next().is_none().then(|| entry.question.question_id.clone())
        });
        if let Some(id) = question {
            self.remember_question(thread, &id, None, None);
        }
        self.research.jump = Some((thread.to_owned(), cursor, result));
        self.open_conversation(thread.to_owned(), window, cx);
    }
}
