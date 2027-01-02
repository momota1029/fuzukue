use super::*;
use crate::uploads::{DeleteReview, Preview};
use gpui_kit::{
    component::button::{Button, ButtonVariants as _},
    img, ObjectFit,
};

use fuzukue_v3::{InboxAction, InboxItem, Retention, INBOX_MINUTES, TRASH_MS};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};

#[derive(Clone)]
enum PolicyMenu {
    Default,
    Next,
    Pending(usize, String),
    Sent(String),
}

fn duration(n: u64) -> String {
    if n >= 1440 && n % 1440 == 0 {
        format!("{}{}", n / 1440, tr!("v3-inbox-days"))
    } else if n >= 60 && n % 60 == 0 {
        format!("{}{}", n / 60, tr!("v3-inbox-hours"))
    } else {
        format!("{}{}", n, tr!("v3-inbox-minutes"))
    }
}

fn policy_text(p: Retention) -> String {
    match p {
        Retention::Normal => tr!("v3-inbox-normal").to_owned(),
        Retention::Pinned => format!("⚑ {}", tr!("v3-inbox-pin")),
        Retention::Minutes(n) => duration(u64::from(n)),
    }
}

fn time_left(end: u64, now: u64) -> String {
    let minutes = end.saturating_sub(now).div_ceil(60_000);
    let mut text = duration(minutes);
    if minutes > 1440 && minutes % 1440 != 0 {
        text = format!(
            "{} {}",
            duration(minutes / 1440 * 1440),
            duration(minutes % 1440)
        );
    } else if minutes > 60 && minutes % 60 != 0 {
        text = format!("{} {}", duration(minutes / 60 * 60), duration(minutes % 60));
    }
    format!("{} {}", tr!("v3-inbox-left"), text)
}

impl Desk {
    fn policy_menu(&self, id: String, title: String, target: PolicyMenu, cx: &Cx) -> AnyElement {
        let desk = cx.weak_entity();
        let room = self.room_key();
        let base = self.known.chat.clone();
        Button::new(id)
            .ghost()
            .label(format!("{title} ▾"))
            .accessibility_label(tr!("v3-inbox-choice"))
            .dropdown_menu_with_anchor(gpui_kit::Anchor::TopRight, move |mut menu, _, _| {
                let mut choices = vec![Some(Retention::Normal), Some(Retention::Pinned)];
                choices.extend(INBOX_MINUTES.iter().map(|&m| Some(Retention::Minutes(m))));
                if matches!(&target, PolicyMenu::Next | PolicyMenu::Pending(..)) {
                    choices.insert(0, None);
                }
                for choice in choices {
                    let text = choice
                        .map(policy_text)
                        .unwrap_or_else(|| tr!("v3-inbox-inherit").to_owned());
                    let desk = desk.clone();
                    let room = room.clone();
                    let base = base.clone();
                    let target = target.clone();
                    menu = menu.item(PopupMenuItem::new(text).on_click(move |_, _, cx| {
                        let _ = desk.update(cx, |s, cx| {
                            if s.room_key() != room || s.archive.is_some() || s.sending {
                                return;
                            }
                            match &target {
                                PolicyMenu::Pending(i, name) => {
                                    s.uploads.set_policy(&room, *i, name, choice);
                                }
                                PolicyMenu::Next => {
                                    if let Some(p) = choice {
                                        s.uploads.once.insert(room.clone(), p);
                                    } else {
                                        s.uploads.once.remove(&room);
                                    }
                                }
                                PolicyMenu::Sent(name) if s.known.chat == base => {
                                    if let Some(p) = choice {
                                        s.manage_files(vec![name.clone()], InboxAction::Set(p), cx);
                                    }
                                }
                                PolicyMenu::Default if s.known.chat == base => {
                                    if let Some(p) = choice {
                                        s.manage_files(vec![], InboxAction::Default(p), cx);
                                    }
                                }
                                _ => return,
                            }
                            cx.notify();
                        });
                    }));
                }
                menu
            })
            .into_any_element()
    }

    fn manage_files(&mut self, names: Vec<String>, action: InboxAction, cx: &mut Cx) {
        if self.archive.is_some() || self.uploads.organizer.settings.is_none() {
            return;
        }
        self.uploads.organizer.review = None;
        let op = sync::Operation::ManageInbox(self.known.chat.clone(), names, action);
        self.schedule(op, cx);
    }

    fn review_delete_button(&self, id: &str, items: &[&InboxItem], cx: &Cx) -> AnyElement {
        let o = &self.uploads.organizer;
        let review = DeleteReview {
            room: self.room_key(),
            base: self.known.chat.clone(),
            trash: o.trash,
            bulk: o.bulk,
            files: items.iter().map(|i| (i.name.clone(), i.bytes)).collect(),
        };
        let title = if o.trash {
            tr!("v3-inbox-purge")
        } else {
            tr!("v3-inbox-now")
        };
        btn(id, title, false, cx, move |s, _, _| {
            if s.can_review(&review) {
                s.uploads.organizer.review = Some(review.clone());
            }
        })
    }

    fn can_review(&self, review: &DeleteReview) -> bool {
        self.archive.is_none()
            && !self.chat.last().is_some_and(|t| t.phase.active())
            && self
                .uploads
                .organizer
                .matches_review(review, &self.room_key(), &self.known.chat)
    }

    fn delete_review(&self, review: &DeleteReview, cx: &Cx) -> AnyElement {
        let total: usize = review.files.iter().map(|(_, bytes)| *bytes).sum();
        let summary = format!(
            "{} {} · {}",
            tr!("v3-inbox-total"),
            review.files.len(),
            size_label(total)
        );
        let warning = if review.trash {
            tr!("v3-inbox-purge-warning")
        } else {
            tr!("v3-inbox-now-warning")
        };
        let mut body = v_flex()
            .id("inbox-review")
            .p_3()
            .flex_1()
            .min_h_0()
            .gap_2()
            .overflow_y_scroll()
            .child(btn(
                "inbox-cancel-top",
                tr!("v3-inbox-cancel"),
                false,
                cx,
                |s, _, _| s.uploads.organizer.review = None,
            ))
            .child(div().font_semibold().child(summary.clone()))
            .child(div().whitespace_normal().child(warning));
        for (name, bytes) in &review.files {
            body = body.child(line()).child(
                v_flex()
                    .flex_none()
                    .gap_1()
                    .child(div().whitespace_normal().child(name.clone()))
                    .child(label(size_label(*bytes))),
            );
        }
        let expected = review.clone();
        body = body.child(line()).child(label(summary)).child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .flex_none()
                .child(btn(
                    "inbox-cancel",
                    tr!("v3-inbox-cancel"),
                    false,
                    cx,
                    |s, _, _| s.uploads.organizer.review = None,
                ))
                .child(btn(
                    "inbox-confirm-delete",
                    tr!("v3-inbox-purge"),
                    false,
                    cx,
                    move |s, _, cx| {
                        if s.uploads.organizer.review.as_ref() != Some(&expected)
                            || !s.can_review(&expected)
                        {
                            return;
                        }
                        let action = if expected.trash {
                            InboxAction::Purge
                        } else {
                            InboxAction::DeleteNow
                        };
                        let names = expected
                            .files
                            .iter()
                            .map(|(name, _)| name.clone())
                            .collect();
                        s.manage_files(names, action, cx);
                    },
                )),
        );
        scroll::Panel {
            id: format!(
                "inbox-review-{}-{}-{}",
                review.room,
                review.base,
                review.files.len()
            ),
            body,
        }
        .into_any_element()
    }

    fn file_controls(&self, rows: &[&InboxItem], cx: &Cx) -> AnyElement {
        let o = &self.uploads.organizer;
        let settings = o.settings.as_ref().unwrap();
        let mut bar = v_flex().gap_1().flex_none();
        let busy = self.chat.last().is_some_and(|t| t.phase.active());
        let bin = o.trash;
        let mut nav = h_flex()
            .flex_wrap()
            .gap_1()
            .child(btn(
                "inbox-live",
                tr!("v3-inbox-live"),
                !bin,
                cx,
                |s, _, _| {
                    let o = &mut s.uploads.organizer;
                    o.trash = false;
                    o.age = 0;
                    o.bulk = false;
                    o.selected.clear();
                },
            ))
            .child(btn(
                "inbox-trash",
                format!("{} ({})", tr!("v3-inbox-bin"), settings.trash.len()),
                bin,
                cx,
                |s, _, _| {
                    let o = &mut s.uploads.organizer;
                    o.trash = true;
                    o.bulk = false;
                    o.age = 0;
                    o.selected.clear();
                },
            ));
        if !bin && !busy {
            nav = nav.child(btn(
                "inbox-organize",
                if o.bulk {
                    tr!("v3-inbox-finish")
                } else {
                    tr!("v3-inbox-manage")
                },
                o.bulk,
                cx,
                |s, _, _| {
                    let o = &mut s.uploads.organizer;
                    o.bulk = !o.bulk;
                    o.selected.clear();
                    o.age = 0;
                },
            ));
        }
        bar = bar.child(nav);
        if bin {
            bar = bar.child(label(tr!("v3-inbox-hint")).whitespace_normal());
        } else {
            let room = self.room_key();
            let once = self
                .uploads
                .once
                .get(&room)
                .copied()
                .unwrap_or(settings.default);
            bar = bar.child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(self.policy_menu(
                        "inbox-once".into(),
                        format!("{} · {}", tr!("v3-inbox-next"), policy_text(once)),
                        PolicyMenu::Next,
                        cx,
                    ))
                    .when(!busy, |d| {
                        d.child(self.policy_menu(
                            "inbox-default".into(),
                            format!(
                                "{} · {}",
                                tr!("v3-inbox-def"),
                                policy_text(settings.default)
                            ),
                            PolicyMenu::Default,
                            cx,
                        ))
                    }),
            );
            bar = bar.child(label(tr!("v3-inbox-hint2")).whitespace_normal());
        }
        if busy {
            return bar
                .child(label(tr!("v3-inbox-busy")).whitespace_normal())
                .into_any_element();
        }
        if o.bulk && !bin {
            let mut order = h_flex().flex_wrap();
            for (n, title) in [
                tr!("v3-inbox-order"),
                tr!("v3-inbox-old"),
                tr!("v3-inbox-large"),
            ]
            .into_iter()
            .enumerate()
            {
                order = order.child(btn(
                    &format!("inbox-order-{n}"),
                    title,
                    o.sort == n as u8,
                    cx,
                    move |s, _, _| s.uploads.organizer.sort = n as u8,
                ));
            }
            let mut filter = h_flex().flex_wrap();
            for days in [0u64, 30, 90] {
                let text = if days == 0 {
                    tr!("v3-inbox-all").to_owned()
                } else {
                    format!("{}{}", days, tr!("v3-inbox-older"))
                };
                filter = filter.child(btn(
                    &format!("inbox-days-{days}"),
                    text,
                    o.age == days,
                    cx,
                    move |s, _, _| {
                        s.uploads.organizer.age = days;
                        s.uploads.organizer.selected.clear();
                    },
                ));
            }
            bar = bar
                .child(order)
                .child(filter)
                .child(label(tr!("v3-inbox-pinhelp")).whitespace_normal());
            if self.uploads.items.iter().any(|f| f.added_ms == 0) {
                bar = bar.child(label(tr!("v3-inbox-history")).whitespace_normal());
            }
        }
        if o.bulk || bin {
            let eligible: Vec<_> = rows
                .iter()
                .copied()
                .filter(|i| i.retention != Retention::Pinned)
                .collect();
            let chosen: Vec<_> = eligible
                .iter()
                .copied()
                .filter(|i| o.selected.contains(&i.name))
                .collect();
            let bytes = chosen.iter().map(|i| i.bytes).sum::<usize>();
            let mut selection = h_flex().flex_wrap().gap_1().child(label(format!(
                "{} {} · {}",
                tr!("v3-inbox-total"),
                chosen.len(),
                size_label(bytes)
            )));
            if !eligible.is_empty() {
                let all = chosen.len() == eligible.len();
                let title = if all {
                    tr!("v3-inbox-clear-all")
                } else {
                    tr!("v3-inbox-select-all")
                };
                let visible: Vec<_> = eligible.iter().map(|i| i.name.clone()).collect();
                selection =
                    selection.child(btn("inbox-toggle-all", title, false, cx, move |s, _, _| {
                        let o = &mut s.uploads.organizer;
                        o.selected.clear();
                        if !all {
                            o.selected.extend(visible.iter().cloned());
                        }
                    }));
            }
            bar = bar.child(selection);
            if !chosen.is_empty() {
                let names: Vec<_> = chosen.iter().map(|i| i.name.clone()).collect();
                let primary = if bin {
                    btn(
                        "inbox-restore",
                        tr!("v3-inbox-restore"),
                        true,
                        cx,
                        move |s, _, cx| s.manage_files(names.clone(), InboxAction::Restore, cx),
                    )
                } else {
                    btn(
                        "inbox-trash-selected",
                        tr!("v3-inbox-trash"),
                        true,
                        cx,
                        move |s, _, cx| s.manage_files(names.clone(), InboxAction::Trash, cx),
                    )
                };
                bar = bar.child(
                    h_flex()
                        .flex_wrap()
                        .gap_1()
                        .child(primary)
                        .child(self.review_delete_button("inbox-delete-selected", &chosen, cx)),
                );
            }
        }
        bar.into_any_element()
    }

    fn file_actions(&self, item: &InboxItem, i: usize, now: u64, cx: &Cx) -> AnyElement {
        let o = &self.uploads.organizer;
        let name = item.name.clone();
        let mut actions = h_flex().flex_wrap().gap_1();
        if let Some(t) = item.trashed_ms {
            actions = actions.child(label(time_left(t.saturating_add(TRASH_MS), now)));
        } else if let Some(t) = item.expires_ms {
            actions = actions.child(label(time_left(t, now)));
        } else if item.added_ms == 0 {
            actions = actions.child(label(tr!("v3-inbox-unknown")));
        }
        if self.chat.last().is_some_and(|t| t.phase.active()) {
            return actions
                .child(label(policy_text(item.retention)))
                .into_any_element();
        }
        if item.retention == Retention::Pinned {
            actions = actions.child(label(policy_text(item.retention))).child(btn(
                &format!("inbox-unpin-{i}"),
                tr!("v3-inbox-unpin"),
                false,
                cx,
                move |s, _, cx| {
                    s.manage_files(vec![name.clone()], InboxAction::Set(Retention::Normal), cx)
                },
            ));
        } else if o.bulk || o.trash {
            let on = o.selected.contains(&name);
            actions = actions.child(btn(
                &format!("inbox-select-{i}"),
                if on {
                    tr!("v3-inbox-clear")
                } else {
                    tr!("v3-inbox-select")
                },
                on,
                cx,
                move |s, _, _| {
                    let o = &mut s.uploads.organizer;
                    if !o.selected.remove(&name) {
                        o.selected.insert(name.clone());
                    }
                },
            ));
        } else {
            let pin = name.clone();
            let trash = name.clone();
            actions = actions
                .child(self.policy_menu(
                    format!("inbox-policy-{i}"),
                    policy_text(item.retention),
                    PolicyMenu::Sent(name.clone()),
                    cx,
                ))
                .child(btn(
                    &format!("inbox-pin-{i}"),
                    tr!("v3-inbox-pin"),
                    false,
                    cx,
                    move |s, _, cx| {
                        s.manage_files(vec![pin.clone()], InboxAction::Set(Retention::Pinned), cx)
                    },
                ))
                .child(btn(
                    &format!("inbox-delete-{i}"),
                    tr!("v3-inbox-trash"),
                    false,
                    cx,
                    move |s, _, cx| s.manage_files(vec![trash.clone()], InboxAction::Trash, cx),
                ))
                .child(self.review_delete_button(&format!("inbox-now-{i}"), &[item], cx));
        }
        actions.into_any_element()
    }
}

impl Desk {
    pub(super) fn attachment_chips(&self, cx: &Cx) -> AnyElement {
        let mut row = h_flex()
            .id("pending-files")
            .w_full()
            .h(px(56.))
            .overflow_x_scroll()
            .gap_2();
        for (index, p) in self.uploads.pending(&self.room_key()).iter().enumerate() {
            row = row.child(
                h_flex()
                    .flex_none()
                    .rounded_md()
                    .bg(rgb(SOFT))
                    .px_2()
                    .py_1()
                    .gap_2()
                    .when_some(p.image.clone(), |d, i| {
                        d.child(img(i).size(px(42.)).object_fit(ObjectFit::Contain))
                    })
                    .child(
                        v_flex()
                            .max_w(px(180.))
                            .child(div().truncate().child(p.upload.name.clone()))
                            .child(label(size_label(p.bytes))),
                    )
                    .when_some(self.uploads.organizer.settings.as_ref(), |d, settings| {
                        d.child(self.policy_menu(
                            format!("pending-policy-{index}"),
                            policy_text(p.upload.retention.unwrap_or(settings.default)),
                            PolicyMenu::Pending(index, p.upload.name.clone()),
                            cx,
                        ))
                    })
                    .child(
                        Button::new(format!("remove-attachment-{index}"))
                            .ghost()
                            .label("×")
                            .accessibility_label(tr!("v3-remove-file"))
                            .tooltip(tr!("v3-remove-file"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.uploads.remove(&s.room_key(), index);
                                cx.notify();
                            })),
                    ),
            );
        }
        row.into_any_element()
    }

    pub(super) fn preview_panel(&self, cx: &Cx) -> AnyElement {
        let mut body = v_flex()
            .id("preview-file")
            .p_3()
            .flex_1()
            .min_h_0()
            .gap_3()
            .overflow_y_scroll();
        let (name, preview) = self.uploads.preview.as_ref().unwrap();
        body = body.child(
            h_flex()
                .w_full()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(name.clone()),
                )
                .child(btn("close-attachment", "×", false, cx, |s, _, _| {
                    s.uploads.close_preview()
                })),
        );
        let body = body.child(match preview {
            Preview::Loading => label(tr!("v3-loading-attachments")).into_any_element(),
            Preview::Image(image) => img(image.clone())
                .w_full()
                .h(px(260.))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Preview::Text(text) => {
                gpui_kit::base::text::TextView::plain("file-excerpt", text.clone())
                    .w_full()
                    .min_w_0()
                    .into_any_element()
            }
        });
        scroll::Panel {
            id: format!("preview-{}-{name}", self.room_key()),
            body,
        }
        .into_any_element()
    }
    pub(super) fn chat_files(&self, cx: &Cx) -> AnyElement {
        let mut body = v_flex()
            .id("chat-files")
            .p_3()
            .flex_1()
            .min_h_0()
            .gap_3()
            .overflow_y_scroll();
        if self.uploads.preview.is_some() {
            return self.preview_panel(cx);
        }
        if let Some(review) = &self.uploads.organizer.review {
            if self.can_review(review) {
                return self.delete_review(review, cx);
            }
        }
        let items = if let Some((_, items)) = &self.archive {
            body = body.child(label(tr!("v3-previous-chat")));
            items
        } else {
            &self.uploads.items
        };
        if is_dialogue(&self.file)
            && (!self.project().is_empty()
                || self
                    .tabs
                    .desktop_projects
                    .as_ref()
                    .is_some_and(|roots| !roots.is_empty())
                || self.desktop_chat(cx).is_some_and(|chat| chat.has_peers()))
        {
            body = body.child(btn(
                "migration",
                tr!("v3-migrate"),
                false,
                cx,
                |s, w, cx| s.compose_request(tr!("v3-migrate-prompt"), w, cx),
            ));
        }
        if self.research_thread() {
            let notebook = self.notebook();
            body = body
                .child(
                    v_flex()
                        .flex_none()
                        .gap_1()
                        .child(label(tr!("v3-study-files")))
                        .child(btn(
                            "research-material",
                            format!("＋ {}", tr!("v3-attachments")),
                            false,
                            cx,
                            |s, w, cx| s.pick_attachment(w, cx),
                        ))
                        .child(btn(
                            "choose-notebook",
                            tr!("v3-study-notebook"),
                            true,
                            cx,
                            |s, w, cx| s.choose_notebook(w, cx),
                        ))
                        .when(!notebook.is_empty(), |panel| {
                            let path = notebook.to_owned();
                            let mut panel = panel
                                .child(div().text_sm().whitespace_normal().child(path.clone()))
                                .child(
                                    h_flex()
                                        .flex_wrap()
                                        .child(btn(
                                            "see-notebook",
                                            tr!("v3-open"),
                                            false,
                                            cx,
                                            move |s, w, cx| {
                                                s.open_as(
                                                    s.servers.current,
                                                    "research".into(),
                                                    path.clone(),
                                                    w,
                                                    cx,
                                                )
                                            },
                                        ))
                                        .child(btn(
                                            "stop-notebook",
                                            tr!("v3-study-off"),
                                            false,
                                            cx,
                                            |s, _, cx| {
                                                s.schedule(
                                                    sync::Operation::SetNotebook {
                                                        previous: s.notebook().into(),
                                                        notebook: String::new(),
                                                    },
                                                    cx,
                                                )
                                            },
                                        )),
                                );
                            if let Some(turn) = self
                                .chat
                                .iter()
                                .rev()
                                .find(|t| t.notebook == notebook && t.journal.is_some())
                            {
                                let id = turn.id.clone();
                                panel = panel.child(btn(
                                    "undo-record",
                                    tr!("v3-undo-entry"),
                                    false,
                                    cx,
                                    move |s, _, cx| {
                                        s.schedule(sync::Operation::UndoRecord(id.clone()), cx)
                                    },
                                ));
                            }
                            panel
                        }),
                )
                .child(line());
        }
        if self.archive.is_none() && !self.file.is_empty() && !is_dialogue(&self.file) {
            body = body.child(btn(
                "save-folder-copy",
                tr!("v3-folder-copy"),
                false,
                cx,
                |s, w, cx| s.copy_folder(w, cx),
            ));
        }
        let o = &self.uploads.organizer;
        let settings = o.settings.as_ref().filter(|_| self.archive.is_none());
        let mut now = 0;
        let mut rows: Vec<_> = items.iter().rev().collect();
        if let Some(settings) = settings {
            now = o.display_time();
            if o.trash {
                rows = settings.trash.iter().collect();
                rows.sort_by_key(|i| i.trashed_ms);
            } else if o.bulk {
                if o.age != 0 {
                    rows.retain(|i| {
                        i.added_ms != 0 && now.saturating_sub(i.added_ms) >= o.age * 86_400_000
                    });
                }
                match o.sort {
                    1 => rows.sort_by_key(|i| (i.added_ms == 0, i.added_ms)),
                    2 => rows.sort_by_key(|i| std::cmp::Reverse(i.bytes)),
                    _ => rows.sort_by_key(|i| std::cmp::Reverse(i.added_ms)),
                }
            }
            // A stable partition keeps pins above other files in every sort.
            rows.sort_by_key(|i| i.retention != Retention::Pinned);
            body = body.child(self.file_controls(&rows, cx)).child(line());
        } else if self.archive.is_none() {
            body = body.child(label(tr!("v3-keep-files")).whitespace_normal());
            body = body.child(label(tr!("v3-inbox-old-server")).whitespace_normal());
        }
        if rows.is_empty() {
            let hint = if settings.is_some() && (o.trash || o.age != 0) {
                tr!("v3-inbox-empty")
            } else {
                tr!("v3-files-empty")
            };
            body = body.child(div().whitespace_normal().child(hint));
        }
        for (index, item) in rows.into_iter().enumerate() {
            if item.trashed_ms.is_some() {
                body = body
                    .child(
                        v_flex()
                            .flex_none()
                            .p_2()
                            .gap_1()
                            .child(div().font_semibold().truncate().child(item.name.clone()))
                            .child(label(size_label(item.bytes)))
                            .child(self.file_actions(item, index, now, cx)),
                    )
                    .child(line());
                continue;
            }
            let selected = item.clone();
            body = body.child(
                v_flex()
                    .id(format!("inbox-file-{index}"))
                    .gap_1()
                    .p_2()
                    .flex_none()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(LINE))
                    .hover(|d| d.bg(rgb(SOFT)))
                    .cursor_pointer()
                    .child(div().font_semibold().truncate().child(item.name.clone()))
                    .child(label(format!(
                        "{}   ·   {}   ·   {}",
                        size_label(item.bytes),
                        item.mime,
                        tr!("v3-open-attachment")
                    )))
                    .when(item.mime == "application/octet-stream", |d| {
                        d.child(label(tr!("v3-binary")).whitespace_normal())
                    })
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.preview_attachment(selected.clone(), cx)),
                    ),
            );
            if settings.is_some() {
                body = body
                    .child(self.file_actions(item, index, now, cx))
                    .child(line());
            }
        }
        scroll::Panel {
            id: format!("files-{}", self.room_key()),
            body,
        }
        .into_any_element()
    }
}

fn size_label(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f32 / 1024.)
    } else {
        format!("{:.1} MiB", bytes as f32 / (1024. * 1024.))
    }
}
