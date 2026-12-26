use super::*;

impl Desk {
    fn compare_destination(&mut self, file: &str, cx: &mut Cx) {
        if self.office.busy {
            return;
        }
        self.office.adopt_to = file.to_owned();
        self.office.compare = None;
        self.office.error.clear();
        self.office.busy = true;
        let endpoint = self.config.endpoint.clone();
        let file = file.to_owned();
        cx.spawn(async move |desk, cx| {
            let result = smol::unblock(move || {
                let Reply::Snapshot(snapshot) = endpoint.connection().call(Request::Sync {
                    file,
                    app_id: String::new(),
                    known: Known::default(),
                })?
                else {
                    bail!(tr!("v3-office-unavailable"))
                };
                Ok(snapshot
                    .chat
                    .unwrap_or_default()
                    .into_iter()
                    .rev()
                    .find(|t| {
                        t.phase == fuzukue_v3::Phase::Done
                            && !t.stopped
                            && !t.reply.trim().is_empty()
                    })
                    .map(|t| Exchange {
                        message: t.message,
                        reply: t.reply,
                    }))
            })
            .await;
            let _ = desk.update(cx, |s, cx| {
                s.office.busy = false;
                match result {
                    Ok(exchange) => s.office.compare = exchange,
                    Err(e) => s.office.error = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn history_page(&self, cx: &Cx) -> Div {
        let mut page = v_flex().child(
            div()
                .font_semibold()
                .text_lg()
                .child(tr!("v3-office-history")),
        );
        let Some(thread) = self
            .threads
            .iter()
            .find(|t| t.key == self.file && t.app().is_empty() && !t.archived)
        else {
            return page.child(hint(tr!("v3-office-no-history")));
        };
        let mut targets = self.office_targets(&self.office.adopt_to);
        targets.retain(|(k, _, _)| k != &thread.key);
        let target = targets.iter().find(|(_, _, selected)| *selected);
        let destination = target.map(|(key, _, _)| key.clone());
        let label = target
            .map_or(tr!("v3-office-choose-chat"), |(_, t, _)| t.as_str())
            .to_owned();
        page = page.child(
            card()
                .child(div().font_semibold().child(thread.title.clone()))
                .child(hint(tr!("v3-office-history-help")))
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(tr!("v3-office-adopt-to"))
                        .child(select(
                            "office-adopt-to",
                            label,
                            targets,
                            cx,
                            |s, value, _, cx| s.compare_destination(value, cx),
                        )),
                ),
        );
        let turns: Vec<_> = self
            .chat
            .iter()
            .rev()
            .filter(|t| {
                t.phase == fuzukue_v3::Phase::Done && !t.stopped && !t.reply.trim().is_empty()
            })
            .collect();
        if turns.is_empty() {
            return page.child(hint(tr!("v3-office-no-history")));
        }
        if let Some(other) = self
            .office
            .compare
            .as_ref()
            .filter(|_| destination.is_some())
        {
            let this = turns
                .iter()
                .find(|t| t.id == self.office.compare_from)
                .copied()
                .unwrap_or(turns[0]);
            let choices = turns
                .iter()
                .map(|t| (t.id.clone(), compact(&t.message, 40), this.id == t.id))
                .collect();
            let column = |id: &'static str, title: &'static str, message: &str, reply: &str| {
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(div().font_semibold().text_color(rgb(GREEN)).child(title))
                    .child(hint(compact(message, 120)))
                    .child(
                        v_flex().id(id).max_h(px(260.)).overflow_y_scroll().child(
                            div()
                                .flex_none()
                                .whitespace_normal()
                                .child(reply.to_owned()),
                        ),
                    )
            };
            page = page.child(
                card()
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(tr!("v3-office-compare"))
                            .child(select(
                                "office-compare",
                                this.message.clone(),
                                choices,
                                cx,
                                |s, val, _, _| {
                                    s.office.compare_from = val.to_owned();
                                },
                            )),
                    )
                    .child(
                        h_flex()
                            .items_start()
                            .gap_3()
                            .child(column(
                                "compare-source",
                                tr!("v3-office-current"),
                                &this.message,
                                &this.reply,
                            ))
                            .child(column(
                                "compare-target",
                                tr!("v3-office-latest"),
                                &other.message,
                                &other.reply,
                            )),
                    ),
            );
        }
        for turn in turns {
            let file = thread.key.clone();
            let from = thread.key.clone();
            let through = turn.id.clone();
            let id = turn.id.clone();
            let to = destination.clone();
            page = page.child(
                card()
                    .child(
                        div()
                            .font_semibold()
                            .whitespace_normal()
                            .child(compact(&turn.message, 200)),
                    )
                    .child(hint(compact(&turn.reply, 420)))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                control(
                                    format!("office-fork-{id}"),
                                    tr!("v3-office-fork"),
                                    cx,
                                    move |s, w, cx| {
                                        s.office_request(
                                            Action::Fork {
                                                file: file.clone(),
                                                through: through.clone(),
                                            },
                                            w,
                                            cx,
                                        );
                                    },
                                )
                                .disabled(self.office.busy),
                            )
                            .child(
                                control(
                                    format!("office-adopt-{id}"),
                                    tr!("v3-office-adopt"),
                                    cx,
                                    move |s, w, cx| {
                                        if let Some(file) = to.clone() {
                                            s.office_request(
                                                Action::Adopt {
                                                    file,
                                                    from: from.clone(),
                                                    turn: id.clone(),
                                                },
                                                w,
                                                cx,
                                            );
                                        }
                                    },
                                )
                                .disabled(self.office.busy || destination.is_none()),
                            ),
                    ),
            );
        }
        page
    }

    // Session files stay on this device. Only explicit import of a preview
    // sends the visible user/assistant exchanges to the desktop server.
    pub(super) fn browse_codex(&mut self, index: Option<usize>, cx: &mut Cx) {
        if self.office.busy {
            return;
        }
        let session = if let Some(index) = index {
            let Some(source) = self.office.sessions.get(index) else {
                return;
            };
            Some(source.clone())
        } else {
            None
        };
        self.office.busy = true;
        self.office.error.clear();
        cx.notify();
        cx.spawn(async move |desk, cx| {
            let result = smol::unblock(move || match session {
                Some(session) => {
                    codex_import::load(&session).map(|turns| (None, Some((session.title, turns))))
                }
                None => codex_import::recent().map(|items| (Some(items), None)),
            })
            .await;
            let _ = desk.update(cx, |s, cx| {
                s.office.busy = false;
                match result {
                    Ok((sessions, preview)) => {
                        if let Some(sessions) = sessions {
                            s.office.sessions = sessions;
                        }
                        s.office.preview = preview;
                        s.office.preview_start = 0;
                    }
                    Err(e) => s.office.error = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn import_page(&self, cx: &Cx) -> Div {
        let mut page = v_flex()
            .child(
                div()
                    .font_semibold()
                    .text_lg()
                    .child(tr!("v3-office-import")),
            )
            .child(hint(tr!("v3-office-import-help")));
        if let Some((title, turns)) = &self.office.preview {
            page = page.child(
                card()
                    .child(div().font_semibold().child(title.clone()))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                control("office-codex-back", tr!("v3-back-list"), cx, |s, _, _| {
                                    s.office.preview = None
                                })
                                .disabled(self.office.busy),
                            )
                            .child(
                                control(
                                    "office-codex-confirm",
                                    tr!("v3-office-import-now", count = turns.len()),
                                    cx,
                                    |s, w, cx| {
                                        if let Some((title, turns)) = s.office.preview.clone() {
                                            s.office_request(
                                                Action::Import { title, turns },
                                                w,
                                                cx,
                                            );
                                        }
                                    },
                                )
                                .primary()
                                .disabled(self.office.busy || turns.is_empty()),
                            ),
                    ),
            );
            const PER_PAGE: usize = 16;
            let start = self.office.preview_start;
            let end = turns.len().min(start + PER_PAGE);
            if turns.len() > PER_PAGE {
                page = page.child(
                    h_flex()
                        .gap_2()
                        .child(
                            control("office-codex-prev", tr!("v3-review-prev"), cx, |s, _, _| {
                                s.office.preview_start =
                                    s.office.preview_start.saturating_sub(PER_PAGE);
                            })
                            .disabled(start == 0),
                        )
                        .child(hint(format!("{}–{} / {}", start + 1, end, turns.len())))
                        .child(
                            control("office-codex-next", tr!("v3-review-next"), cx, |s, _, _| {
                                s.office.preview_start += PER_PAGE;
                            })
                            .disabled(end >= turns.len()),
                        ),
                );
            }
            for exchange in turns.iter().skip(start).take(PER_PAGE) {
                page = page.child(
                    card()
                        .child(
                            div()
                                .font_semibold()
                                .whitespace_normal()
                                .child(exchange.message.clone()),
                        )
                        .child(hint(exchange.reply.clone())),
                );
            }
            return page;
        }
        page = page.child(
            h_flex().child(
                control("office-codex-reload", tr!("v3-reload"), cx, |s, _, cx| {
                    s.browse_codex(None, cx)
                })
                .disabled(self.office.busy),
            ),
        );
        if self.office.sessions.is_empty() && !self.office.busy {
            page = page.child(card().child(hint(tr!("v3-office-no-sessions"))));
        }
        for (index, session) in self.office.sessions.iter().enumerate() {
            page = page.child(
                card()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_semibold()
                                    .child(session.title.clone()),
                            )
                            .child(
                                control(
                                    format!("office-codex-{index}"),
                                    tr!("v3-office-preview"),
                                    cx,
                                    move |s, _, cx| s.browse_codex(Some(index), cx),
                                )
                                .disabled(self.office.busy),
                            ),
                    )
                    .child(hint(session.path.to_string_lossy().into_owned())),
            );
        }
        page
    }
}
