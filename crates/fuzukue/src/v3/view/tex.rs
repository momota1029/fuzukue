//! Synchronize the current, already migrated manuscript. The desktop only
//! names a server document. The server resolves the entry and validates
//! every revision before committing.
use super::{editor::Follow, *};
use fuzukue_v3::migration::{TexCommand, TexConflict, TexReport, TexSide};

#[derive(Default)]
pub(crate) struct TexState {
    pub paired: bool,
    pub writing: bool,
    polling: bool,
    next: Option<Instant>,
    manual: Option<TexCommand>,
    incoming: Option<String>,
    attempted: Option<String>,
    review: Option<Review>,
    open: bool,
    changed: Vec<String>,
    missing: Vec<String>,
    outgoing: bool,
    failed: bool,
    message: Option<(Instant, &'static str)>,
}

struct Review {
    ticket: String,
    conflicts: Vec<TexConflict>,
    choices: Vec<TexSide>,
}

impl TexState {
    pub(crate) fn reviewing(&self) -> bool {
        self.open && self.review.is_some()
    }
    pub(crate) fn reset_watch(&mut self) {
        self.next = None;
        self.incoming = None;
        self.attempted = None;
        self.changed.clear();
        self.missing.clear();
        self.failed = false;
    }
    pub(crate) fn modified(&mut self, dirty: bool) {
        self.review = None;
        self.open = false;
        self.attempted = None;
        self.incoming = None;
        self.next = None;
        if dirty {
            self.message = None;
        }
    }
    fn notice(&mut self, title: &'static str) {
        self.message = Some((Instant::now() + Duration::from_secs(4), title));
    }
    pub(super) fn attention(&self) -> bool {
        self.writing
            || self.manual.is_some()
            || self.review.is_some()
            || self.failed
            || !self.missing.is_empty()
            || self.message.is_some()
            || !self.changed.is_empty()
            || self.outgoing
    }
    pub(super) fn button(&self, cx: &Cx) -> AnyElement {
        let (title, active) = if self.writing || self.manual.is_some() {
            (tr!("v3-tex-sync-busy"), true)
        } else if self.review.is_some() {
            (tr!("v3-tex-sync-conflict"), true)
        } else if self.failed || !self.missing.is_empty() {
            (tr!("v3-tex-sync-check"), true)
        } else if let Some((_, title)) = self.message {
            (title, true)
        } else if !self.changed.is_empty() {
            (tr!("v3-tex-sync-incoming"), true)
        } else if self.outgoing {
            (tr!("v3-tex-sync-outgoing"), true)
        } else {
            (tr!("v3-tex-sync"), false)
        };
        btn("tex-sync", title, active, cx, |s, w, cx| {
            s.start_tex_sync(w, cx)
        })
    }
}

impl Desk {
    pub(super) fn start_tex_sync(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.tex.paired || self.tex.writing || w.has_marked_text(cx) || self.special() {
            return;
        }
        if !self.online {
            self.status = tr!("v3-reconnecting").into();
            return;
        }
        if self.tex.review.is_some() && !self.dirty(cx) {
            self.tex.open = true;
            w.blur(cx);
            return;
        }
        self.tex.manual = Some(TexCommand::Sync {
            ticket: None,
            choices: vec![],
        });
        self.tex.incoming = None;
        self.tex.message = None;
        self.tex_tick(w, cx);
    }

    pub(crate) fn tex_tick(&mut self, w: &mut Window, cx: &mut Cx) {
        let now = Instant::now();
        if self.tex.message.is_some_and(|(end, _)| end <= now) {
            self.tex.message = None;
            cx.notify();
        }
        if !self.tex.paired
            || !self.foreground
            || !self.online
            || self.known.source.is_empty()
            || self.tex.polling
            || self.busy()
            || self.sync_busy
            || self.special()
            || self.dialogue()
            || self.dirty(cx)
            || self.paper.read(cx).composing()
            || w.has_marked_text(cx)
            || self.tabs.close_after_save.is_some()
        {
            return;
        }
        let command = if let Some(manual) = self.tex.manual.take() {
            manual
        } else {
            if self.editor_options.tex == Follow::Off
                || self.tex.next.is_some_and(|t| now < t)
                || self.editing.elapsed() < Duration::from_millis(500)
            {
                return;
            }
            match self.tex.incoming.take() {
                Some(version) if self.editor_options.tex == Follow::Update => {
                    self.tex.attempted = Some(version.clone());
                    TexCommand::Follow { version }
                }
                _ => TexCommand::Status,
            }
        };

        let manual = matches!(command, TexCommand::Sync { .. });
        let poll = matches!(command, TexCommand::Status);
        let endpoint = self.config.endpoint.clone();
        let file = self.file.clone();
        let base = self.known.source.clone();
        let request = Request::SyncTex {
            file: file.clone(),
            base: base.clone(),
            command,
        };
        self.tex.polling = poll;
        self.tex.writing = !poll;
        if !poll {
            cx.notify();
        }
        cx.spawn_in(w, async move |desk, cx| {
            let result = smol::unblock(move || endpoint.book_connection().call(request)).await;
            let _ = desk.update_in(cx, |s, w, cx| {
                if s.file != file {
                    return;
                }
                s.tex.polling = false;
                s.tex.writing = false;
                if !poll {
                    s.next_sync = Instant::now();
                }
                if s.known.source != base || !s.tex.paired || s.dirty(cx) {
                    s.tex.modified(s.dirty(cx));
                    cx.notify();
                    return;
                }
                s.tex.next = Some(Instant::now() + Duration::from_millis(2000));
                if poll && (s.editor_options.tex == Follow::Off || s.tex.manual.is_some()) {
                    return;
                }
                match result {
                    Ok(Reply::TexSync { report }) => s.receive_tex(report, manual, w, cx),
                    error => {
                        s.tex.failed = true;
                        s.tex.next = Some(Instant::now() + Duration::from_secs(6));
                        if manual {
                            s.status = match error {
                                Err(e) => format!("{e:#}"),
                                _ => tr!("v3-tex-sync-unsupported").into(),
                            };
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn receive_tex(&mut self, report: TexReport, manual: bool, w: &mut Window, cx: &mut Cx) {
        let t = &mut self.tex;
        let failed = std::mem::take(&mut t.failed);
        match report {
            TexReport::Unpaired => *t = TexState::default(),
            TexReport::Tracked {
                version,
                changed,
                missing,
                local,
            } => {
                let new = t.attempted.as_deref() != Some(&version);
                if new && !t.open {
                    t.review = None;
                }
                if new
                    && self.editor_options.tex == Follow::Update
                    && !changed.is_empty()
                    && missing.is_empty()
                {
                    // Let a burst of writes (e.g. a checkout) settle. Follow
                    // validates this exact version again before importing.
                    t.incoming = Some(version);
                    t.next = Some(Instant::now() + Duration::from_millis(600));
                }
                if !failed && t.changed == changed && t.missing == missing && t.outgoing == local {
                    return;
                }
                t.changed = changed;
                t.missing = missing;
                t.outgoing = local;
                if !t.changed.is_empty() || !t.missing.is_empty() {
                    t.message = None;
                }
            }
            TexReport::Clean | TexReport::Applied { .. } => {
                let outgoing = matches!(report, TexReport::Applied { outgoing: true });
                *t = TexState {
                    paired: true,
                    outgoing,
                    ..Default::default()
                };
                t.notice(if outgoing {
                    tr!("v3-tex-sync-kept")
                } else if manual {
                    tr!("v3-tex-sync-done")
                } else {
                    tr!("v3-tex-sync-received")
                });
            }
            TexReport::Conflict { ticket, conflicts } => {
                if conflicts.is_empty() {
                    t.failed = true;
                } else {
                    t.review = Some(Review {
                        ticket,
                        conflicts,
                        choices: vec![],
                    });
                    t.open = manual && self.foreground && !self.chatting && !self.settings;
                    if t.open {
                        w.blur(cx);
                    }
                }
            }
        }
        cx.notify();
    }

    fn choose_tex_side(&mut self, side: TexSide, w: &mut Window, cx: &mut Cx) {
        let Some(review) = &mut self.tex.review else {
            return;
        };
        review.choices.push(side);
        if review.choices.len() == review.conflicts.len() {
            let done = self.tex.review.take().unwrap();
            self.tex.open = false;
            self.tex.manual = Some(TexCommand::Sync {
                ticket: Some(done.ticket),
                choices: done.choices,
            });
            self.tex_tick(w, cx);
        }
    }

    pub(super) fn tex_review(&self, cx: &Cx) -> Option<AnyElement> {
        if !self.tex.open {
            return None;
        }
        let review = self.tex.review.as_ref()?;
        let index = review.choices.len();
        let hunk = review.conflicts.get(index)?;
        let mut body = v_flex()
            .id(format!("tex-review-{index}"))
            .size_full()
            .overflow_y_scroll()
            .gap_4()
            .p_6()
            .child(
                h_flex()
                    .gap_3()
                    .child(div().font_semibold().child(tr!(
                        "v3-tex-sync-choose",
                        at = index + 1,
                        count = review.conflicts.len()
                    )))
                    .child(div().flex_1())
                    .when(index > 0, |d| {
                        d.child(btn(
                            "tex-prev",
                            tr!("v3-tex-sync-back"),
                            false,
                            cx,
                            |s, _, _| {
                                if let Some(r) = s.tex.review.as_mut() {
                                    r.choices.pop();
                                }
                            },
                        ))
                    })
                    .child(btn(
                        "tex-dismiss",
                        tr!("v3-tex-sync-later"),
                        false,
                        cx,
                        |s, _, _| {
                            s.tex.open = false;
                            if let Some(r) = s.tex.review.as_mut() {
                                r.choices.clear();
                            }
                        },
                    )),
            )
            .child(label(tr!("v3-tex-sync-explain")));
        for (side, id, choice, text) in [
            (
                TexSide::Tex,
                "tex-choose-tex",
                tr!("v3-tex-sync-use-tex"),
                &hunk.tex,
            ),
            (
                TexSide::Yumark,
                "tex-choose-yu",
                tr!("v3-tex-sync-use-yu"),
                &hunk.yumark,
            ),
        ] {
            let value = if text.is_empty() {
                tr!("v3-deleted")
            } else {
                text.as_str()
            };
            let left = hunk.left.rsplit('\n').next().unwrap_or_default();
            let right = hunk.right.split('\n').next().unwrap_or_default();
            let start = left.len();
            let line =
                gpui_kit::StyledText::new(format!("{left}{value}{right}")).with_highlights([(
                    start..start + value.len(),
                    gpui_kit::HighlightStyle {
                        background_color: Some(rgb(0xc6ead9).into()),
                        color: Some(rgb(0x114a3b).into()),
                        ..Default::default()
                    },
                )]);
            body = body.child(
                v_flex()
                    .p_4()
                    .gap_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(0xf8fbf9))
                    .child(h_flex().child(btn(id, choice, true, cx, move |s, w, cx| {
                        s.choose_tex_side(side, w, cx)
                    })))
                    .child(div().whitespace_normal().child(line)),
            );
        }
        Some(body.into_any_element())
    }
}
