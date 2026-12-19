//! The Files reader supplies a snapshot of just the available selections.
//! The editor owns its own input and history, independent of the notebook.
mod view;

use super::{Document, Reader};
use crate::{
    client_state_dir,
    reading::{
        slides::{self, Content, Deck, Element as Item, Field, Format, Origin, Picture, Slide},
        Anchor,
    },
};
use fuzukue_i18n::{FluentArgs, Locale};
use gpui_kit::{
    component::input::TextareaState, AppContext as _, ClipboardEntry, Context, Entity, WeakEntity,
    Window,
};
use std::sync::Arc;

struct Choices {
    slides: Vec<(&'static str, Slide)>,
    pdf: Option<(Arc<gpui_pdf::Document>, usize)>,
    area: Option<(Anchor, Option<u64>)>,
    tex: Option<Arc<str>>,
}

impl Reader {
    pub(in crate::files_tab) fn toggle_slides(&mut self, cx: &mut Context<Self>) {
        if self.showing_studio {
            self.showing_studio = false;
            cx.notify();
            return;
        }
        let mut choices = Choices {
            slides: Vec::new(),
            pdf: None,
            area: None,
            tex: None,
        };
        let id = |a| self.book.as_ref().and_then(|b| b.find(a)).map(|e| e.id);
        if let Some(a) = &self.selected {
            match a {
                Anchor::Quote { .. } => {
                    if let Ok(slide) = Slide::quote(a.clone(), id(a)) {
                        choices.slides.push(("fuzukue-client-slides-quote", slide));
                    }
                }
                Anchor::Area { .. } => choices.area = Some((a.clone(), id(a))),
                _ => {}
            }
        }
        if let Some(p) = self.active.and_then(|i| self.study.0.get(i)) {
            for (label, field) in [
                ("fuzukue-client-slides-original", Field::Original),
                ("fuzukue-client-slides-translation", Field::Translation),
                ("fuzukue-client-slides-explanation", Field::Explanation),
            ] {
                if let Ok(slide) = Slide::study(p, field, &self.study.1) {
                    choices.slides.push((label, slide));
                }
            }
        }
        match &self.document {
            Document::Pdf(pdf) => {
                choices.pdf = pdf.read(cx).loaded_document().map(|doc| (doc, self.page))
            }
            Document::Text(text, _) if slides::is_beamer(text) => {
                choices.tex = Some(text.as_str().into())
            }
            _ => {}
        }
        if let Some(studio) = &self.studio {
            studio.update(cx, |studio, cx| {
                studio.choices = choices;
                studio.screen = Screen::Import;
                cx.notify();
            });
        } else {
            let reader = cx.weak_entity();
            let deck = Deck::load(&client_state_dir(), &self.source).ok();
            let resume = self.slide.filter(|&(revision, index)| {
                deck.as_ref()
                    .is_some_and(|d| d.revision == revision && index < d.slides.len())
            });
            let mut revision = deck.as_ref().map(|d| d.revision);
            let studio = cx.new(|_| Studio {
                reader,
                deck,
                choices,
                locale: self.locale,
                screen: if resume.is_some() {
                    Screen::Edit
                } else {
                    Screen::Import
                },
                current: resume.map_or(0, |(_, i)| i),
                selected: 0,
                history: Vec::new(),
                draft: None,
                notice: None,
                busy: false,
            });
            cx.observe(&studio, move |this, studio, cx| {
                let studio = studio.read(cx);
                let Some(deck) = &studio.deck else { return };
                let next =
                    (studio.current < deck.slides.len()).then_some((deck.revision, studio.current));
                let edited = revision.replace(deck.revision) != Some(deck.revision);
                if edited || this.slide != next {
                    this.slide = next;
                    cx.emit(super::Moved { edited });
                }
            })
            .detach();
            self.studio = Some(studio);
            if self.slide.take().is_some() && resume.is_none() {
                return;
            }
            self.slide = resume;
        }
        self.showing_studio = true;
        cx.notify();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Import,
    Edit,
    Review(bool),
}

struct Input {
    index: Option<usize>,
    citation: bool,
    text: Entity<TextareaState>,
}

pub(super) struct Studio {
    reader: WeakEntity<Reader>,
    deck: Option<Deck>,
    locale: Locale,
    choices: Choices,
    screen: Screen,
    current: usize,
    selected: usize,
    history: Vec<(Deck, usize, usize)>,
    draft: Option<Input>,
    notice: Option<&'static str>,
    busy: bool,
}

#[derive(Clone, Copy)]
enum Action {
    Return,
    Screen(Screen),
    Import(usize),
    Blank,
    Page(bool),
    Frames,
    Undo,
    Go(usize),
    Select(usize),
    AddText(bool),
    Change,
    Apply,
    Cancel,
    Box,
    Paste(bool),
    Delete,
    DeleteSlide,
    Adjust(i32, i32, i32, i32),
    Export(Format),
}

impl Studio {
    fn label(&self, origin: &Origin) -> String {
        let mut args = FluentArgs::new();
        let page = |n: usize| {
            let mut args = FluentArgs::new();
            args.set("page", n);
            self.locale.format("fuzukue-client-reading-page", &args)
        };
        match origin {
            Origin::Study {
                anchor:
                    Anchor::Paragraph {
                        page: n,
                        section_id,
                        paragraph_id,
                    },
                last_page,
                ..
            } => {
                let range = if n == last_page {
                    page(*n)
                } else {
                    format!("{}–{last_page}", page(*n))
                };
                format!("{range} · § {section_id} / {paragraph_id}")
            }
            Origin::Page(n) => page(*n),
            Origin::Selection { anchor, .. } => page(anchor.page()),
            Origin::Frame(i) => {
                args.set("number", *i);
                self.locale.format("fuzukue-client-slides-frame", &args)
            }
            _ => self.locale.text("fuzukue-client-slides-blank").into(),
        }
    }

    fn commit(&mut self, mut next: Deck, current: usize, selected: usize, undo: bool) {
        if next.save(&client_state_dir()).is_err() {
            self.notice = Some("fuzukue-client-slides-failed");
            return;
        }
        let prior = self.deck.replace(next).unwrap();
        if undo {
            self.history.pop();
        } else {
            self.history.push((prior, self.current, self.selected));
            if self.history.len() > 40 {
                self.history.remove(0);
            }
        }
        self.current = current;
        self.selected = selected;
        self.draft = None;
        self.screen = Screen::Edit;
    }

    fn append(&mut self, mut slide: Slide) {
        let Some(mut next) = self.deck.clone() else {
            return;
        };
        let i = next.slides.len();
        if !matches!(slide.origin, Origin::Blank) {
            slide.cite(format!(
                "{} · {}",
                self.label(&slide.origin),
                next.source.sha256.chars().take(12).collect::<String>()
            ));
        }
        next.slides.push(slide);
        self.commit(next, i, 0, false);
    }

    fn page(&mut self, crop: bool, cx: &mut Context<Self>) {
        let Some((doc, mut page)) = self.choices.pdf.clone() else {
            return;
        };
        let (rect, origin) = if crop {
            let Some((anchor @ Anchor::Area { rect, .. }, annotation_id)) =
                self.choices.area.clone()
            else {
                return;
            };
            page = anchor.page();
            (
                Some(rect),
                Origin::Selection {
                    anchor,
                    annotation_id,
                },
            )
        } else {
            (None, Origin::Page(page))
        };
        self.busy = true;
        cx.spawn(async move |view, cx| {
            let rendered = smol::unblock(move || Picture::page(&doc, page, rect)).await;
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                match rendered {
                    Ok(pic) => this.append(Slide {
                        origin,
                        background: Some(pic),
                        items: Vec::new(),
                    }),
                    Err(_) => this.notice = Some("fuzukue-client-slides-import-error"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export(&mut self, format: Format, cx: &mut Context<Self>) {
        let Screen::Review(include) = self.screen else {
            return;
        };
        let Some(deck) = &self.deck else { return };
        let publication = deck.publication(include);
        let suggested = match format {
            Format::Pdf => "slides.pdf",
            Format::Pptx => "slides.pptx",
            Format::Beamer => "slides-beamer",
        };
        let directory = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(client_state_dir);
        let prompt = cx.prompt_for_new_path(&directory, Some(suggested));
        self.busy = true;
        self.screen = Screen::Review(false);
        cx.spawn(async move |view, cx| {
            let result = match prompt.await {
                Ok(Ok(Some(path))) => Some(
                    smol::unblock(move || publication.write(format, &path))
                        .await
                        .is_ok(),
                ),
                Ok(Ok(None)) => None,
                _ => Some(false),
            };
            let _ = view.update(cx, |this, cx| {
                this.busy = false;
                this.notice = result.map(|ok| {
                    if ok {
                        "fuzukue-client-slides-saved"
                    } else {
                        "fuzukue-client-slides-export-error"
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn editing(&self) -> bool {
        self.busy || self.draft.is_some()
    }

    pub(super) fn desk_slide(
        &mut self,
        action: fuzukue_server_protocol::ui::Action,
        args: &fuzukue_server_protocol::ui::Args,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> fuzukue_server_protocol::ui::Status {
        use fuzukue_server_protocol::ui::{Action::*, Status::*};
        if self.busy || self.draft.is_some() {
            return Busy;
        }
        let Some(deck) = &self.deck else {
            return Unavailable;
        };
        let index = args
            .page
            .or(args.line)
            .and_then(|n| n.checked_sub(1))
            .map(|n| n as usize);
        let command = match action {
            SlideImport => Action::Screen(Screen::Import),
            SlideBlank => Action::Blank,
            SlideQuote => {
                let Some(i) = index.filter(|i| *i < self.choices.slides.len()) else {
                    return OutOfRange;
                };
                Action::Import(i)
            }
            SlidePage if self.choices.pdf.is_some() => match args.query.as_deref() {
                Some("page") => Action::Page(false),
                Some("area") if self.choices.area.is_some() => Action::Page(true),
                _ => return Unavailable,
            },
            SlideFrames if self.choices.tex.is_some() => Action::Frames,
            SlideUndo if !self.history.is_empty() => Action::Undo,
            _ if deck.slides.get(self.current).is_none() => return Unavailable,
            SlideEdit => Action::Screen(Screen::Edit),
            SlideText if self.screen == Screen::Edit => Action::AddText(false),
            SlideBox if self.screen == Screen::Edit => Action::Box,
            SlideChange | SlideAdjust if self.screen == Screen::Edit => {
                let Some(item) = deck.slides[self.current].items.get(self.selected) else {
                    return OutOfRange;
                };
                if action == SlideChange {
                    if matches!(item.content, Content::Image(_)) {
                        return Unavailable;
                    }
                    Action::Change
                } else {
                    let Some(step @ 1..=960) = args.column else {
                        return OutOfRange;
                    };
                    let v = step as i32;
                    let (x, y, w, h) = match args.query.as_deref() {
                        Some("left") => (-v, 0, 0, 0),
                        Some("right") => (v, 0, 0, 0),
                        Some("up") => (0, -v, 0, 0),
                        Some("down") => (0, v, 0, 0),
                        Some("wider") => (0, 0, v, 0),
                        Some("narrower") => (0, 0, -v, 0),
                        Some("taller") => (0, 0, 0, v),
                        Some("shorter") => (0, 0, 0, -v),
                        _ => return Unavailable,
                    };
                    let mut rect = item.rect;
                    rect.adjust(x, y, w, h);
                    if rect == item.rect {
                        return OutOfRange;
                    }
                    Action::Adjust(x, y, w, h)
                }
            }
            SlideReview => Action::Screen(Screen::Review(false)),
            SlideGo if self.screen != Screen::Import => {
                let Some(i) = index.filter(|&i| i < deck.slides.len()) else {
                    return OutOfRange;
                };
                Action::Go(i)
            }
            SlideSelect if self.screen == Screen::Edit => {
                let Some(i) = index.filter(|&i| i < deck.slides[self.current].items.len()) else {
                    return OutOfRange;
                };
                Action::Select(i)
            }
            _ => return Unavailable,
        };
        self.act(command, window, cx);
        if self.notice.is_some() {
            return Failed;
        }
        if let Some(draft) = &self.draft {
            if let Some(text) = args.text.clone() {
                draft
                    .text
                    .update(cx, |input, cx| input.set_value(text, window, cx));
            }
            return Confirmation;
        }
        if self.busy {
            Queued
        } else {
            Applied
        }
    }

    fn act(&mut self, a: Action, window: &mut Window, cx: &mut Context<Self>) {
        use Action::*;
        if self.busy {
            return;
        }
        self.notice = None;
        cx.notify();
        if matches!(a, Return) {
            let _ = self.reader.update(cx, |reader, cx| {
                reader.showing_studio = false;
                cx.notify();
            });
            return;
        }
        let Some(deck) = &self.deck else { return };
        match a {
            Return => {}
            Screen(screen) => self.screen = screen,
            Blank => self.append(Slide::blank()),
            Import(i) => self.append(self.choices.slides[i].1.clone()),
            Page(crop) => self.page(crop, cx),
            Frames => {
                let Some(tex) = &self.choices.tex else { return };
                let mut next = deck.clone();
                let i = next.slides.len();
                if next.import_beamer(tex).is_err() {
                    self.notice = Some("fuzukue-client-slides-import-error");
                    return;
                }
                self.commit(next, i, 0, false);
            }
            Export(format) => self.export(format, cx),
            Undo => {
                if let Some((prev, i, j)) = self.history.last().cloned() {
                    let mut next = deck.clone();
                    next.restore(&prev);
                    self.commit(next, i, j, true);
                }
            }
            Go(i) => {
                self.current = i;
                self.selected = 0;
            }
            Select(i) => self.selected = i,
            Cancel => self.draft = None,
            AddText(_) | Change => {
                let el = deck.slides[self.current].items.get(self.selected);
                if matches!(a, Change)
                    && el.is_some_and(|e| matches!(e.content, Content::Box { .. }))
                {
                    let mut next = deck.clone();
                    if let Content::Box { filled } =
                        &mut next.slides[self.current].items[self.selected].content
                    {
                        *filled = !*filled;
                    }
                    self.commit(next, self.current, self.selected, false);
                    return;
                }
                let editing = matches!(a, Change);
                let citation = if editing {
                    el.is_some_and(|e| matches!(e.content, Content::Citation(_)))
                } else {
                    matches!(a, AddText(true))
                };
                let text = cx.new(|cx| {
                    let mut input = TextareaState::new(window, cx);
                    if let Some(value) = el.filter(|_| editing).and_then(Item::text) {
                        input.set_value(value.to_owned(), window, cx);
                    }
                    input
                });
                self.draft = Some(Input {
                    index: editing.then_some(self.selected),
                    citation,
                    text,
                });
            }
            _ => {
                let mut next = deck.clone();
                let mut i = self.current;
                let mut j = self.selected;
                let Some(slide) = next.slides.get_mut(i) else {
                    return;
                };
                let items = &mut slide.items;
                match a {
                    DeleteSlide => {
                        next.slides.remove(i);
                        i = i.min(next.slides.len().saturating_sub(1));
                        j = 0;
                    }
                    Delete => {
                        items.remove(j);
                        j = j.saturating_sub(1);
                    }
                    Adjust(x, y, w, h) => items[j].rect.adjust(x, y, w, h),
                    Box => {
                        j = items.len();
                        items.push(Item::new(Content::Box { filled: false }));
                    }
                    Paste(replace) => {
                        let pic = cx.read_from_clipboard().and_then(|clip| {
                            clip.entries().iter().find_map(|entry| match entry {
                                ClipboardEntry::Image(img) => Picture::paste(&img.bytes).ok(),
                                _ => None,
                            })
                        });
                        let Some(pic) = pic else {
                            self.notice = Some("fuzukue-client-slides-paste-error");
                            return;
                        };
                        if replace {
                            items[j].content = Content::Image(pic);
                        } else {
                            j = items.len();
                            items.push(Item::new(Content::Image(pic)));
                        }
                    }
                    Apply => {
                        let Some(input) = &self.draft else { return };
                        let value = input.text.read(cx).value().to_string();
                        let content = if input.citation {
                            Content::Citation(value)
                        } else {
                            Content::Text(value)
                        };
                        if let Some(index) = input.index {
                            items[index].content = content;
                            j = index;
                        } else {
                            j = items.len();
                            items.push(Item::new(content));
                        }
                    }
                    _ => return,
                }
                self.commit(next, i, j, false);
            }
        }
    }
}
