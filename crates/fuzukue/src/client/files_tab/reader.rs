//! Read-only Files reader. The view owns the PDF and the note editor so
//! switching files also drops pending callbacks for the previous source.
mod studio;
mod paper;
mod view;

use std::{ops::Range, rc::Rc};
use crate::research::recent::{Place, Spot};

pub(super) struct Moved {
    pub edited: bool,
}

impl gpui_kit::EventEmitter<Moved> for Reader {}

use fuzukue_i18n::Locale;
use gpui_kit::{
    component::{input::TextareaState, ActiveTheme as _},
    rgba, AppContext as _, Context, Entity, Hsla, ScrollHandle, Window,
};
use gpui_pdf::{Highlight, NormRect, PdfEvent, PdfStyle, PdfView};

use crate::{
    client_state_dir,
    fonts::FontChoice,
    reading::{Anchor, Color, Notebook, Source, Study},
};

pub(super) enum Original {
    Pdf(Vec<u8>),
    Text(String),
}

pub(super) struct Input {
    pub source: Source,
    pub companion: Option<crate::document_content::DocumentFile>,
    pub original: Original,
    pub study: Option<anyhow::Result<Study>>,
}

enum Document {
    Pdf(Entity<PdfView>),
    Text(String, Vec<Range<usize>>),
}

struct Draft {
    anchor: Anchor,
    input: Entity<TextareaState>,
}

pub(super) struct Reader {
    locale: Locale,
    source: Source,
    companion: Option<crate::document_content::DocumentFile>,
    studio: Option<Entity<studio::Studio>>,
    showing_studio: bool,
    slide: Option<(u64, usize)>,
    save_position: Option<gpui_kit::Task<()>>,
    document: Document,
    study: Study,
    invalid_study: bool,
    book: Option<Notebook>,
    save_failed: bool,
    draft: Option<Draft>,
    page: usize,
    active: Option<usize>,
    selected: Option<Anchor>,
    term: Option<String>,
    original_scroll: ScrollHandle,
    panel_scroll: ScrollHandle,
    panel: bool,
    paper: Option<paper::Shelf>,
    show_paper: bool,
    width: f32,
    font: FontChoice,
}

const COLORS: [Color; 4] = [Color::Yellow, Color::Green, Color::Blue, Color::Pink];

impl Color {
    fn label(self, locale: Locale) -> &'static str {
        locale.text(match self {
            Self::Yellow => "fuzukue-client-reading-yellow",
            Self::Green => "fuzukue-client-reading-green",
            Self::Blue => "fuzukue-client-reading-blue",
            Self::Pink => "fuzukue-client-reading-pink",
        })
    }

    fn fill(self) -> Hsla {
        rgba(match self {
            Self::Yellow => 0xffc62878,
            Self::Green => 0x4ace8978,
            Self::Blue => 0x42a5ff78,
            Self::Pink => 0xff77a878,
        })
        .into()
    }
}

fn highlights(book: Option<&Notebook>) -> Vec<Highlight> {
    book.into_iter()
        .flat_map(|b| &b.entries)
        .filter_map(|entry| {
            let (quote, occurrence, region) = match &entry.anchor {
                Anchor::Quote {
                    quote, occurrence, ..
                } => (quote.clone(), *occurrence, None),
                Anchor::Area {
                    rect: [x, y, w, h], ..
                } => (
                    String::new(),
                    0,
                    Some(NormRect {
                        x: *x,
                        y: *y,
                        w: *w,
                        h: *h,
                    }),
                ),
                Anchor::Paragraph { .. } => return None,
            };
            Some(Highlight {
                id: entry.id,
                page: entry.anchor.page() - 1,
                color: entry.color.fill(),
                quote,
                occurrence,
                region,
            })
        })
        .collect()
}

impl Reader {
    pub(super) fn new(
        input: Input,
        locale: Locale,
        position: Option<Spot>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let Input {
            source,
            companion,
            original,
            study,
        } = input;
        let mut invalid_study = matches!(study, Some(Err(_)));
        let mut study = study.and_then(Result::ok).unwrap_or_default();
        let book = Notebook::load(&client_state_dir(), &source).ok();
        let (anchor, note, slide) = match position {
            Some(Spot::Pdf { anchor }) => (Some(anchor), None, None),
            Some(Spot::Reader { anchor, note, slide, .. }) => (anchor, note, slide),
            _ => (None, None, None),
        };
        let selected = note.and_then(|id| book.as_ref()?.entries.iter().find(|e| e.id == id))
            .map(|e| e.anchor.clone());
        let document = match original {
            Original::Text(text) => {
                let ranges = study.text_ranges(&text).unwrap_or_else(|_| {
                    invalid_study = true;
                    study = Study::default();
                    Vec::new()
                });
                Document::Text(text, ranges)
            }
            Original::Pdf(bytes) => {
                let theme = cx.theme();
                let style = PdfStyle {
                    bg: theme.muted,
                    border: theme.border,
                    placeholder_bg: theme.secondary,
                    placeholder_fg: theme.muted_foreground,
                    header_fg: theme.foreground,
                    header_muted: theme.muted_foreground,
                };
                let weak = cx.weak_entity();
                let pdf = cx.new(|cx| {
                    let mut pdf = PdfView::from_bytes(
                        source.locator.relative_path.clone().into(),
                        bytes,
                        Rc::new(move || style),
                        Rc::new(|| 1.),
                        cx,
                    );
                    pdf.set_fixed_locale(locale, cx);
                    pdf.set_external_links_enabled(false, cx);
                    if let Some(anchor) = anchor {
                        pdf.restore_reading_position(anchor.position(), cx);
                    } else {
                        pdf.fit_width(cx);
                    }
                    pdf.set_highlights(highlights(book.as_ref()), cx);
                    pdf.set_highlight_palette(
                        COLORS.map(|c| (c.label(locale).into(), c.fill())).to_vec(),
                        cx,
                    );
                    let reader = weak.clone();
                    pdf.set_on_create_highlight(Rc::new(
                        move |page, quote, occurrence, label, window, cx| {
                            let reader = reader.clone();
                            window.defer(cx, move |_, cx| {
                                let _ = reader.update(cx, |this, cx| {
                                    this.mark(
                                        Anchor::Quote {
                                            page: page + 1,
                                            quote,
                                            occurrence,
                                        },
                                        &label,
                                        cx,
                                    );
                                });
                            });
                        },
                    ));
                    let reader = weak.clone();
                    pdf.set_on_create_area(
                        Rc::new(move |page, rect, label, window, cx| {
                            let reader = reader.clone();
                            window.defer(cx, move |_, cx| {
                                let _ = reader.update(cx, |this, cx| {
                                    this.mark(
                                        Anchor::Area {
                                            page: page + 1,
                                            rect: [rect.x, rect.y, rect.w, rect.h],
                                        },
                                        &label,
                                        cx,
                                    );
                                });
                            });
                        }),
                        cx,
                    );
                    pdf.set_on_highlight(Rc::new(move |id, _, cx| {
                        let _ = weak.update(cx, |this, cx| {
                            if let Some(entry) = this
                                .book
                                .as_ref()
                                .and_then(|b| b.entries.iter().find(|e| e.id == id))
                            {
                                this.show_mark(entry.anchor.clone(), cx);
                            }
                        });
                    }));
                    pdf
                });
                cx.subscribe(&pdf, |this, pdf, event: &PdfEvent, cx| match event {
                    PdfEvent::LockChanged => {
                        let count = pdf.read(cx).page_count();
                        if count > 0 && this.study.0.iter().any(|p| p.last_page > count) {
                            this.invalid_study = true;
                            this.study = Study::default();
                            this.active = None;
                            cx.notify();
                        }
                    }
                    PdfEvent::ReadingPositionChanged => {
                        if let Some(position) = pdf.read(cx).reading_position() {
                            this.save_position = Some(cx.spawn(async move |reader, cx| {
                                smol::Timer::after(std::time::Duration::from_millis(250)).await;
                                let _ = reader.update(cx, |_, cx| cx.emit(Moved { edited: false }));
                            }));
                            if position.page + 1 != this.page {
                                this.follow(position.page + 1, None, cx);
                            }
                        }
                    }
                    PdfEvent::PageClicked { page, y, .. } => this.follow(page + 1, Some(*y), cx),
                    PdfEvent::PageTextSelected { page, y, .. } => {
                        this.follow(page + 1, Some(*y), cx);
                        if let Some((page, selection)) = pdf.read(cx).selected_highlight() {
                            this.show_mark(
                                Anchor::Quote {
                                    page: page + 1,
                                    quote: selection.quote,
                                    occurrence: selection.occurrence,
                                },
                                cx,
                            );
                        }
                    }
                    PdfEvent::SelectionCleared => {
                        if this
                            .selected
                            .as_ref()
                            .is_some_and(|a| this.book.as_ref().is_none_or(|b| b.find(a).is_none()))
                        {
                            this.selected = None;
                            cx.notify();
                        }
                    }
                    _ => {}
                })
                .detach();
                cx.on_release_in(window, |this, window, cx| {
                    if let Document::Pdf(pdf) = &this.document {
                        pdf.update(cx, |pdf, cx| pdf.release(window, cx));
                    }
                })
                .detach();
                Document::Pdf(pdf)
            }
        };
        let page = anchor.map_or(1, |a| a.position().page + 1);
        let paragraph = selected.as_ref().and_then(|note| study.0.iter().position(|p| &p.anchor() == note));
        let active = paragraph.or_else(|| study.on_page(None, page, None))
            .or_else(|| (!study.0.is_empty()).then_some(0));
        let panel = invalid_study
            || active.is_some()
            || book.as_ref().is_none_or(|b| !b.entries.is_empty());
        let mut reader = Self {
            locale,
            source,
            companion,
            slide,
            save_position: None,
            showing_studio: false,
            studio: None,
            document,
            study,
            invalid_study,
            book,
            save_failed: false,
            draft: None,
            page,
            active,
            selected,
            term: None,
            original_scroll: ScrollHandle::new(),
            panel_scroll: ScrollHandle::new(),
            panel,
            paper: None,
            show_paper: false,
            width: 0.,
            font: FontChoice::default(),
        };
        if let Some(index) = paragraph {
            reader.original_scroll.scroll_to_top_of_item(index);
        }
        if slide.is_some() {
            reader.toggle_slides(cx);
        }
        reader
    }

    pub(super) fn desk_place(&self, cx: &gpui_kit::App) -> Option<Place> {
        let anchor = match &self.document {
            Document::Pdf(pdf) => pdf.read(cx).reading_position().map(Into::into),
            _ => None,
        };
        let note = self.book.as_ref().and_then(|book| {
            self.selected.as_ref().and_then(|a| book.find(a))
                .or_else(|| book.find(&self.study.0.get(self.active?)?.anchor()))
        }).map(|entry| entry.id);
        let slide = self.slide.filter(|_| self.showing_studio);
        if anchor.is_none() && note.is_none() && slide.is_none() { return None; }
        Some(Place {
            version: self.source.sha256.clone(),
            spot: Spot::Reader { study: self.companion.clone(), anchor, note, slide },
        })
    }

    pub(super) fn layout(&mut self, width: f32, font: FontChoice) {
        self.width = width;
        self.font = font;
    }

    fn follow(&mut self, page: usize, y: Option<f32>, cx: &mut Context<Self>) {
        self.page = page;
        let active = self.study.on_page(self.active, page, y);
        if self.selected.as_ref().is_some_and(|a| a.page() != page) {
            self.selected = None;
        }
        if self.active != active {
            self.active = active;
            self.term = None;
            self.panel_scroll = ScrollHandle::new();
        }
        cx.notify();
    }

    fn jump(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(p) = self.study.0.get(index) else {
            return;
        };
        self.active = Some(index);
        self.selected = None;
        self.term = None;
        self.page = p.page;
        self.panel = true;
        self.panel_scroll = ScrollHandle::new();
        match &self.document {
            Document::Pdf(pdf) => pdf.update(cx, |pdf, cx| {
                if let Some(y) = p.y.filter(|y| *y > 0.32) {
                    pdf.reveal_position(p.page - 1, y, cx);
                } else {
                    pdf.go_to_page(p.page - 1, cx);
                }
            }),
            Document::Text(..) => self.original_scroll.scroll_to_top_of_item(index),
        }
        cx.notify();
    }

    fn show_mark(&mut self, anchor: Anchor, cx: &mut Context<Self>) {
        self.panel = true;
        self.follow(anchor.page(), None, cx);
        self.selected = Some(anchor);
        cx.emit(Moved { edited: false });
        self.panel_scroll = ScrollHandle::new();
        cx.notify();
    }

    fn mark(&mut self, anchor: Anchor, label: &str, cx: &mut Context<Self>) {
        let color = COLORS
            .into_iter()
            .find(|c| c.label(self.locale) == label)
            .unwrap_or_default();
        let note = self
            .book
            .as_ref()
            .and_then(|book| book.find(&anchor))
            .map(|e| e.note.clone())
            .unwrap_or_default();
        self.show_mark(anchor.clone(), cx);
        self.save(anchor, Some((color, note)), cx);
    }

    fn save(&mut self, anchor: Anchor, change: Option<(Color, String)>, cx: &mut Context<Self>) {
        let Some(book) = self.book.as_mut() else {
            return;
        };
        let deleted = change.is_none();
        self.save_failed = book
            .edit(&client_state_dir(), anchor.clone(), change)
            .is_err();
        if !self.save_failed {
            cx.emit(Moved { edited: true });
            if deleted && self.selected.as_ref() == Some(&anchor) {
                self.selected = None;
            }
            if let Document::Pdf(pdf) = &self.document {
                pdf.update(cx, |pdf, cx| {
                    pdf.clear_text_selection(cx);
                    pdf.set_highlights(highlights(Some(book)), cx);
                });
            }
        }
        cx.notify();
    }

    fn edit(&mut self, anchor: Anchor, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .placeholder(self.locale.text("fuzukue-client-reading-note"));
            if let Some(entry) = self.book.as_ref().and_then(|b| b.find(&anchor)) {
                input.set_value(entry.note.clone(), window, cx);
            }
            input
        });
        self.draft = Some(Draft { anchor, input });
        self.panel_scroll = ScrollHandle::new();
        cx.notify();
    }

    fn save_note(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let text = draft.input.read(cx).value().to_string();
        let anchor = draft.anchor.clone();
        let color = self
            .book
            .as_ref()
            .and_then(|b| b.find(&anchor))
            .map(|e| e.color)
            .unwrap_or_default();
        let remove = matches!(anchor, Anchor::Paragraph { .. }) && text.trim().is_empty();
        self.save(anchor, (!remove).then_some((color, text)), cx);
        if !self.save_failed {
            self.draft = None;
        }
    }
}

impl Reader {
    /// A quote occurrence has no stable PDF rectangle. Only carry forward
    /// measured areas or the page, and let the researcher explicitly choose.
    pub(super) fn source_selection(&self, cx: &gpui_kit::App)
        -> Option<(String, fuzukue_server_protocol::source_reference::SourceLocation)> {
        use crate::research::sources::{pdf_location, span};
        let location = match &self.document {
            Document::Pdf(pdf) => match self.selected.as_ref() {
                Some(Anchor::Area { page, rect: [x,y,w,h] }) => pdf_location(page.checked_sub(1)?,
                    Some(NormRect { x:*x, y:*y, w:*w, h:*h }))?,
                _ => pdf_location(pdf.read(cx).reading_position()?.page, None)?,
            },
            Document::Text(_, ranges) => span(ranges.get(self.active?)?.clone())?,
        };
        Some((self.source.sha256.clone(), location))
    }
}
