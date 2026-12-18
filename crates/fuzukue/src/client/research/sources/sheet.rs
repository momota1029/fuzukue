//! Disposable dialog. No watch, tab activation, editor replacement, uploads,
//! notebook writes or cross-document callbacks. Closing drops the pending read.
use super::*;
use crate::{sizes::touch_button, Client};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        button::ButtonVariants as _,
        h_flex,
        input::{Editor, EditorState},
        v_flex, ActiveTheme as _, WindowExt as _,
    },
    div,
    prelude::*,
    px, relative, rgba, App, Context, Entity, Task, WeakEntity, Window,
};
use gpui_pdf::{Highlight, PdfStyle, PdfView};
use std::{cell::Cell, rc::Rc};

enum Reader {
    Text(Entity<EditorState>, String),
    Pdf(Entity<PdfView>),
}

pub(crate) struct Sheet {
    client: WeakEntity<Client>,
    address: SocketAddr,
    locale: Locale,
    thread: String,
    question: String,
    link: Option<Link>,
    book: bool,
    choices: Vec<Candidate>,
    selected: Option<Candidate>,
    reader: Option<Reader>,
    region: Option<Location>,
    error: Option<&'static str>,
    pending: Option<Task<()>>,
    revision: String,
    style: Rc<Cell<PdfStyle>>,
    viewport: Option<gpui_kit::Size<gpui_kit::Pixels>>,
    page: usize,
    excerpt: Option<String>,
}

impl Client {
    fn dirty_source(&self, id: &str, cx: &App) -> bool {
        self.tabs
            .iter()
            .filter_map(|t| t.viewer.as_ref())
            .any(|v| v.read(cx).source_dirty(id, cx))
    }

    pub(super) fn source_sheet(
        &mut self,
        thread: String,
        question: String,
        link: Option<Link>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_source_sheet(thread, question, link, None, window, cx);
    }

    pub(in crate::research) fn book_source_sheet(
        &mut self,
        selection: Candidate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_source_sheet(
            String::new(),
            String::new(),
            None,
            Some(selection),
            window,
            cx,
        );
    }

    fn open_source_sheet(
        &mut self,
        thread: String,
        question: String,
        link: Option<Link>,
        selection: Option<Candidate>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let book = selection.is_some();
        if window.has_active_dialog(cx) || window.has_marked_text(cx) {
            return;
        }
        let client = cx.weak_entity();
        let locale = self.locale;
        let address = self.address;
        let title = locale.text(if link.is_some() || book {
            "research-source-saved"
        } else {
            "research-source-choose"
        });
        let mut choices = vec![];
        if link.is_none() && !book {
            for tab in self.files_panes.tabs.iter().chain(self.files_panes.right()) {
                choices.extend(tab.read(cx).source_candidate(cx));
            }
            for viewer in self.tabs.iter().filter_map(|t| t.viewer.as_ref()) {
                choices.extend(viewer.read(cx).source_candidates(&thread, cx));
            }
        }
        let sheet = cx.new(|_| Sheet {
            client,
            address,
            locale,
            thread,
            question,
            link,
            choices,
            style: Rc::new(Cell::new(PdfStyle::default())),
            viewport: None,
            page: 0,
            excerpt: None,
            book,
            selected: selection,
            reader: None,
            region: None,
            error: None,
            pending: None,
            revision: String::new(),
        });
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        {
            self.research.sheet = Some(sheet.downgrade());
        }
        let view = sheet.clone();
        window.open_dialog(cx, move |dialog, window, _| {
            dialog
                .close_button(false)
                .w((window.viewport_size().width - px(24.)).min(px(930.)))
                .margin_top(px(28.))
                .on_ok(|_, _, _| false)
                .title(
                    h_flex().justify_between().gap_2().child(title).child(
                        touch_button("source-back")
                            .outline()
                            .label(locale.text("research-back"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
                .child(view.clone())
        });
        // Defer until the client entity is readable, including its dirty inputs.
        window.defer(cx, move |window, cx| {
            sheet.update(cx, |s, cx| {
                cx.on_release_in(window, |s, window, cx| {
                    if let Some(Reader::Pdf(pdf)) = &s.reader {
                        pdf.update(cx, |pdf, cx| pdf.release(window, cx));
                    }
                })
                .detach();
                if s.link.is_some() || s.book {
                    s.load(None, window, cx);
                } else {
                    s.recent(cx);
                }
            });
        });
    }
}

impl Sheet {
    fn recent(&mut self, cx: &mut Context<Self>) {
        let address = self.address;
        self.pending = Some(cx.spawn(async move |sheet, cx| {
            let reply = wire::command(address, &Request::ListRecentDocuments).await;
            let _ = sheet.update(cx, |this, cx| {
                this.pending = None;
                if let Ok(Response::Documents { documents }) = reply {
                    for item in documents {
                        let file = DocumentFile {
                            id: item.id,
                            locator: item.locator,
                        };
                        if !matches!(file.media(), Media::Image(_))
                            && !this
                                .choices
                                .iter()
                                .any(|c| c.file == file && c.review.is_none())
                        {
                            this.choices.push(Candidate::new(file));
                        }
                    }
                } else if this.choices.is_empty() {
                    this.error = Some(UNKNOWN);
                }
                cx.notify();
            });
        }));
    }

    fn load(&mut self, frozen: Option<Reference>, window: &mut Window, cx: &mut Context<Self>) {
        let candidate = self.selected.clone();
        let link = self.link.clone();
        let id = match (&candidate, &link) {
            (Some(c), None) => c.file.id.clone(),
            (None, Some(l)) => l.source.source().to_owned(),
            _ => return,
        };
        let address = self.address;
        let locale = self.locale;
        let thread = self.thread.clone();
        let renderer = cx.svg_renderer();
        self.error = None;
        self.pending = Some(cx.spawn_in(window, async move |sheet, cx| {
            let result = read(
                address,
                locale,
                renderer,
                &thread,
                &id,
                candidate.as_ref(),
                link.as_ref(),
                frozen.as_ref(),
            )
            .await;
            let _ = sheet.update_in(cx, |this, window, cx| {
                this.pending = None;
                let installed = result.and_then(|(file, content)| {
                    if let Some(source) = frozen {
                        this.attach(source, window, cx)
                    } else {
                        this.install(file, content, window, cx)
                    }
                });
                if let Err(error) = installed {
                    this.error = Some(if this.book && error == CHANGED {
                        "book-pdf-changed"
                    } else {
                        error
                    });
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn attach(&self, source: Reference, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let review = self.selected.as_ref().and_then(|s| s.review.clone());
        self.client
            .update(cx, |client, cx| {
                if !client.research.active || client.research.thread.as_ref() != Some(&self.thread)
                {
                    return Err("research-conflict");
                }
                if client.dirty_source(source.source(), cx) {
                    return Err(DIRTY);
                }
                let board = client.research.board_mut().ok_or(UNKNOWN)?;
                if board.writing.is_some() {
                    return Err("research-busy");
                }
                let draft = board
                    .local
                    .draft
                    .as_mut()
                    .filter(|d| d.id == self.question)
                    .ok_or("research-conflict")?;
                let refs = draft.sources.as_mut().ok_or("research-conflict")?;
                if refs.contains(&source) {
                    return Err("research-source-duplicate");
                }
                refs.push(source.clone());
                if let Some(review) = review {
                    draft.reviews.push(ReviewLink {
                        question: self.question.clone(),
                        source,
                        review,
                    });
                }
                board.persist();
                cx.notify();
                Ok(())
            })
            .map_err(|_| UNKNOWN)??;
        window.close_dialog(cx);
        Ok(())
    }

    fn location(&self) -> Option<&Location> {
        self.link
            .as_ref()
            .map(|l| l.source.location())
            .or_else(|| self.selected.as_ref()?.selection.as_ref().map(|s| &s.1))
    }

    fn install(
        &mut self,
        file: DocumentFile,
        content: Content,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.revision = content.revision().to_owned();
        if self.selected.is_none() {
            self.selected = Some(Candidate::new(file.clone()));
        }
        let target = self.location().cloned();
        self.reader = Some(match content {
            Content::Text(snapshot, _) => {
                if let Some(Location::Utf8Span { bytes }) = &target {
                    let quote = snapshot.text.get(bytes.range()).ok_or(INVALID)?;
                    let mut excerpt: String = quote.chars().take(180).collect();
                    if excerpt.len() < quote.len() {
                        excerpt.push('…');
                    }
                    self.excerpt = Some(excerpt);
                }
                // The editor paints a missing glyph for CR. Use a one-byte
                // space in the display only. All offsets, including across
                // line breaks, still index the unmodified saved string.
                let display = snapshot.text.replace("\r\n", " \n");
                let input = cx.new(|cx| {
                    EditorState::new(window, cx)
                        .line_number(true)
                        .soft_wrap(true)
                        .default_value(display.clone())
                });
                input.update(cx, |input, cx| {
                    if input.text() != display.as_str() {
                        return Err(INVALID);
                    }
                    input.set_readonly(true, cx);
                    if let Some(location) = target {
                        let Location::Utf8Span { bytes } = location else {
                            return Err(INVALID);
                        };
                        input.set_selected_range_with_direction(bytes.range(), true, cx);
                        if input.selected_range() != bytes.range() {
                            return Err(INVALID);
                        }
                    }
                    input.focus(window, cx);
                    Ok(())
                })?;
                Reader::Text(input, snapshot.text)
            }
            Content::Pdf { bytes, .. } => {
                let style = self.style.clone();
                if matches!(&target, Some(Location::PdfRegion { .. })) && self.link.is_none() {
                    self.region = target.clone();
                }
                let owner = cx.weak_entity();
                let pdf = cx.new(|cx| {
                    let mut pdf = PdfView::from_bytes(
                        file.locator.relative_path.into(),
                        bytes,
                        Rc::new(move || style.get()),
                        Rc::new(|| 1.),
                        cx,
                    );
                    pdf.set_fixed_locale(self.locale, cx);
                    pdf.set_external_links_enabled(false, cx);
                    pdf.set_toolbar_visible(false, cx);
                    pdf.fit_width(cx);
                    if self.link.is_none() && !self.book {
                        pdf.toggle_area_mode(cx);
                        pdf.set_on_create_area(
                            Rc::new(move |index, rect, _, window, cx| {
                                let owner = owner.clone();
                                window.defer(cx, move |_, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        this.select_region(index, rect, cx);
                                    });
                                });
                            }),
                            cx,
                        );
                    }
                    pdf
                });
                // Do not mount a page until the same PDF has been parsed and
                // the page verified. PdfView's normal jumps clamp bad indices.
                cx.subscribe(&pdf, move |this, pdf, event: &gpui_pdf::PdfEvent, cx| {
                    let view = pdf.read(cx);
                    if view.is_locked() || view.load_error().is_some() {
                        this.error = Some(UNSUPPORTED);
                    } else if matches!(event, gpui_pdf::PdfEvent::ReadingPositionChanged) {
                        if let Some(position) = view.reading_position() {
                            // The top visible page may still precede a short final page.
                            if !view.page_visible(this.page) || this.page < position.page {
                                this.page = position.page;
                            }
                        }
                    } else if matches!(event, gpui_pdf::PdfEvent::LockChanged) {
                        if let Some(target) = &target {
                            match pdf_target(target, pdf.read(cx).page_count()) {
                                Ok((page, region)) => {
                                    pdf.update(cx, |view, cx| {
                                        this.page = page;
                                        if let Some(rect) = region {
                                            view.set_highlights(vec![highlight(page, rect)], cx);
                                            view.center_on_position(page, rect.y + rect.h / 2., cx);
                                        } else {
                                            view.fit_page(cx);
                                            view.center_on_position(page, 0.5, cx);
                                        }
                                    });
                                    this.record_visit(cx);
                                }
                                Err(e) => this.error = Some(e),
                            }
                        }
                    }
                    cx.notify();
                })
                .detach();
                Reader::Pdf(pdf)
            }
            _ => return Err(UNSUPPORTED),
        });
        if matches!(self.reader, Some(Reader::Text(..))) {
            self.record_visit(cx);
        }
        Ok(())
    }

    fn record_visit(&self, cx: &mut Context<Self>) {
        if let Some(link) = &self.link {
            let _ = self.client.update(cx, |client, _| {
                if client.address == self.address {
                    client.remember_question(
                        &self.thread,
                        &self.question,
                        Some(link.source.clone()),
                        None,
                    );
                }
            });
        }
    }

    fn select_region(&mut self, page: usize, rect: NormRect, cx: &mut Context<Self>) {
        let Some(Reader::Pdf(pdf)) = &self.reader else {
            return;
        };
        self.page = page;
        self.region = pdf_location(page, Some(rect));
        let marks = self
            .region
            .as_ref()
            .map(|_| highlight(page, rect))
            .into_iter()
            .collect();
        pdf.update(cx, |v, cx| v.set_highlights(marks, cx));
        cx.notify();
    }

    fn freeze(&self, region: bool, cx: &App) -> Result<Reference> {
        let candidate = self.selected.as_ref().ok_or(INVALID)?;
        let (saved, location) = match &self.reader {
            Some(Reader::Text(input, saved)) => {
                let location = span(input.read(cx).selected_range()).ok_or(INVALID)?;
                (saved.as_bytes(), location)
            }
            Some(Reader::Pdf(pdf)) => {
                let pdf = pdf.read(cx);
                let loc = if region {
                    self.region.clone()
                } else {
                    pdf_location(self.page, None)
                }
                .ok_or(INVALID)?;
                let (page, _) = pdf_target(&loc, pdf.page_count())?;
                if page != self.page || !pdf.page_visible(page) {
                    return Err(INVALID);
                }
                (pdf.loaded_bytes().ok_or(INVALID)?, loc)
            }
            _ => return Err(INVALID),
        };
        if candidate.review.is_some() && self.location() != Some(&location) {
            return Err(AMBIGUOUS);
        }
        let source = Reference::new(&self.thread, &candidate.file.id, saved, location)
            .map_err(|_| INVALID)?;
        if source.sha256() != self.revision {
            return Err(CHANGED);
        }
        Ok(source)
    }

    fn pin(&mut self, region: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.link.is_some() || self.pending.is_some() {
            return;
        }
        match self.freeze(region, cx) {
            Ok(source) => self.load(Some(source), window, cx),
            Err(error) => {
                self.error = Some(
                    if matches!(self.reader, Some(Reader::Text(..))) && error == INVALID {
                        "research-source-select"
                    } else {
                        error
                    },
                );
                cx.notify();
            }
        }
    }
}

fn highlight(page: usize, rect: NormRect) -> Highlight {
    Highlight {
        id: 1,
        page,
        quote: String::new(),
        occurrence: 0,
        region: Some(rect),
        color: rgba(0xffb52186).into(),
    }
}

impl Render for Sheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = self.locale;
        let muted = cx.theme().muted_foreground;
        let height = (window.viewport_size().height - px(180.)).max(px(210.));
        let busy = self.pending.is_some();
        let picking = self.link.is_none() && !self.book;
        let mut panel = v_flex().min_w_0().w_full().gap_2().text_sm();
        if let Some(error) = self.error {
            panel = panel.child(
                div()
                    .id(error)
                    .text_color(cx.theme().danger)
                    .whitespace_normal()
                    .child(l.text(error)),
            );
            if error != "research-source-select" {
                return panel;
            }
        }
        if busy || (self.selected.is_none() && !picking) {
            return panel.child(div().child(l.text("research-source-checking")));
        }
        if self.selected.is_none() {
            return panel
                .child(
                    div()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(l.text("research-source-help")),
                )
                .child(
                    v_flex()
                        .id("source-choices")
                        .max_h(height - px(90.))
                        .overflow_y_scroll()
                        .children(self.choices.iter().enumerate().map(|(i, candidate)| {
                            let choice = candidate.clone();
                            let loc = &candidate.file.locator;
                            let path = format!(
                                "{} · {} / {}",
                                loc.toryo_id, loc.root_id, loc.relative_path
                            );
                            let name = loc
                                .relative_path
                                .rsplit('/')
                                .next()
                                .unwrap_or("")
                                .to_owned();
                            let label = if choice.review.is_some() {
                                format!("kyogo · {name}")
                            } else if let Some((_, location)) = &candidate.selection {
                                format!("{} · {name}", view::label(l, location))
                            } else {
                                name
                            };
                            v_flex()
                                .flex_none()
                                .min_w_0()
                                .gap_1()
                                .py_2()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .child(
                                    touch_button(format!("source-file-{i}"))
                                        .ghost()
                                        .w_full()
                                        .min_w_0()
                                        .tooltip(path.clone())
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_color(cx.theme().link)
                                                .child(label),
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.selected = Some(choice.clone());
                                            this.load(None, window, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .whitespace_normal()
                                        .child(path),
                                )
                        })),
                );
        }
        let candidate = self.selected.as_ref().unwrap();
        let dirty = self
            .client
            .upgrade()
            .is_none_or(|c| c.read(cx).dirty_source(&candidate.file.id, cx));
        let path = candidate.file.locator.relative_path.clone();
        let target = self
            .location()
            .filter(|_| !picking || candidate.review.is_some())
            .map(|loc| view::label(l, loc))
            .unwrap_or_default();
        panel = panel.child(
            h_flex()
                .gap_2()
                .w_full()
                .min_w_0()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_semibold()
                        .truncate()
                        .text_ellipsis_start()
                        .child(path),
                )
                .child(
                    div()
                        .text_color(muted)
                        .child(format!("SHA-256 · {}", &self.revision[..10])),
                ),
        );
        if !target.is_empty() {
            panel = panel.child(div().text_color(cx.theme().link).child(target));
        }
        if let Some(excerpt) = self.excerpt.as_ref().filter(|_| !picking) {
            panel = panel.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(cx.theme().secondary)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(excerpt.clone()),
            );
        }
        let review = candidate
            .review
            .as_ref()
            .or_else(|| self.link.as_ref()?.review.as_ref());
        if let Some(review) = review {
            panel = panel.child(div().whitespace_normal().child(format!(
                "kyogo · {} · {}  {}",
                review.key,
                l.text(&review.comparison),
                review.releases.join(" / ")
            )));
        }
        if dirty {
            panel = panel.child(
                div()
                    .text_color(cx.theme().danger)
                    .whitespace_normal()
                    .child(l.text(if picking {
                        DIRTY
                    } else {
                        "research-source-buffer"
                    })),
            );
        }
        let mut actions = h_flex().w_full().flex_wrap().justify_end().gap_2();
        let body = match &self.reader {
            Some(Reader::Text(input, _)) => {
                if picking {
                    actions = actions.child(
                        touch_button("source-text")
                            .primary()
                            .label(l.text("research-source-attach-text"))
                            .disabled(dirty)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pin(false, window, cx)),
                            ),
                    );
                }
                div()
                    .id("source-text-reader")
                    .size_full()
                    .child(
                        Editor::new(input)
                            .readonly(true)
                            .bordered(false)
                            .h(relative(1.))
                            .font(gpui_kit::font("monospace"))
                            .text_size(px(14.))
                            .line_height(px(22.)),
                    )
                    .into_any_element()
            }
            Some(Reader::Pdf(pdf)) if pdf.read(cx).page_count() > 0 => {
                let theme = cx.theme();
                self.style.set(PdfStyle {
                    bg: theme.muted,
                    border: theme.border,
                    placeholder_bg: theme.secondary,
                    placeholder_fg: theme.muted_foreground,
                    header_fg: theme.foreground,
                    header_muted: theme.muted_foreground,
                });
                let count = pdf.read(cx).page_count();
                if self.viewport.replace(window.viewport_size()) != Some(window.viewport_size())
                    && !picking
                {
                    if let Some((page, region)) =
                        self.location().and_then(|loc| pdf_target(loc, count).ok())
                    {
                        let pdf = pdf.clone();
                        window.on_next_frame(move |_, cx| {
                            pdf.update(cx, |v, cx| {
                                v.center_on_position(
                                    page,
                                    region.map_or(0.5, |r| r.y + r.h / 2.),
                                    cx,
                                );
                            })
                        });
                    }
                }
                let page = self.page + 1;
                let mut controls = h_flex().w_full().flex_wrap().gap_1().justify_center();
                for (id, label, disabled) in [
                    ("pdf-prev", "‹", page == 1),
                    ("pdf-next", "›", page >= count),
                    ("pdf-zoom-out", "−", false),
                    ("pdf-zoom-in", "+", false),
                ] {
                    if id == "pdf-next" {
                        controls = controls.child(format!("{page} / {count}"));
                    }
                    let pdf = pdf.clone();
                    controls = controls.child(
                        touch_button(id)
                            .ghost()
                            .label(label)
                            .disabled(disabled)
                            .tooltip(l.text(match id {
                                "pdf-prev" => "pdf-previous-page",
                                "pdf-next" => "pdf-next-page",
                                "pdf-zoom-in" => "research-source-zoom-in",
                                _ => "research-source-zoom-out",
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                pdf.update(cx, |v, cx| match id {
                                    "pdf-zoom-in" => v.zoom_in(cx),
                                    "pdf-zoom-out" => v.zoom_out(cx),
                                    _ => {
                                        this.page = if id == "pdf-prev" {
                                            page.saturating_sub(2)
                                        } else {
                                            page
                                        };
                                        v.go_to_page(this.page, cx);
                                    }
                                });
                                cx.notify();
                            })),
                    );
                }
                panel = panel.child(controls);
                if picking {
                    panel =
                        panel.child(div().text_color(muted).child(l.text("research-source-box")));
                    actions = actions
                        .child(
                            touch_button("source-page")
                                .outline()
                                .label(format!("{} {page}", l.text("research-source-attach-page")))
                                .disabled(dirty)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.pin(false, window, cx)),
                                ),
                        )
                        .child(
                            touch_button("source-region")
                                .primary()
                                .label(l.text("research-source-attach-region"))
                                .disabled(
                                    dirty
                                        || !self.region.as_ref().is_some_and(|loc| {
                                            pdf_target(loc, count)
                                                .is_ok_and(|(index, _)| index == self.page)
                                        }),
                                )
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.pin(true, window, cx)),
                                ),
                        );
                }
                div()
                    .id("source-pdf-reader")
                    .size_full()
                    .child(pdf.clone())
                    .into_any_element()
            }
            _ => return panel.child(l.text("research-source-checking")),
        };
        panel
            .h(height)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .child(body),
            )
            .when(picking, |panel| panel.child(actions))
    }
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Sheet {
    pub(crate) fn text(&self) -> Option<Entity<EditorState>> {
        match &self.reader {
            Some(Reader::Text(input, _)) => Some(input.clone()),
            _ => None,
        }
    }
    pub(crate) fn pdf(&self) -> Option<Entity<PdfView>> {
        match &self.reader {
            Some(Reader::Pdf(pdf)) => Some(pdf.clone()),
            _ => None,
        }
    }
}
