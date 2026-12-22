use super::*;

fn descriptor(r: &CardRow) -> String {
    let mut notes = vec![r.kind.as_str()];
    if let Some(status) = r.status.as_ref().or(r.role.as_ref()) {
        notes.push(status);
    }
    if !r.section.is_empty() {
        notes.push(&r.section);
    }
    let mut info = notes.join("  ·  ");
    if let Some(position) = r.proof_position {
        info.push_str(&format!(
            "  ·  {}",
            tr!("v3-card-later", position = position)
        ));
    }
    if !r.warnings.is_empty() {
        info.push_str(&format!("  ·  {}", r.warnings.join("  ·  ")));
    }
    info
}

impl WritingCards {
    pub(crate) fn bar(&self, busy: bool, cx: &Cx) -> AnyElement {
        let mut title = self.project.clone();
        if let Some((deck, _)) = &self.index {
            if !deck.is_empty() {
                title.push('/');
                title.push_str(deck);
            }
        }
        bar()
            .child(tr!("v3-writing-cards"))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .when(!busy && self.doc.is_none(), |d| {
                let Some(manuscript) = self.manuscript.clone() else {
                    return d;
                };
                let project = self.project.clone();
                let name = fuzukue_v3::leaf(&manuscript.path).to_string();
                d.child(btn(
                    "cards-reopen",
                    tr!("v3-card-reopen", name = name),
                    false,
                    cx,
                    move |s, w, cx| {
                        if s.busy()
                            || s.card_dirty(cx)
                            || w.has_marked_text(cx)
                            || s.project() != project
                        {
                            return;
                        }
                        s.writing_cards = None;
                        s.open_project_document(
                            project.clone(),
                            manuscript.path.clone(),
                            manuscript.revision.clone(),
                            "studio".into(),
                            w,
                            cx,
                        );
                    },
                ))
            })
            .when(!busy, |d| {
                if self
                    .doc
                    .as_ref()
                    .is_some_and(|doc| doc.discard && doc.dirty(cx))
                {
                    d.child(btn(
                        "discard-close-cards",
                        tr!("v3-card-discard-close"),
                        false,
                        cx,
                        |s, w, cx| {
                            if !s.busy() && !w.has_marked_text(cx) {
                                s.writing_cards = None;
                                w.blur(cx);
                            }
                        },
                    ))
                } else {
                    d.child(btn(
                        "close-cards",
                        tr!("v3-close"),
                        false,
                        cx,
                        |s, w, cx| s.leave_card(true, w, cx),
                    ))
                }
            })
            .into_any_element()
    }

    pub(crate) fn render(&self, busy: bool, cx: &mut Cx) -> AnyElement {
        let mut panel = v_flex().size_full().gap_2().p_3();
        if !self.note.is_empty() {
            panel = panel.child(
                label(self.note.clone())
                    .whitespace_normal()
                    .text_color(rgb(if self.error { 0x994822 } else { GREEN })),
            );
        }
        if let Some(doc) = &self.doc {
            return doc.render(panel, busy, cx);
        }
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let mut top = h_flex().gap_2().h(px(32.));
        let mut items = vec![];
        if let Some((deck, rows)) = &self.index {
            if !busy && self.decks.len() > 1 {
                top = top.child(btn(
                    "choose-deck",
                    tr!("v3-card-decks"),
                    false,
                    cx,
                    |s, w, cx| s.card_query(CardQuery::Decks, None, w, cx),
                ));
            }
            for r in rows {
                let meta = descriptor(r);
                let label = format!("{}  ·  {}", r.id, r.title);
                if !filter.is_empty() && !format!("{label} {meta}").to_lowercase().contains(&filter)
                {
                    continue;
                }
                items.push((
                    r.position,
                    label,
                    meta,
                    r.path.clone(),
                    !r.warnings.is_empty(),
                ));
            }
            top = top
                .child(div().flex_1().min_w_0().child(Search::new(&self.filter)))
                .child(label(tr!("v3-card-count", count = items.len())));
            if !busy && !rows.is_empty() {
                let path = if deck.is_empty() { "." } else { deck.as_str() };
                let command = format!("/cards-yu {} :: {path}", self.project);
                top = top.child(btn(
                    "cards-manuscript",
                    tr!("v3-card-manuscript"),
                    false,
                    cx,
                    move |s, w, cx| {
                        if w.has_marked_text(cx) || s.card_dirty(cx) || s.busy() {
                            return;
                        }
                        if s.prompt.read(cx).text().len() != 0 {
                            if let Some(cards) = &mut s.writing_cards {
                                cards.error = true;
                                cards.note = tr!("v3-card-prompt-in-use").into();
                            }
                            cx.notify();
                            return;
                        }
                        s.writing_cards = None;
                        s.compose_request(&command, w, cx);
                    },
                ));
            }
        } else {
            top = top.child(div().font_semibold().flex_1().child(tr!("v3-card-decks")));
            for path in &self.decks {
                let display = if path.is_empty() {
                    self.project.clone()
                } else {
                    path.clone()
                };
                items.push((None, display, String::new(), path.clone(), false))
            }
        }
        let in_deck = self.index.is_some();
        if !busy {
            top = top.child(btn(
                "refresh-cards",
                tr!("v3-reload"),
                false,
                cx,
                |s, w, cx| s.card_query(CardQuery::Decks, None, w, cx),
            ));
        }
        panel = panel.child(top).child(line());
        if items.is_empty() && !busy {
            if !self.error {
                let note = if !filter.is_empty() && in_deck {
                    tr!("v3-card-no-results")
                } else {
                    tr!("v3-card-empty")
                };
                panel = panel.child(label(note).whitespace_normal());
            }
            return panel.into_any_element();
        }
        let owner = cx.weak_entity();
        let list = uniform_list("card-index", items.len(), move |range, _, _| {
            range
                .map(|id| {
                    let (position, title, meta, path, warning) = items[id].clone();
                    let open = owner.clone();
                    h_flex()
                        .id(("open-card", id))
                        .w_full()
                        .h(px(58.))
                        .gap_2()
                        .px_2()
                        .rounded_md()
                        .when(!busy, |d| {
                            d.cursor_pointer().hover(|d| d.bg(rgb(SOFT))).on_click(
                                move |_, w, cx| {
                                    let query = if in_deck {
                                        CardQuery::Read { path: path.clone() }
                                    } else {
                                        CardQuery::Index {
                                            deck: path.clone(),
                                            offset: 0,
                                        }
                                    };
                                    let _ =
                                        open.update(cx, |s, cx| s.card_query(query, None, w, cx));
                                },
                            )
                        })
                        .child(
                            div()
                                .w(px(36.))
                                .text_color(rgb(GREEN))
                                .child(position.map_or("·".into(), |n| n.to_string())),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(div().truncate().child(title))
                                .when(!meta.is_empty(), |d| {
                                    d.child(
                                        label(meta)
                                            .truncate()
                                            .when(warning, |d| d.text_color(rgb(0x965727))),
                                    )
                                }),
                        )
                        .child(label("›"))
                })
                .collect::<Vec<_>>()
        })
        .flex_1()
        .min_h_0()
        .h_full();
        panel.child(list).into_any_element()
    }
}

impl Document {
    fn render(&self, mut panel: Div, busy: bool, cx: &mut Cx) -> AnyElement {
        let dirty = self.dirty(cx);
        let mut top = h_flex().gap_1().h(px(32.));
        if !busy {
            top = top.child(btn(
                "back-cards",
                tr!("v3-back-list"),
                false,
                cx,
                |s, w, cx| s.leave_card(false, w, cx),
            ));
        }
        top = top.child(
            div()
                .font_semibold()
                .min_w_0()
                .flex_1()
                .truncate()
                .child(self.row.id.clone()),
        );
        if !busy {
            if let Some((edit, _)) = &self.review {
                let edit = edit.clone();
                top = top
                    .child(btn(
                        "resume-card",
                        tr!("v3-card-body"),
                        false,
                        cx,
                        |s, w, cx| s.card_toggle(w, cx),
                    ))
                    .child(btn(
                        "apply-card",
                        tr!("v3-apply-action"),
                        true,
                        cx,
                        move |s, w, cx| {
                            s.card_query(
                                CardQuery::Read {
                                    path: edit.path.clone(),
                                },
                                Some(edit.clone()),
                                w,
                                cx,
                            )
                        },
                    ));
            } else {
                let path = self.row.path.clone();
                if !dirty {
                    let prompt = tr!("v3-card-prompt", path = path.clone()).to_string();
                    top = top.child(btn(
                        "ask-card",
                        tr!("v3-card-ask"),
                        false,
                        cx,
                        move |s, w, cx| {
                            if w.has_marked_text(cx) || s.card_dirty(cx) {
                                return;
                            }
                            s.writing_cards = None;
                            s.compose_request(&prompt, w, cx);
                        },
                    ));
                }
                if !dirty || self.discard {
                    top = top.child(btn(
                        "reload-card",
                        if dirty {
                            tr!("v3-card-revert")
                        } else {
                            tr!("v3-reload")
                        },
                        false,
                        cx,
                        move |s, w, cx| {
                            s.card_query(CardQuery::Read { path: path.clone() }, None, w, cx)
                        },
                    ));
                }
                top = top.child(btn(
                    "card-meta",
                    if self.show_meta {
                        tr!("v3-card-body")
                    } else {
                        tr!("v3-card-meta")
                    },
                    false,
                    cx,
                    |s, w, cx| s.card_toggle(w, cx),
                ));
                if !self.show_meta && dirty {
                    top = top.child(btn(
                        "review-card",
                        tr!("v3-card-review"),
                        true,
                        cx,
                        |s, w, cx| s.preview_card(w, cx),
                    ));
                }
            }
        }
        panel = panel
            .child(top)
            .child(
                div()
                    .font_semibold()
                    .truncate()
                    .child(self.row.title.clone()),
            )
            .child(label(descriptor(&self.row)).truncate())
            .child(line());
        let editor = if let Some((_, diff)) = &self.review {
            panel = panel.child(label(tr!("v3-card-review-note")).whitespace_normal());
            Editor::new(diff).readonly(true)
        } else if self.show_meta {
            Editor::new(&self.meta).readonly(true)
        } else {
            Editor::new(&self.body).readonly(busy)
        };
        panel
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(editor.w_full().h(relative(1.))),
            )
            .child(label(self.row.path.clone()).truncate())
            .into_any_element()
    }
}
