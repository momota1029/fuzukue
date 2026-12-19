use super::{Document, Moved, Reader};
use crate::{client_state_dir, reading::supplements::*, sizes::touch_button};
use gpui_kit::{
    base::{Disableable as _, Selectable as _, StyledExt as _},
    component::{
        button::ButtonVariants as _,
        h_flex,
        input::{Textarea, TextareaState},
        v_flex, ActiveTheme as _,
    },
    div,
    prelude::*,
    px, AnyElement, App, Context, Entity, PathPromptOptions, ScrollHandle, Window,
};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Inventory,
    Add,
    Links,
    Figure,
    History,
    Detail(usize),
    Confirm(usize),
}

pub(super) struct Shelf {
    library: Option<Library>,
    page: Page,
    url: Entity<TextareaState>,
    label: Entity<TextareaState>,
    part: Entity<TextareaState>,
    message: Option<&'static str>,
    busy: bool,
}

#[derive(Clone)]
enum Action {
    Show(Page),
    Scan,
    Add,
    Fetch(usize),
    Import,
    Absent,
    Open(Target),
    Return(Bookmark),
    Connect(Option<usize>),
    Toggle(usize),
    Remove(usize),
    Unlink(usize, usize),
}
impl Reader {
    pub(super) fn desk_paper_busy(&self, cx: &App) -> bool {
        self.paper.as_ref().is_some_and(|s| {
            s.busy
                || [&s.url, &s.label, &s.part]
                    .iter()
                    .any(|field| !field.read(cx).value().is_empty())
        })
    }

    pub(in crate::files_tab) fn is_pdf(&self) -> bool {
        matches!(self.document, Document::Pdf(_))
    }
    pub(in crate::files_tab) fn toggle_paper(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.show_paper && !self.showing_studio {
            self.show_paper = false;
            self.panel = false;
        } else {
            if self.paper.is_none() {
                let mut field =
                    |key| cx.new(|cx| TextareaState::new(w, cx).placeholder(self.locale.text(key)));
                self.paper = Some(Shelf {
                    library: None,
                    page: Page::Inventory,
                    url: field("paper-url"),
                    label: field("paper-label"),
                    part: field("paper-part"),
                    message: None,
                    busy: false,
                });
            }
            let shelf = self.paper.as_mut().unwrap();
            if !shelf.busy {
                shelf.library = Library::load(&client_state_dir(), &self.source).ok();
                shelf.page = Page::Inventory;
                shelf.message = None;
            }
            self.show_paper = true;
            self.showing_studio = false;
            self.panel = true;
        }
        self.panel_scroll = ScrollHandle::new();
        cx.notify();
    }

    fn bookmark(&self, cx: &App) -> Option<Bookmark> {
        let Document::Pdf(pdf) = &self.document else {
            return None;
        };
        let position = pdf.read(cx).reading_position()?;
        Some(Bookmark {
            position: position.into(),
            mark: self.selected.clone(),
        })
    }

    fn background(
        &mut self,
        operation: impl FnOnce(&mut Library) -> anyhow::Result<Page> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(shelf) = &mut self.paper else { return };
        let Some(mut lib) = shelf.library.clone() else {
            return;
        };
        shelf.busy = true;
        cx.spawn(async move |view, cx| {
            let result = smol::unblock(move || operation(&mut lib).map(|p| (lib, p))).await;
            let _ = view.update(cx, |this, cx| {
                let Some(shelf) = &mut this.paper else { return };
                shelf.busy = false;
                match result {
                    Ok((lib, page)) => {
                        shelf.message = if page == Page::History {
                            lib.attempts
                                .last()
                                .and_then(|a| a.result.as_ref().err())
                                .map(|e| e.key())
                        } else if lib.candidates.is_empty() {
                            Some("paper-none-found")
                        } else {
                            None
                        };
                        shelf.library = Some(lib);
                        shelf.page = page;
                    }
                    Err(_) => shelf.message = Some("paper-storage"),
                }
                this.panel_scroll = ScrollHandle::new();
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn desk_paper(
        &mut self,
        action: fuzukue_server_protocol::ui::Action,
        args: &fuzukue_server_protocol::ui::Args,
        index: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::{Action::*, Status::*};
        let Some(shelf) = &self.paper else {
            return Unavailable;
        };
        if shelf.busy {
            return Busy;
        }
        let Some(lib) = &shelf.library else {
            return Unavailable;
        };
        let part = args.page.unwrap_or(1) as usize;
        let command = match action {
            PaperScan if matches!(&self.document,Document::Pdf(p) if p.read(cx).loaded_document().is_some()) => {
                Some(Action::Scan)
            }
            PaperImport => Some(Action::Import),
            PaperAbsent if lib.absent => return Applied,
            PaperAbsent => Some(Action::Absent),
            PaperReturn => lib.back.clone().map(Action::Return),
            PaperToggle => index.filter(|i| *i < lib.figures.len()).map(Action::Toggle),
            PaperOpen | PaperLink => {
                let Some(i) = index else { return OutOfRange };
                let Some(target) = lib.items.get(i).and_then(|item| item.target(part)) else {
                    return OutOfRange;
                };
                if self.bookmark(cx).is_none() {
                    return Unavailable;
                }
                if action == PaperOpen {
                    Some(Action::Open(target))
                } else {
                    let Some(text) = args.text.clone().filter(|s| valid_label(s)) else {
                        return Unavailable;
                    };
                    if !shelf.label.read(cx).value().is_empty()
                        || !shelf.part.read(cx).value().is_empty()
                    {
                        return Busy;
                    }
                    shelf
                        .label
                        .update(cx, |field, cx| field.set_value(text, w, cx));
                    shelf
                        .part
                        .update(cx, |field, cx| field.set_value(part.to_string(), w, cx));
                    Some(Action::Connect(Some(i)))
                }
            }
            _ => None,
        };
        if let Some(command) = command {
            self.paper_action(command, w, cx);
            let Some(s) = &self.paper else { return Failed };
            if action == PaperLink && s.message.is_none() {
                for field in [&s.label, &s.part] {
                    field.update(cx, |input, cx| input.set_value("", w, cx));
                }
            }
            return if s.message.is_some() {
                Failed
            } else if action == PaperImport {
                Confirmation
            } else if s.busy || action == PaperOpen {
                Queued
            } else {
                Applied
            };
        }
        let page = match action {
            PaperList => Page::Inventory,
            PaperAdd => Page::Add,
            PaperHistory => Page::History,
            PaperLinks => Page::Links,
            PaperFigure => Page::Figure,
            PaperDetail => {
                let Some(i) = index.filter(|&i| i < lib.items.len()) else {
                    return OutOfRange;
                };
                Page::Detail(i)
            }
            PaperReview => {
                let Some(i) = index.filter(|&i| i < lib.candidates.len()) else {
                    return OutOfRange;
                };
                Page::Confirm(i)
            }
            _ => return Unavailable,
        };
        self.paper_action(Action::Show(page), w, cx);
        if matches!(page, Page::Confirm(_)) {
            Confirmation
        } else {
            Applied
        }
    }

    fn paper_action(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let root = client_state_dir();
        let here = self.bookmark(cx);
        let Some(s) = &mut self.paper else { return };
        if s.busy {
            return;
        }
        let Some(lib) = &mut s.library else { return };
        s.message = None;
        self.panel_scroll = ScrollHandle::new();
        cx.notify();
        let result = match action {
            Action::Show(page) => {
                s.page = page;
                return;
            }
            Action::Scan => {
                let Document::Pdf(pdf) = &self.document else {
                    return;
                };
                let Some(doc) = pdf.read(cx).loaded_document() else {
                    s.message = Some("paper-invalid");
                    return;
                };
                self.background(
                    move |lib| {
                        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            discover(&doc)
                        }))
                        .map_err(|_| anyhow::anyhow!("invalid PDF"))?;
                        lib.edit(&root, |l| {
                            for c in found {
                                l.add(c)
                            }
                        })?;
                        Ok(Page::Add)
                    },
                    cx,
                );
                return;
            }
            Action::Import => {
                let selection = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(self.locale.text("paper-import").into()),
                });
                s.busy = true;
                cx.spawn(async move |view, cx| {
                    let result = selection.await;
                    let _ = view.update(cx, |this, cx| {
                        let Some(s) = &mut this.paper else { return };
                        s.busy = false;
                        match result {
                            Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                                this.background(
                                    move |lib| {
                                        lib.import(&root, &paths.remove(0))?;
                                        Ok(Page::History)
                                    },
                                    cx,
                                );
                            }
                            Ok(Ok(None)) => {}
                            _ => s.message = Some("paper-unavailable"),
                        }
                        cx.notify();
                    });
                })
                .detach();
                return;
            }
            Action::Add => {
                let list = match candidates(&s.url.read(cx).value()) {
                    Ok(list) => list,
                    Err(failure) => {
                        s.message = Some(failure.key());
                        return;
                    }
                };
                if lib.candidates.len() >= MAX_ITEMS {
                    s.message = Some("paper-limit");
                    return;
                }
                let result = lib.edit(&root, |l| {
                    for c in list {
                        l.add(c)
                    }
                });
                if result.is_ok() {
                    s.url.update(cx, |input, cx| input.set_value("", w, cx));
                }
                result
            }
            Action::Fetch(i) => {
                if s.page != Page::Confirm(i) {
                    return;
                }
                let Some(selected) = lib.candidates.get(i).cloned() else {
                    return;
                };
                self.background(
                    move |lib| {
                        lib.retrieve(&root, selected)?;
                        Ok(Page::History)
                    },
                    cx,
                );
                return;
            }
            Action::Absent => lib.edit(&root, |l| l.absent = !l.absent),
            Action::Return(bookmark) => {
                if let Document::Pdf(pdf) = &self.document {
                    pdf.update(cx, |v, cx| {
                        v.restore_reading_position(bookmark.position.position(), cx)
                    });
                    self.selected = bookmark.mark;
                    cx.emit(Moved { edited: false });
                }
                return;
            }
            Action::Open(target) => {
                let Some(here) = here else { return };
                let result = lib.edit(&root, |l| l.back = Some(here));
                if result.is_ok() {
                    cx.emit(Moved { edited: false });
                    open(self.source.clone(), target, None, self.locale, w, cx);
                }
                result
            }
            Action::Connect(item) => {
                let Some(paper) = here else { return };
                let label = s.label.read(cx).value().trim().to_owned();
                if !valid_label(&label) {
                    s.message = Some("paper-bad-link");
                    return;
                }
                let mut target = None;
                if let Some(i) = item {
                    let number = s.part.read(cx).value().trim().to_string();
                    let item = &lib.items[i];
                    let n = if number.is_empty() || matches!(item.media, Media::Image { .. }) {
                        1
                    } else {
                        number.parse().unwrap_or(0)
                    };
                    target = item.target(n);
                    if target.is_none() {
                        s.message = Some("paper-bad-link");
                        return;
                    }
                }
                s.page = Page::Links;
                lib.edit(&root, |l| l.register(label, paper, target))
            }
            Action::Toggle(i) => lib.edit(&root, |l| l.figures[i].explain = !l.figures[i].explain),
            Action::Unlink(i, j) => lib.edit(&root, |l| {
                l.figures[i].targets.remove(j);
            }),
            Action::Remove(i) => lib.edit(&root, |l| {
                l.figures.remove(i);
            }),
        };
        if result.is_err() {
            s.message = Some("paper-storage");
        }
    }

    pub(super) fn paper_panel(&self, cx: &Context<Self>) -> AnyElement {
        let t = |k| self.locale.text(k);
        let s = self.paper.as_ref().unwrap();
        let Some(lib) = &s.library else {
            return div().p_3().child(t("paper-storage")).into_any_element();
        };
        let button = |id: String, label: String, action: Action| {
            touch_button(id)
                .outline()
                .disabled(s.busy)
                .label(label)
                .on_click(
                    cx.listener(move |this, _, w, cx| this.paper_action(action.clone(), w, cx)),
                )
        };
        let btn = |key: &'static str, action| button(key.to_owned(), t(key).to_owned(), action);
        let row = || h_flex().flex_none().w_full().flex_wrap().gap_1();
        let hint = |text: String| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .whitespace_normal()
                .child(text)
        };
        let card = || {
            v_flex()
                .w_full()
                .min_w_0()
                .flex_none()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(cx.theme().muted)
        };
        let field = |key: &'static str, input: &Entity<TextareaState>| {
            div()
                .id(key)
                .h(px(48.))
                .flex_none()
                .child(Textarea::new(input).aria_label(t(key)).h_full())
        };
        let mut nav = row();
        for (page, key) in [
            (Page::Inventory, "paper-inventory"),
            (Page::Links, "paper-links"),
            (Page::Add, "paper-add"),
            (Page::History, "paper-history"),
        ] {
            nav = nav.child(
                btn(key, Action::Show(page))
                    .ghost()
                    .selected(s.page == page),
            );
        }
        let mut panel = v_flex()
            .id("paper-panel")
            .size_full()
            .min_w_0()
            .p_2()
            .gap_2()
            .overflow_y_scroll()
            .track_scroll(&self.panel_scroll)
            .child(
                row()
                    .justify_between()
                    .child(div().font_semibold().child(t("paper-title")))
                    .child(hint(format!(
                        "{} · {}",
                        self.page_label(self.page),
                        self.source.sha256.chars().take(12).collect::<String>()
                    ))),
            )
            .child(nav);
        if s.busy {
            panel = panel.child(hint(t("paper-busy").into()));
        }
        if let Some(key) = s.message {
            panel = panel.child(div().text_sm().text_color(cx.theme().danger).child(t(key)));
        }
        match s.page {
            Page::Inventory => {
                if let Some(back) = &lib.back {
                    panel = panel.child(btn("paper-resume", Action::Return(back.clone())));
                }
                if lib.items.is_empty() {
                    panel = panel
                        .child(hint(
                            t(if lib.absent {
                                "paper-absent"
                            } else {
                                "paper-unknown"
                            })
                            .into(),
                        ))
                        .child(btn(
                            if lib.absent {
                                "paper-undo-absent"
                            } else {
                                "paper-mark-absent"
                            },
                            Action::Absent,
                        ));
                }
                panel = panel.child(hint(format!(
                    "{} · {}    {} · {}",
                    t("paper-files"),
                    lib.items.len(),
                    t("paper-focus"),
                    lib.figures.iter().filter(|l| l.explain).count()
                )));
                for (i, item) in lib.items.iter().enumerate() {
                    let summary = match &item.media {
                        Media::Pdf(n) => format!("PDF · {n} pp."),
                        Media::Image {
                            width,
                            height,
                            mime,
                        } => format!("{mime} · {width} × {height}"),
                        Media::Zip(entries) => format!("ZIP · {}", entries.len()),
                    };
                    panel = panel.child(
                        card()
                            .child(div().truncate().font_semibold().child(item.name.clone()))
                            .child(hint(format!(
                                "{summary} · {} B · {}",
                                item.bytes,
                                &item.sha256[..12]
                            )))
                            .child(
                                row()
                                    .child(button(
                                        format!("paper-detail-{i}"),
                                        t("paper-detail").into(),
                                        Action::Show(Page::Detail(i)),
                                    ))
                                    .child(button(
                                        format!("paper-open-{i}"),
                                        t("paper-open").into(),
                                        Action::Open(item.target(1).unwrap()),
                                    )),
                            ),
                    );
                }
            }
            Page::Add => {
                panel = panel
                    .child(
                        row()
                            .child(btn("paper-scan", Action::Scan))
                            .child(btn("paper-import", Action::Import)),
                    )
                    .child(hint(t("paper-help").into()))
                    .child(field("paper-url", &s.url))
                    .child(btn("paper-save-url", Action::Add));
                for (i, c) in lib.candidates.iter().enumerate() {
                    let from = match c.origin {
                        Origin::Paper(page) => self.page_label(page),
                        Origin::Publisher => t("paper-publisher").into(),
                        _ => t("paper-manual").into(),
                    };
                    panel = panel.child(
                        card()
                            .child(hint(from))
                            .child(div().text_sm().whitespace_normal().child(c.name.clone()))
                            .child(button(
                                format!("paper-pick-{i}"),
                                t("paper-pick").into(),
                                Action::Show(Page::Confirm(i)),
                            )),
                    );
                }
            }
            Page::Confirm(i) => {
                panel = panel.child(
                    card()
                        .child(
                            div()
                                .whitespace_normal()
                                .child(lib.candidates[i].name.clone()),
                        )
                        .child(hint(t("paper-rights").into()))
                        .child(btn("paper-fetch", Action::Fetch(i)))
                        .child(btn("paper-cancel", Action::Show(Page::Add))),
                );
            }
            Page::History => {
                if lib.attempts.is_empty() {
                    panel = panel.child(hint(t("paper-no-attempt").into()));
                }
                for a in lib.attempts.iter().rev() {
                    let mut info = card()
                        .text_sm()
                        .child(div().whitespace_normal().child(a.source.name.clone()));
                    let time = chrono::DateTime::from_timestamp(a.time, 0)
                        .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
                        .unwrap_or_default();
                    info = info.child(hint(time));
                    for hop in &a.hops {
                        info = info
                            .child(hint(format!("{} · {} · {}", hop.status, hop.mime, hop.url)));
                    }
                    panel = panel.child(info.child(match &a.result {
                        Ok(id) => format!(
                            "{} · {}",
                            t("paper-saved"),
                            id.chars().take(12).collect::<String>()
                        ),
                        Err(e) => t(e.key()).to_owned(),
                    }));
                }
            }
            Page::Detail(i) => {
                let item = &lib.items[i];
                panel = panel
                    .child(div().truncate().font_semibold().child(item.name.clone()))
                    .child(hint(t("paper-link-help").into()))
                    .child(field("paper-label", &s.label));
                if !matches!(item.media, Media::Image { .. }) {
                    panel = panel.child(field("paper-part", &s.part));
                }
                panel = panel.child(btn("paper-connect", Action::Connect(Some(i))));
                if let Media::Zip(entries) = &item.media {
                    panel = panel.child(hint(t("paper-zip").into()));
                    for (j, entry) in entries.iter().enumerate() {
                        panel = panel.child(hint(format!(
                            "{} · {} · {} B",
                            j + 1,
                            entry.name,
                            entry.bytes
                        )));
                    }
                }
            }
            Page::Figure => {
                panel = panel
                    .child(hint(t("paper-register-help").into()))
                    .child(field("paper-label", &s.label))
                    .child(btn("paper-register", Action::Connect(None)));
            }
            Page::Links => {
                panel = panel.child(hint(t("paper-explain-help").into()));
                for (i, figure) in lib.figures.iter().enumerate() {
                    let mut info = card()
                        .child(
                            row()
                                .justify_between()
                                .child(div().font_semibold().child(figure.label.clone()))
                                .child(hint(self.page_label(figure.paper.page()))),
                        )
                        .child(
                            row()
                                .child(button(
                                    format!("paper-figure-{i}"),
                                    t("paper-figure").into(),
                                    Action::Return(figure.paper.clone()),
                                ))
                                .child(
                                    button(
                                        format!("paper-focus-{i}"),
                                        format!(
                                            "{}{}",
                                            if figure.explain { "✓ " } else { "" },
                                            t("paper-focus")
                                        ),
                                        Action::Toggle(i),
                                    )
                                    .selected(figure.explain),
                                ),
                        );
                    for (j, target) in figure.targets.iter().enumerate() {
                        let item = lib.item(target).unwrap();
                        let part = match target.part {
                            Part::Page(n) => self.page_label(n),
                            Part::Image => t("paper-image").into(),
                            Part::Member(n) => format!("#{n}"),
                        };
                        info = info
                            .child(hint(format!(
                                "{} · {part} · {}",
                                item.name,
                                &item.sha256[..12]
                            )))
                            .child(
                                row()
                                    .child(button(
                                        format!("paper-source-{i}-{j}"),
                                        t("paper-open").into(),
                                        Action::Open(target.clone()),
                                    ))
                                    .child(
                                        button(
                                            format!("paper-unlink-{i}-{j}"),
                                            t("paper-unlink").into(),
                                            Action::Unlink(i, j),
                                        )
                                        .ghost(),
                                    ),
                            );
                    }
                    if figure.targets.is_empty() {
                        info = info.child(
                            button(
                                format!("paper-remove-{i}"),
                                t("paper-remove").into(),
                                Action::Remove(i),
                            )
                            .ghost(),
                        );
                    }
                    panel = panel.child(info);
                }
                panel = panel.child(btn("paper-new-figure", Action::Show(Page::Figure)));
            }
        }
        panel.into_any_element()
    }
}
