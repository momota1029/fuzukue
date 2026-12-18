use super::*;
use crate::research::take_break::{Room, Topic};
use fuzukue_server_protocol::{research_desk::BreakPost, EventBody as E, WorkerReport};

struct Item {
    topic: Topic,
    title: String,
    status: String,
    change: String,
    earlier: Vec<String>,
    evidence: Vec<String>,
    handoff: Option<(String, u64)>,
    current: bool,
}

// Keep raw evidence, draft text, source references and chat history out of the
// excerpt. Even the short labels are only copied by an explicit user action.
impl Item {
    fn excerpt(&self) -> String {
        [&self.title, &self.status, &self.change]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(|s| overview::compact_label(s.lines().next().unwrap_or_default(), 112))
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

fn status_key(status: Connection) -> &'static str {
    match status {
        Connection::Ready => "research-current-status",
        Connection::Stale => "research-stale",
        Connection::Disconnected => "research-disconnected",
        Connection::Unsupported => "break-server",
        Connection::Unknown => "research-updating",
    }
}

impl Client {
    fn break_items(&self, chat: &str, room: &Room) -> Vec<Item> {
        let l = self.locale;
        let mut items = Vec::new();
        let worker = l.text("research-report");
        if let Some(board) = self.research.boards.get(chat) {
            for entry in &board.entries {
                let id = &entry.question.question_id;
                for (cursor, h) in entry.by_activity() {
                    let mut earlier = h.milestones.clone();
                    let change = if let Some(o) = h.outcomes.last() {
                        o.summary.clone()
                    } else {
                        earlier.pop().unwrap_or_default()
                    };
                    let mut status = l.text(h.state().label()).to_owned();
                    if !h.milestones.is_empty() || !h.outcomes.is_empty() {
                        status = format!("{} · {status}", l.text("break-worker"));
                    }
                    if entry.question.content.reviewed_through < h.last_event {
                        status.push_str(&format!(" · {}", l.text("break-unreviewed")));
                    }
                    let title = if id.starts_with("plan-") {
                        l.text("plan-step").to_owned()
                    } else {
                        overview::compact_label(
                            entry
                                .question
                                .content
                                .text
                                .lines()
                                .next()
                                .unwrap_or_default(),
                            84,
                        )
                    };
                    items.push(Item {
                        topic: Topic::Question(id.clone(), cursor),
                        title: if entry.history.posts.len() > 1 || id.starts_with("plan-") {
                            format!("{title}  #{cursor}")
                        } else {
                            title
                        },
                        status,
                        change,
                        earlier,
                        evidence: vec![],
                        handoff: Some((id.clone(), cursor)),
                        current: board.status() == Connection::Ready,
                    });
                }
            }
        }
        // Ordinary development jobs have no research question. Use only their
        // typed milestone/outcome records, never the general event text.
        if let Some(t) = &room.history {
            for e in t.events.iter().rev() {
                let E::Progress {
                    worker_report: Some(report),
                    ..
                } = &e.body
                else {
                    continue;
                };
                let (job, status, change, evidence) = match report {
                    WorkerReport::Milestone {
                        job_id,
                        message,
                        step,
                        total,
                        ..
                    } => {
                        let change = match step.zip(*total) {
                            Some((a, b)) if a <= b && b > 0 => format!("{a}/{b}  {message}"),
                            _ => message.clone(),
                        };
                        (job_id, "fuzukue-client-milestone", change, vec![])
                    }
                    WorkerReport::Outcome {
                        job_id,
                        summary,
                        reason,
                        evidence,
                        outcome,
                    } => {
                        let mut change = summary.clone();
                        if let Some(reason) = reason {
                            change.push_str(&format!(" · {reason}"));
                        }
                        (
                            job_id,
                            State::worker(outcome).label(),
                            change,
                            evidence
                                .iter()
                                .map(|v| format!("{} · {}", v.kind, v.id))
                                .collect(),
                        )
                    }
                    _ => continue,
                };
                let topic = Topic::Job(job.clone());
                if let Some(item) = items.iter_mut().find(|i| i.topic == topic) {
                    item.earlier.insert(0, change);
                } else {
                    items.push(Item {
                        topic,
                        title: format!("{worker} · {}", overview::compact_label(job, 24)),
                        status: l.text(status).into(),
                        change,
                        earlier: vec![],
                        evidence,
                        handoff: None,
                        current: room.status() == Connection::Ready,
                    });
                }
            }
        }
        for plan in &self.research.breaks.plans {
            let status = format!("{} · {}", l.text("plan-title"), l.text(plan.status));
            let change = plan
                .worker
                .map_or_else(String::new, |s| format!("{worker} · {}", l.text(s)));
            // Observe the exact dispatch through its existing question. Never
            // pump the plan queue or change local review state from this view.
            let live = plan.handoff.as_ref().and_then(|id| {
                items
                    .iter()
                    .find(|i| matches!(&i.topic, Topic::Question(key, _) if key == id))
            });
            let (change, earlier, handoff, current) = if let Some(report) = live {
                (
                    format!("{} · {}", report.status, report.change),
                    report.earlier.clone(),
                    report.handoff.clone(),
                    report.current,
                )
            } else {
                (change, vec![], None, true)
            };
            items.push(Item {
                topic: plan.topic.clone(),
                title: plan.title.clone(),
                status,
                change,
                earlier,
                evidence: vec![plan.evidence.clone()],
                handoff,
                current,
            });
        }
        items
    }

    fn break_progress(
        &self,
        chat: &str,
        room: &Room,
        compact: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let muted = cx.theme().muted_foreground;
        let accent = ink(cx);
        let items = self.break_items(chat, room);
        let draft = room.draft();
        let selected = draft
            .topic
            .as_ref()
            .or_else(|| items.first().map(|i| &i.topic));
        let item = items.iter().find(|i| Some(&i.topic) == selected);
        let title = item.map_or_else(|| l.text("break-personal").into(), |i| i.title.clone());
        let choices: Vec<_> =
            std::iter::once((Topic::Personal, l.text("break-personal").to_owned()))
                .chain(items.iter().map(|i| (i.topic.clone(), i.title.clone())))
                .collect();
        let view = cx.weak_entity();
        let selected = selected.cloned().unwrap_or(Topic::Personal);
        let current = selected.clone();
        let picker = touch_button("break-topic")
            .ghost()
            .w_full()
            .min_w_0()
            .tooltip(title.clone())
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(Icon::new(IconName::ChevronDown))
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                for (topic, name) in &choices {
                    let topic = topic.clone();
                    let name = name.clone();
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            h_flex()
                                .min_h(px(42.))
                                .max_w(px(300.))
                                .child(div().min_w_0().whitespace_normal().child(name.clone()))
                        })
                        .checked(topic == current)
                        .on_click(move |_, _, cx| {
                            let _ =
                                view.update(cx, |v, cx| v.select_break_topic(topic.clone(), cx));
                        }),
                    );
                }
                menu
            });
        let mut quick_link = None;
        let mut content = v_flex()
            .w_full()
            .flex_none()
            .gap_2()
            .text_sm()
            .whitespace_normal();
        if let Some(i) = item {
            let handoff = i.handoff.as_ref().and_then(|(id, cursor)| {
                let h = self
                    .research
                    .boards
                    .get(chat)?
                    .entry(id)?
                    .history
                    .posts
                    .get(cursor)?;
                Some((id, cursor, h))
            });
            let latest = handoff.and_then(|(id, _, h)| {
                h.outcomes
                    .last()
                    .filter(|o| o.summary == i.change)
                    .map(|o| (id, o))
            });
            content = content
                .child(
                    div()
                        .font_semibold()
                        .text_color(accent)
                        .child(i.status.clone()),
                )
                .when(!i.current, |panel| {
                    panel.child(div().text_color(muted).child(l.text("research-previous")))
                })
                .when(!i.change.is_empty(), |panel| {
                    let line = div().id("break-change");
                    panel.child(if let Some((id, outcome)) = latest {
                        line.child(self.worker_report(chat, id, outcome, cx))
                    } else {
                        line.child(i.change.clone())
                    })
                });
            for previous in i.earlier.iter().rev() {
                content = content.child(
                    div()
                        .text_color(muted)
                        .child(format!("{} · {previous}", l.text("research-past-progress"))),
                );
            }
            if let Some((id, cursor, h)) = handoff {
                for outcome in h.outcomes.iter().rev().skip(usize::from(latest.is_some())) {
                    content = content.child(self.worker_report(chat, id, outcome, cx));
                }
                if compact && h.results.is_empty() {
                    let thread = chat.to_owned();
                    let cursor = *cursor;
                    quick_link = Some(
                        touch_button("break-origin")
                            .ghost()
                            .icon(Icon::default().data(include_bytes!(
                                "../../../../assets/icons/message-square.svg"
                            )))
                            .tooltip(l.text("research-open-chat"))
                            .accessibility_label(l.text("research-open-chat"))
                            .disabled(!self.tabs_available())
                            .on_click(cx.listener(move |v, _, w, cx| {
                                v.open_research_link(&thread, cursor, None, w, cx)
                            })),
                    );
                } else {
                    content =
                        content.child(self.handoff_actions("break", chat, id, *cursor, h, cx));
                }
            } else if let Topic::Job(id) = &i.topic {
                let thread = chat.to_owned();
                let link = room.history.as_ref().and_then(|t| {
                    t.events.iter().find_map(|event| match &event.body {
                        E::ResultLinked { result_id, .. } if result_id == id => {
                            Some((event.cursor, result_id.clone()))
                        }
                        _ => None,
                    })
                });
                content = content.child(
                    h_flex().child(
                        touch_button("break-job-source")
                            .ghost()
                            .label(l.text(if link.is_some() {
                                "research-result"
                            } else {
                                "research-open-chat"
                            }))
                            .disabled(!self.tabs_available())
                            .on_click(cx.listener(move |v, _, w, cx| {
                                if let Some((cursor, result)) = &link {
                                    v.open_research_link(
                                        &thread,
                                        *cursor,
                                        Some(result.clone()),
                                        w,
                                        cx,
                                    );
                                } else {
                                    v.open_conversation(thread.clone(), w, cx);
                                }
                            })),
                    ),
                );
            }
            for proof in i.evidence.iter().filter(|p| !p.is_empty()) {
                content = content
                    .child(div().text_color(muted).child(l.text("plan-evidence")))
                    .child(div().child(proof.clone()));
            }
        } else {
            content = content.child(div().text_color(muted).child(l.text(
                if selected == Topic::Personal {
                    "break-personal-help"
                } else {
                    "break-unavailable"
                },
            )));
        }
        v_flex()
            .min_w_0()
            .min_h_0()
            .rounded_lg()
            .bg(accent.opacity(0.065))
            .p_2()
            .gap_1()
            .when(compact, |p| {
                p.w_full().h(relative(0.32)).min_h(px(146.)).max_h(px(254.))
            })
            .when(!compact, |p| {
                p.w(relative(0.38)).h_full().flex_none().p_4().gap_2()
            })
            .child(
                h_flex()
                    .w_full()
                    .gap_1()
                    .flex_none()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(l.text("break-work")),
                    )
                    .child(div().flex_1().min_w_0().overflow_hidden().child(picker)),
            )
            .child(
                v_flex()
                    .id("break-progress")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&room.progress_scroll)
                    .vertical_scrollbar(&room.progress_scroll)
                    .child(content),
            )
            .children(item.map(|i| {
                let thread = chat.to_owned();
                let text = i.excerpt();
                let topic = i.topic.clone();
                let label = if draft.context.is_empty() {
                    "break-include"
                } else if draft.context == text {
                    "break-included"
                } else {
                    "break-replace"
                };
                h_flex()
                    .w_full()
                    .flex_none()
                    .child(
                        touch_button("break-include")
                            .outline()
                            .label(l.text(label))
                            .disabled(
                                !i.current || draft.pending.is_some() || draft.context == text,
                            )
                            .on_click(cx.listener(move |v, _, w, cx| {
                                if v.research.breaks.current.as_ref() == Some(&thread) {
                                    v.set_break_context(Some(topic.clone()), text.clone(), w, cx)
                                }
                            })),
                    )
                    .gap_2()
                    .children(quick_link)
                    .when(
                        draft
                            .copied
                            .as_ref()
                            .is_some_and(|(key, old)| key == &i.topic && old != &i.excerpt())
                            && !draft.context.is_empty(),
                        |bar| {
                            bar.child(
                                div()
                                    .text_xs()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_color(accent)
                                    .child(l.text("break-changed")),
                            )
                        },
                    )
            }))
            .into_any_element()
    }

    fn break_dialogue(
        &self,
        chat: &str,
        room: &Room,
        compact: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let l = self.locale;
        let muted = cx.theme().muted_foreground;
        let warm: gpui_kit::Hsla = gpui_kit::rgb(if cx.theme().is_dark() {
            0xf8be92
        } else {
            0x944924
        })
        .into();
        let draft = room.draft();
        // Follow the tail through a new reply, a resize or a growing composer.
        // Leave the scroll position alone while the reader is looking back.
        if room.scroll.max_offset().y + room.scroll.offset().y <= px(1.) {
            room.scroll.scroll_to_bottom();
        }
        let pending = draft.pending.is_some();
        let mut messages = v_flex().w_full().flex_none().gap_3().py_2().pr_2();
        let mut last = None;
        let mut replying = false;
        if let Some(t) = &room.history {
            for event in &t.events {
                let (user, text) = match &event.body {
                    E::UserMessage { text, .. } => {
                        last = Some(text);
                        replying = true;
                        (true, text)
                    }
                    E::ReplyDelta { text, .. } => (false, text),
                    E::TurnFinished { outcome } => {
                        replying = false;
                        if outcome == "completed" {
                            continue;
                        }
                        if let Some(text) = last.cloned() {
                            messages = messages.child(
                                v_flex()
                                    .gap_1()
                                    .items_start()
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(muted)
                                            .child(l.text("break-failed")),
                                    )
                                    .child(
                                        touch_button(format!("break-restore-{}", event.cursor))
                                            .outline()
                                            .label(l.text("break-reuse"))
                                            .disabled(
                                                pending
                                                    || !draft.message.is_empty()
                                                    || !draft.context.is_empty(),
                                            )
                                            .on_click(cx.listener(move |v, _, w, cx| {
                                                v.restore_break(&text, w, cx)
                                            })),
                                    ),
                            );
                        }
                        continue;
                    }
                    _ => continue,
                };
                let (body, excerpt) = if user {
                    BreakPost::split(text)
                } else {
                    (text.as_str(), "")
                };
                let color = if user { ink(cx) } else { warm };
                messages = messages.child(
                    v_flex()
                        .id(format!("break-line-{}", event.cursor))
                        .gap_1()
                        .p_3()
                        .rounded_lg()
                        .bg(color.opacity(0.075))
                        .when(compact, |b| b.p_2().text_sm())
                        .when(user, |b| b.ml_5())
                        .when(!user, |b| b.mr_5())
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(color)
                                .child(if user { l.text("break-you") } else { "AI" }),
                        )
                        .child(
                            div()
                                .whitespace_normal()
                                .line_height(relative(1.5))
                                .child(body.to_owned()),
                        )
                        .when(!excerpt.is_empty(), |b| {
                            b.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child(excerpt.to_owned()),
                            )
                        }),
                );
            }
        }
        if last.is_none() {
            messages = messages.child(
                div()
                    .text_lg()
                    .line_height(relative(1.5))
                    .whitespace_normal()
                    .p_3()
                    .text_color(warm)
                    .child(l.text("break-intro")),
            );
        }
        let status = if room.disk_error {
            Some("research-disk")
        } else if room.sending {
            Some("chat-sending")
        } else if room.status() != Connection::Ready {
            Some(status_key(room.status()))
        } else if pending {
            Some(room.error.unwrap_or("research-uncertain"))
        } else if room.history.as_ref().is_some_and(|t| t.active) {
            Some(if replying {
                "break-replying"
            } else {
                "research-busy"
            })
        } else if !draft.message.trim().is_empty()
            && !BreakPost::valid_content(&draft.message, &draft.context)
        {
            Some("break-size")
        } else {
            room.error
        };
        let input = room.message.clone();
        let thread = chat.to_owned();
        let send = if pending { "break-retry" } else { "chat-send" };
        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(l.text("break-history")),
            )
            .child(
                v_flex()
                    .id("break-history")
                    .min_h_0()
                    .flex_1()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&room.scroll)
                    .vertical_scrollbar(&room.scroll)
                    .child(messages),
            )
            .children(status.map(|key| {
                div()
                    .text_sm()
                    .whitespace_normal()
                    .text_color(muted)
                    .child(l.text(key))
            }))
            .when(!draft.context.is_empty(), |column| {
                column
                    .child(
                        h_flex()
                            .flex_none()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .min_w_0()
                                    .text_color(muted)
                                    .child(l.text("break-context")),
                            )
                            .child(
                                touch_button("break-remove")
                                    .ghost()
                                    .label(l.text("break-remove"))
                                    .disabled(pending)
                                    .on_click(cx.listener(|v, _, w, cx| {
                                        v.set_break_context(None, String::new(), w, cx)
                                    })),
                            ),
                    )
                    .child(
                        Textarea::new(&room.context)
                            .aria_label(l.text("break-context"))
                            .disabled(pending),
                    )
            })
            .child(
                v_flex()
                    .flex_none()
                    .min_w_0()
                    .capture_action(cx.listener(move |v, action: &crate::Enter, w, cx| {
                        if composing(&input, w, cx) {
                            cx.stop_propagation();
                        } else if action.secondary && !action.shift && !pending {
                            v.send_break(w, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(
                        Textarea::new(&room.message)
                            .aria_label(l.text("break-placeholder"))
                            .disabled(pending),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .gap_2()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .min_w_0()
                            .whitespace_normal()
                            .child(l.text(if draft.context.is_empty() {
                                "break-message-only"
                            } else {
                                "break-scope"
                            })),
                    )
                    .child(
                        touch_button("break-send")
                            .primary()
                            .icon(IconName::ArrowUp)
                            .label(l.text(send))
                            .disabled(!room.can_send())
                            .on_click(cx.listener(move |v, _, w, cx| {
                                if v.research.breaks.current.as_ref() == Some(&thread) {
                                    v.send_break(w, cx);
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn break_view(&self, width: gpui_kit::Pixels, cx: &Context<Self>) -> AnyElement {
        let compact = width < px(720.);
        let l = self.locale;
        let space = &self.research.breaks;
        let current = space.current.clone();
        let chat = space.current.as_deref().unwrap_or("");
        let choices = self.research_choices();
        let view = cx.weak_entity();
        let name = if chat.is_empty() {
            l.text("fuzukue-client-new-thread").into()
        } else {
            self.research_destination(chat)
        };
        let picker = touch_button("break-chat")
            .outline()
            .min_w_0()
            .w_full()
            .tooltip(name.clone())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(overview::compact_label(
                        &name,
                        if compact { 16 } else { 64 },
                    )),
            )
            .child(Icon::new(IconName::ChevronDown))
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |mut menu, _, _| {
                let v = view.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        h_flex()
                            .min_h(px(44.))
                            .child(l.text("fuzukue-client-new-thread"))
                    })
                    .on_click(move |_, w, cx| {
                        let _ = v.update(cx, |v, cx| v.create_research_thread(w, cx));
                    }),
                );
                for (id, name) in &choices {
                    let id = id.clone();
                    let name = name.clone();
                    let v = view.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            h_flex()
                                .min_h(px(44.))
                                .max_w(px(300.))
                                .child(div().min_w_0().whitespace_normal().child(name.clone()))
                        })
                        .checked(current.as_ref() == Some(&id))
                        .on_click(move |_, w, cx| {
                            let _ = v.update(cx, |v, cx| v.choose_break_chat(id.clone(), w, cx));
                        }),
                    );
                }
                menu
            });
        let mut panel =
            v_flex()
                .size_full()
                .min_h_0()
                .min_w_0()
                .max_w(px(1080.))
                .mx_auto()
                .gap_2()
                .p_3()
                .when(!compact, |p| p.p_6().gap_3())
                .child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .w_full()
                        .child(
                            touch_button("break-back")
                                .ghost()
                                .icon(Icon::default().data(include_bytes!(
                                    "../../../../assets/icons/arrow-left.svg"
                                )))
                                .tooltip(l.text("research-back"))
                                .accessibility_label(l.text("research-back"))
                                .on_click(cx.listener(|v, _, w, cx| v.leave_break(w, cx))),
                        )
                        .child(
                            div()
                                .id("break-title")
                                .text_xl()
                                .font_semibold()
                                .child(l.text("break-title")),
                        )
                        .when(!compact, |row| {
                            row.child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(l.text("break-scope")),
                            )
                        })
                        .child(div().flex_1())
                        .children(
                            space
                                .room()
                                .and_then(|r| r.checked.as_ref())
                                .map(|(_, time)| {
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(time.clone())
                                }),
                        )
                        .child(
                            touch_button("break-refresh")
                                .ghost()
                                .icon(Icon::default().data(include_bytes!(
                                    "../../../../assets/icons/rotate-ccw.svg"
                                )))
                                .tooltip(l.text("plan-refresh"))
                                .accessibility_label(l.text("plan-refresh"))
                                .on_click(cx.listener(|v, _, w, cx| {
                                    v.load_threads(None, w, cx);
                                    v.watch_break(w, cx);
                                })),
                        ),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .w_full()
                        .gap_2()
                        .child(div().text_sm().child(l.text("break-to")))
                        .child(div().flex_1().min_w_0().overflow_hidden().child(picker))
                        .when(!chat.is_empty(), |row| {
                            row.child(self.identity_button("break", chat, cx))
                        }),
                )
                .children(self.identity_label("break", chat, cx));
        if let Some(room) = space.room() {
            panel = panel.child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .w_full()
                    .gap_3()
                    .when(compact, |p| p.flex_col())
                    .when(!compact, |p| p.flex_row().gap_5())
                    .child(self.break_progress(chat, room, compact, cx))
                    .child(self.break_dialogue(chat, room, compact, cx)),
            );
        } else {
            panel = panel
                .child(
                    div()
                        .py_5()
                        .text_lg()
                        .whitespace_normal()
                        .child(l.text("break-intro")),
                )
                .child(
                    h_flex().child(
                        touch_button("break-create")
                            .primary()
                            .label(l.text("fuzukue-client-new-thread"))
                            .disabled(!self.tabs_available())
                            .on_click(cx.listener(|v, _, w, cx| v.create_research_thread(w, cx))),
                    ),
                );
        }
        panel.into_any_element()
    }
}
