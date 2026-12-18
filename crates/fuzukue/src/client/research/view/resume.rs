use super::*;

impl Client {
    pub(super) fn resume_view(
        &self,
        board: &Board,
        thread: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let resume = &self.research.resume;
        let muted = cx.theme().muted_foreground;
        let mut panel = v_flex().w_full().min_w_0().gap_3();
        if resume.disk_error {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(l.text("research-resume-disk")),
            );
        }
        let mut seen = std::collections::HashSet::new();
        let mut chats = v_flex().w_full().gap_1();
        for v in resume
            .visits
            .iter()
            .filter(|v| {
                v.thread != thread
                    && self.threads.iter().any(|t| t.id == v.thread)
                    && seen.insert(&v.thread)
            })
            .take(3)
        {
            let destination = v.thread.clone();
            let name = self.research_destination(&destination);
            chats = chats.child(
                touch_button(format!("resume-thread-{destination}"))
                    .ghost()
                    .min_w_0()
                    .tooltip(name.clone())
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(div().text_xs().text_color(muted).child(v.stamp(l)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.research_thread(destination.clone(), window, cx);
                    })),
            );
        }
        if !seen.is_empty() {
            panel = panel.child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(l.text("research-other-chats")),
                    )
                    .child(chats),
            );
        }
        if let Some(draft) = &board.local.draft {
            panel = panel.child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().muted.opacity(0.3))
                    .child(div().text_sm().line_clamp(2).child(draft.text.clone()))
                    .child(
                        h_flex().child(
                            touch_button("resume-draft")
                                .outline()
                                .label(l.text("research-resume-draft"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let Some(editor) =
                                        this.research.board().and_then(|b| b.editor.as_ref())
                                    else {
                                        return;
                                    };
                                    editor.text.read(cx).focus_handle(cx).focus(window, cx);
                                    this.research.resume.active = false;
                                    cx.notify();
                                })),
                        ),
                    ),
            );
        }
        // Don't infer deletion from a failed or incomplete refresh.
        if board.status() != Connection::Ready {
            return panel
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(l.text("research-resume-offline")),
                )
                .into_any_element();
        }
        let last = resume.visits.iter().find(|v| v.thread == thread);
        if last.is_some_and(|v| {
            board.entry(&v.question).is_none()
                && board
                    .local
                    .draft
                    .as_ref()
                    .is_none_or(|d| d.id != v.question)
        }) {
            panel = panel.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(l.text("research-resume-missing")),
            );
        }
        let entries = resume.entries(thread, board);
        if entries.is_empty() && board.local.draft.is_none() {
            panel = panel.child(
                div()
                    .py_3()
                    .text_color(muted)
                    .child(l.text("research-resume-empty")),
            );
        }
        panel
            .children(
                entries
                    .into_iter()
                    .map(|e| self.resume_card(board, thread, e, cx)),
            )
            .into_any_element()
    }

    fn resume_card(
        &self,
        board: &Board,
        thread: &str,
        e: &Entry,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let muted = cx.theme().muted_foreground;
        let q = &e.question;
        let id = &q.question_id;
        let visit = self.research.resume.visit(thread, id);
        let key = id.clone();
        let mut card = v_flex()
            .w_full()
            .min_w_0()
            .flex_none()
            .gap_2()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .w_full()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .whitespace_normal()
                                    .text_color(ink(cx))
                                    .font_semibold()
                                    .child(match visit {
                                        Some(v) => format!(
                                            "{}  ·  {}",
                                            l.text("research-last-visit"),
                                            v.stamp(l)
                                        ),
                                        None => l.text("research-in-chat").to_owned(),
                                    }),
                            )
                            .when(q.latest_cursor != 0, |col| {
                                col.child(div().text_xs().text_color(muted).child(l.text(
                                    if q.latest_cursor > q.content.reviewed_through {
                                        "research-unreviewed"
                                    } else {
                                        "research-reviewed"
                                    },
                                )))
                            }),
                    )
                    .when(q.content.archived, |row| {
                        row.child(div().text_xs().child(l.text("research-archive")))
                    })
                    .child(
                        touch_button(format!("resume-details-{id}"))
                            .ghost()
                            .label(l.text("research-details"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(thread) = this.research.thread.clone() {
                                    this.open_linked_question(&thread, &key, window, cx);
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .font_semibold()
                    .line_height(relative(1.5))
                    .whitespace_normal()
                    .child(q.content.text.clone()),
            );
        if board.local.pending.contains_key(id) {
            card = card.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(l.text("research-uncertain")),
            );
        }
        if let Some(links) = self.source_links("resume", thread, q, None, cx) {
            card = card.child(links);
        } else if visit.is_some_and(|v| v.source.is_some()) {
            card = card.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(l.text("research-source-unlinked")),
            );
        }
        if let Some(passage) = self.question_passage(thread, id, cx) {
            card = card.child(passage);
        } else if let Some(doc) = visit.and_then(|v| v.manuscript.clone()) {
            let chat = thread.to_owned();
            let question = id.clone();
            card = card.child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(l.text("research-local-mark")),
                    )
                    .child(
                        touch_button(format!("resume-manuscript-{id}"))
                            .outline()
                            .disabled(!self.tabs_available())
                            .label(l.text("research-manuscript-inspect"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.tabs_available() && !window.has_marked_text(cx) {
                                    this.open_question_manuscript(
                                        doc.clone(),
                                        chat.clone(),
                                        question.clone(),
                                        window,
                                        cx,
                                    );
                                }
                            })),
                    ),
            );
        }
        let edit = id.clone();
        card = card.child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .w_full()
                .child(
                    div()
                        .font_semibold()
                        .text_sm()
                        .text_color(ink(cx))
                        .child(l.text("research-doubts")),
                )
                .when(!q.content.archived && board.editor.is_none(), |row| {
                    row.child(
                        touch_button(format!("resume-edit-{id}"))
                            .ghost()
                            .label(l.text("research-edit"))
                            .disabled(!board.ready())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_research(Some(&edit), window, cx);
                            })),
                    )
                }),
        );
        for point in &q.content.open_points {
            card = card.child(
                div()
                    .whitespace_normal()
                    .text_sm()
                    .child(format!("·  {point}")),
            );
        }
        if q.content.open_points.is_empty() {
            card = card.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(l.text("research-no-doubts")),
            );
        }
        if e.history.posts.is_empty() && !board.local.pending.contains_key(id) {
            card = card.child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(l.text(e.state().label())),
            );
        }
        for (cursor, h) in e.by_activity() {
            let later = visit
                .and_then(|v| v.cursor)
                .is_some_and(|c| h.last_event > c);
            let mut section =
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .mt_1()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .text_color(ink(cx))
                                    .child(format!("{}  #{cursor}", l.text("research-original"))),
                            )
                            .child(div().text_xs().text_color(muted).child(l.text(
                                match h.state() {
                                    State::Complete => "research-work-finished",
                                    State::Accepted => "research-request-received",
                                    other => other.label(),
                                },
                            )))
                            .when(later, |row| {
                                row.child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(l.text("research-since")),
                                )
                            }),
                    );
            if h.text != q.content.text || e.history.posts.len() > 1 {
                section = section.child(div().whitespace_normal().text_sm().child(h.text.clone()));
            }
            if let Some(step) = h.milestones.last().filter(|_| h.state() == State::Running) {
                section = section.child(div().text_sm().whitespace_normal().child(step.clone()));
            }
            for outcome in &h.outcomes {
                section = section
                    .child(div().text_xs().text_color(muted).child(format!(
                        "{}  #{}",
                        l.text("research-report"),
                        outcome.cursor
                    )))
                    .child(
                        div()
                            .whitespace_normal()
                            .line_height(relative(1.55))
                            .child(outcome.summary.clone()),
                    );
                for evidence in &outcome.evidence {
                    section = section.child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .whitespace_normal()
                            .child(format!("{}  ·  {}", evidence.kind, evidence.id)),
                    );
                }
            }
            if !h.reply().is_empty() {
                section = section
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(l.text("research-reply")),
                    )
                    .child(
                        div()
                            .whitespace_normal()
                            .text_sm()
                            .line_clamp(4)
                            .text_ellipsis()
                            .child(h.reply().to_owned()),
                    );
            }
            if !h.brief().is_empty()
                && h.brief() != h.reply()
                && !h.outcomes.iter().any(|o| o.summary == h.brief())
            {
                section = section.child(
                    div()
                        .text_sm()
                        .whitespace_normal()
                        .child(h.brief().to_owned()),
                );
            }
            card = card
                .child(section.child(self.handoff_actions("resume", thread, id, cursor, h, cx)));
        }
        card.into_any_element()
    }
}
