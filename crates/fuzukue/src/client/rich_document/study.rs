//! The study reader is a projection of the current document, never an editor
//! for its JSON. Reading preferences and section memos stay on the client.
use std::{
    collections::HashMap,
    net::SocketAddr,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

use fuzukue_i18n::Locale;
use fuzukue_server_protocol::DocumentLocator;
use gpui_kit::{
    base::{Selectable as _, StyledExt as _},
    component::{
        button::ButtonVariants as _,
        input::{InputEvent, Textarea, TextareaState},
        tooltip::Tooltip,
        ActiveTheme as _,
    },
    div,
    prelude::*,
    px, relative, Context, Div, Entity, Focusable as _, HighlightStyle, InteractiveText, ScrollHandle,
    SharedString, StyledText, Task, WeakEntity, Window,
};
use gpui_pdf::{Highlight, PdfEvent, PdfView, ReadingPosition};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{sibling_path, Viewer};
use crate::{
    document_content::DocumentFile,
    preferences,
    sizes::touch_button,
    study_reader::{self, Section, Study, Term},
};

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
enum Tab {
    #[default]
    Lecture,
    Translation,
    Notes,
}

impl Tab {
    fn text(self, section: &Section) -> Option<&str> {
        match self {
            Self::Lecture => Some(section.lecture.as_str()),
            Self::Translation => section.translation.as_deref(),
            Self::Notes => section.notes.as_deref(),
        }
        .filter(|s| !s.trim().is_empty())
    }
}

#[derive(Clone, Copy, Default, Serialize, Deserialize, PartialEq, Debug)]
enum Side {
    Original,
    #[default]
    Commentary,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Progress {
    section: String,
    tab: Tab,
    active: Side,
    original: usize,
    commentary: usize,
    original_top: Option<usize>,
    commentary_top: Option<usize>,
    independent: bool,
    swapped: bool,
    split: usize,
    hide_terms: bool,
    show_pdf: bool,
    pdf: Option<SavedPdf>,
    memos: HashMap<String, String>,
}

#[derive(Serialize, Deserialize)]
struct SavedPdf {
    path: String,
    section: String,
    page: usize,
    x: f32,
    y: f32,
    zoom: Option<f32>,
    fit_page: bool,
}

impl SavedPdf {
    fn new(path: String, section: String, position: ReadingPosition) -> Self {
        let ReadingPosition {
            page,
            x,
            y,
            zoom,
            fit_page,
        } = position;
        Self {
            path,
            section,
            page,
            x,
            y,
            zoom,
            fit_page,
        }
    }

    fn position(&self) -> ReadingPosition {
        ReadingPosition {
            page: self.page,
            x: self.x,
            y: self.y,
            zoom: self.zoom,
            fit_page: self.fit_page,
        }
    }
}

#[derive(PartialEq, Eq, Clone)]
enum PdfSource {
    Remote(SocketAddr, DocumentLocator, Locale),
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    Fixture(PathBuf),
}

pub(super) struct PdfPane {
    source: PdfSource,
    request: Rc<()>,
    task: Option<Task<()>>,
    view: Option<Entity<Viewer>>,
    pdf: Option<WeakEntity<PdfView>>,
    anchor: Option<(usize, Option<String>)>,
    unavailable: bool,
}

fn pdf_locator(parent: &DocumentLocator, path: &str) -> Option<DocumentLocator> {
    if !super::figures::relative_reader_path(path)
        || path
            .split('/')
            .any(|part| matches!(part, "." | "..") || part.ends_with(['.', ' ']))
        || !path.to_ascii_lowercase().ends_with(".pdf")
    {
        return None;
    }
    Some(DocumentLocator {
        relative_path: sibling_path(&parent.relative_path, path)?,
        ..parent.clone()
    })
}

fn pdf_anchor(section: &Section) -> (usize, Option<String>) {
    let page = section.source.page.unwrap_or(1).saturating_sub(1) as usize;
    let quote = section
        .source
        .quote
        .as_ref()
        .filter(|quote| !quote.trim().is_empty())
        .cloned();
    (page, quote)
}

fn settings_path(directory: &Path, host: &str, document: &str) -> PathBuf {
    let key = Sha256::digest(format!("{host}\0{document}").as_bytes());
    directory.join("study-reader").join(format!("{key:x}.json"))
}

struct Glossary {
    names: HashMap<char, Vec<(String, usize)>>,
}

struct Paragraph {
    text: SharedString,
    marks: Rc<Vec<(Range<usize>, usize)>>,
}

impl Glossary {
    fn new(terms: &[Term]) -> Self {
        let mut names = HashMap::<char, Vec<(String, usize)>>::new();
        for (index, term) in terms.iter().enumerate() {
            for name in std::iter::once(&term.term).chain(&term.aliases) {
                if let Some(first) = name.chars().next() {
                    names.entry(first).or_default().push((name.clone(), index));
                }
            }
        }
        for group in names.values_mut() {
            group.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        }
        Self { names }
    }

    fn paragraphs(&self, source: &str, show_terms: bool) -> Vec<Paragraph> {
        source
            .replace("\r\n", "\n")
            .split("\n\n")
            .filter(|p| !p.trim().is_empty())
            .map(|p| {
                let mut text = String::new();
                let mut marks = Vec::new();
                let mut rest = p;
                while let Some(first) = rest.chars().next() {
                    let hit = show_terms
                        .then(|| {
                            self.names
                                .get(&first)
                                .and_then(|group| group.iter().find(|(name, _)| rest.starts_with(name)))
                        })
                        .flatten();
                    if let Some((name, index)) = hit {
                        let begin = text.len();
                        text.push_str(name);
                        text.push('⁎');
                        marks.push((begin..text.len(), *index));
                        rest = &rest[name.len()..];
                    } else {
                        text.push(first);
                        rest = &rest[first.len_utf8()..];
                    }
                }
                Paragraph {
                    text: text.into(),
                    marks: Rc::new(marks),
                }
            })
            .collect()
    }
}

#[derive(Default)]
struct TextPane {
    paragraphs: Vec<Paragraph>,
    scroll: ScrollHandle,
}

pub(super) struct State {
    study: Study,
    glossary: Glossary,
    section: usize,
    progress: Progress,
    path: Option<PathBuf>,
    error: Option<&'static str>,
    original: TextPane,
    commentary: TextPane,
    contents: bool,
    details: bool,
    reveal_pdf: bool,
    size: usize,
    definition: Option<usize>,
    memo: Option<Entity<TextareaState>>,
}

impl State {
    pub(super) fn open(
        path: &Path,
        source: &str,
        file: Option<&crate::document_content::DocumentFile>,
    ) -> Option<Self> {
        if !path.file_name()?.to_str()?.ends_with(".study.md") {
            return None;
        }
        let study = study_reader::parse(source).ok()?;
        let path =
            file.map(|file| settings_path(&crate::client_state_dir(), &file.locator.toryo_id, &file.id));
        Some(Self::new(study, path))
    }

    fn new(study: Study, path: Option<PathBuf>) -> Self {
        let mut error = None;
        let mut progress: Progress = path
            .as_ref()
            .and_then(|path| {
                let saved = preferences::load(path);
                if saved.is_none() && path.try_exists().unwrap_or(true) {
                    error = Some("fuzukue-client-document-preferences-read-error");
                }
                saved
            })
            .unwrap_or_default();
        progress.split %= 3;
        let section = study
            .sections
            .iter()
            .position(|s| s.id == progress.section)
            .unwrap_or_else(|| {
                progress.original = 0;
                progress.commentary = 0;
                progress.original_top = None;
                progress.commentary_top = None;
                progress.tab = Tab::Lecture;
                0
            });
        let mut state = Self {
            glossary: Glossary::new(&study.terms),
            study,
            path,
            progress,
            section,
            error,
            original: TextPane::default(),
            commentary: TextPane::default(),
            contents: false,
            details: false,
            reveal_pdf: false,
            size: 0,
            definition: None,
            memo: None,
        };
        state.load_section();
        state
    }

    fn current(&self) -> &Section {
        &self.study.sections[self.section]
    }

    #[cfg(any(test, all(target_os = "linux", feature = "headless-shot"),
        all(target_os = "macos", feature = "study-window-check")))]
    pub(super) fn panes_ready(&self, wide: bool) -> bool {
        let left = self.original.scroll.bounds();
        let right = self.commentary.scroll.bounds();
        left.size.width > px(0.)
            && right.size.width > px(0.)
            && left.size.height > px(0.)
            && right.size.height > px(0.)
            && if wide {
                left.right() <= right.left()
            } else {
                left.bottom() <= right.top()
            }
    }

    fn load_section(&mut self) {
        let section = &self.study.sections[self.section];
        self.progress.section.clone_from(&section.id);
        if self.progress.tab.text(section).is_none() {
            self.progress.tab = Tab::Lecture;
        }
        self.load_paragraphs();
        self.definition = None;
        self.memo = None;
        self.align(true);
        for (pane, top) in [
            (&self.original, self.progress.original_top),
            (&self.commentary, self.progress.commentary_top),
        ] {
            if let Some(top) = top.filter(|top| *top < pane.paragraphs.len()) {
                pane.scroll.scroll_to_top_of_item(top);
            }
        }
    }

    fn load_paragraphs(&mut self) {
        let section = &self.study.sections[self.section];
        let show_terms = !self.progress.hide_terms;
        self.original.paragraphs = self
            .glossary
            .paragraphs(section.source.original.as_deref().unwrap_or_default(), show_terms);
        self.commentary.paragraphs = self
            .glossary
            .paragraphs(self.progress.tab.text(section).unwrap(), show_terms);
    }

    fn select(&mut self, index: usize) {
        self.contents = false;
        if index != self.section {
            self.section = index;
            self.progress.original = 0;
            self.progress.commentary = 0;
            self.progress.original_top = None;
            self.progress.commentary_top = None;
            self.progress.tab = Tab::Lecture;
            self.load_section();
        }
    }

    fn select_from_pdf(&mut self, path: &str, page: usize) {
        if self.progress.independent {
            return;
        }
        let matches_page =
            |section: &Section| section.source.pdf.as_deref() == Some(path) && pdf_anchor(section).0 == page;
        if !matches_page(self.current()) {
            if let Some(index) = self.study.sections.iter().position(matches_page) {
                self.select(index);
            }
        }
    }

    fn pdf_path(&self) -> Option<&str> {
        self.progress
            .show_pdf
            .then(|| self.current().source.pdf.as_deref())
            .flatten()
    }

    fn saved_pdf_position(&self, path: &str) -> Option<ReadingPosition> {
        self.progress
            .pdf
            .as_ref()
            .filter(|pdf| pdf.path == path)
            .map(SavedPdf::position)
    }

    fn should_follow_pdf(&self, path: &str) -> bool {
        self.progress.pdf.as_ref().is_none_or(|saved| {
            saved.path != path || (!self.progress.independent && saved.section != self.progress.section)
        })
    }

    fn switch_tab(&mut self, tab: Tab) {
        if let Some(text) = tab.text(self.current()) {
            self.commentary.paragraphs = self.glossary.paragraphs(text, !self.progress.hide_terms);
            self.progress.tab = tab;
            self.progress.commentary_top = None;
            self.definition = None;
            self.align(true);
        }
    }

    fn navigate(&mut self, side: Side, index: usize) {
        let sync_text = !self.progress.independent && self.pdf_path().is_none();
        self.progress.active = side;
        match side {
            Side::Original => {
                self.progress.original = index;
                if sync_text {
                    self.progress.commentary_top = None;
                }
            }
            Side::Commentary => {
                self.progress.commentary = index;
                if sync_text {
                    self.progress.original_top = None;
                }
            }
        }
        self.align(false);
    }

    fn align(&mut self, restore: bool) {
        let sync_text = !self.progress.independent && self.pdf_path().is_none();
        let p = &mut self.progress;
        if sync_text {
            match p.active {
                Side::Original => p.commentary = p.original,
                Side::Commentary => p.original = p.commentary,
            }
        }
        for (side, pane, index) in [
            (Side::Original, &self.original, &mut p.original),
            (Side::Commentary, &self.commentary, &mut p.commentary),
        ] {
            *index = (*index).min(pane.paragraphs.len().saturating_sub(1));
            if restore || (sync_text && side != p.active) {
                pane.scroll.scroll_to_item(*index);
            }
        }
    }

    fn persist(&mut self) {
        // Never replace unreadable preferences, which may contain local notes.
        if self.error == Some("fuzukue-client-document-preferences-read-error") {
            return;
        }
        if let Some(path) = &self.path {
            self.error = preferences::save(path, &self.progress)
                .err()
                .map(|_| "fuzukue-client-document-preferences-error");
        }
    }

    fn record_scroll(&mut self, side: Side) {
        let (pane, top) = match side {
            Side::Original => (&self.original, &mut self.progress.original_top),
            Side::Commentary => (&self.commentary, &mut self.progress.commentary_top),
        };
        if !pane.paragraphs.is_empty() {
            let current = Some(pane.scroll.top_item());
            if *top != current {
                *top = current;
                self.persist();
            }
        }
    }
}

impl Viewer {
    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn shot_study_pdf(&self, cx: &gpui_kit::App) -> Option<Entity<PdfView>> {
        self.study_pdf
            .as_ref()?
            .view
            .as_ref()?
            .read(cx)
            .remote_pdf()
            .cloned()
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(super) fn shot_study_section(&self, id: &str) -> bool {
        self.study.as_ref().is_some_and(|state| state.current().id == id)
    }

    pub(super) fn refresh_study(&mut self) {
        self.study = State::open(
            &self.path,
            &self.document.source,
            self.remote.as_ref().map(|r| &r.file),
        );
    }

    fn study_pdf_source(&self) -> Option<PdfSource> {
        let path = self.study.as_ref()?.pdf_path()?;
        if let Some(remote) = &self.remote {
            return Some(PdfSource::Remote(
                remote.address,
                pdf_locator(&remote.file.locator, path)?,
                remote.locale,
            ));
        }
        #[cfg(all(target_os = "linux", feature = "headless-shot"))]
        return super::figures::fixture_path(&self.path, path).map(PdfSource::Fixture);
        #[cfg(not(all(target_os = "linux", feature = "headless-shot")))]
        None
    }

    pub(super) fn release_study_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pane) = self.study_pdf.take() {
            if let Some(view) = pane.view {
                view.update(cx, |view, cx| view.release_tab(window, cx));
            }
        }
    }

    pub(super) fn sync_study_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.study_pdf_source();
        if self.study_pdf.as_ref().map(|pane| &pane.source) != source.as_ref() {
            self.release_study_pdf(window, cx);
            if let Some(source) = source {
                self.load_study_pdf(source, window, cx);
            }
        }
        let Some(pane) = &mut self.study_pdf else { return };
        let Some(view) = pane.view.as_ref() else { return };
        let Some(pdf) = view.read(cx).remote_pdf().cloned() else {
            return;
        };
        let state = self.study.as_mut().unwrap();
        let anchor = pdf_anchor(state.current());
        let new_view = pane.pdf.as_ref() != Some(&pdf.downgrade());
        let reveal = std::mem::take(&mut state.reveal_pdf);
        let path = state.pdf_path().unwrap();
        if new_view {
            cx.subscribe_in(&pdf, window, |this, pdf, event, _, cx| {
                this.study_pdf_event(pdf, event, cx);
            })
            .detach();
            pane.pdf = Some(pdf.downgrade());
        }
        if new_view || reveal || pane.anchor.as_ref() != Some(&anchor) {
            let (page, quote) = &anchor;
            let saved = state.saved_pdf_position(path);
            let jump = reveal || (new_view && state.should_follow_pdf(path));
            let color = cx.theme().primary.opacity(0.25);
            pdf.update(cx, |pdf, cx| {
                if jump || new_view {
                    let fallback = ReadingPosition {
                        page: *page,
                        x: 0.,
                        y: 0.,
                        zoom: None,
                        fit_page: false,
                    };
                    let position = if jump {
                        ReadingPosition {
                            zoom: saved.and_then(|position| position.zoom),
                            fit_page: saved.is_some_and(|position| position.fit_page),
                            ..fallback
                        }
                    } else {
                        saved.unwrap_or(fallback)
                    };
                    pdf.restore_reading_position(position, cx);
                }
                pdf.set_reference_highlight(
                    quote.as_ref().map(|quote| Highlight {
                        id: 0,
                        page: *page,
                        quote: quote.clone(),
                        occurrence: 0,
                        color,
                        region: None,
                    }),
                    jump,
                    cx,
                );
            });
            pane.anchor = Some(anchor);
        }
    }

    fn load_study_pdf(&mut self, source: PdfSource, window: &mut Window, cx: &mut Context<Self>) {
        let request = Rc::new(());
        let token = request.clone();
        let mut pane = PdfPane {
            source: source.clone(),
            request,
            task: None,
            view: None,
            pdf: None,
            anchor: None,
            unavailable: false,
        };
        match source {
            PdfSource::Remote(address, locator, locale) => {
                pane.task = Some(cx.spawn_in(window, async move |view, cx| {
                    let result = DocumentFile::resolve(address, locator).await;
                    let _ = view.update_in(cx, |this, window, cx| {
                        let desired = this.study_pdf_source();
                        let Some(pane) = this.study_pdf.as_mut().filter(|pane| {
                            Rc::ptr_eq(&pane.request, &token) && desired.as_ref() == Some(&pane.source)
                        }) else {
                            return;
                        };
                        pane.task = None;
                        match result {
                            Ok(file) => {
                                let page = pdf_anchor(this.study.as_ref().unwrap().current()).0 + 1;
                                let view = Self::read_only_file(
                                    address,
                                    file,
                                    locale,
                                    Some(format!("page={page}")),
                                    window,
                                    cx,
                                );
                                cx.observe_in(&view, window, |_, _, _, cx| cx.notify()).detach();
                                pane.view = Some(view);
                            }
                            Err(_) => pane.unavailable = true,
                        }
                        cx.notify();
                    });
                }));
            }
            #[cfg(all(target_os = "linux", feature = "headless-shot"))]
            PdfSource::Fixture(path) => {
                // The corpus runner supplies a synthetic sibling and exercises
                // the same PDF view, annotation binding and study interactions.
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        let locale = self.locale();
                        pane.view = Some(cx.new(|cx| {
                            let mut view = Viewer::remote(
                                "127.0.0.1:1".parse().unwrap(),
                                DocumentFile {
                                    id: path.to_string_lossy().into_owned(),
                                    locator: DocumentLocator {
                                        toryo_id: "study-shot".into(),
                                        root_id: "fixture".into(),
                                        relative_path: path.to_string_lossy().into_owned(),
                                    },
                                },
                                locale,
                                px(0.),
                            );
                            view.read_only = true;
                            view.receive_content(
                                Ok(crate::document_content::Content::Pdf {
                                    revision: format!("{:x}", Sha256::digest(&bytes)),
                                    bytes,
                                    pdf_revision: None,
                                }),
                                window,
                                cx,
                            );
                            view
                        }));
                    }
                    Err(_) => pane.unavailable = true,
                }
            }
        }
        self.study_pdf = Some(pane);
    }

    fn study_pdf_event(&mut self, pdf: &Entity<PdfView>, event: &PdfEvent, cx: &mut Context<Self>) {
        let Some(pane) = &self.study_pdf else { return };
        if pane.view.as_ref().and_then(|view| view.read(cx).remote_pdf()) != Some(pdf)
            || self.study_pdf_source().as_ref() != Some(&pane.source)
        {
            return;
        }
        let state = self.study.as_mut().unwrap();
        let path = state.pdf_path().unwrap().to_owned();
        match *event {
            PdfEvent::ReadingPositionChanged if !state.reveal_pdf => {
                if let Some(position) = pdf.read(cx).reading_position() {
                    if state.saved_pdf_position(&path) != Some(position) {
                        state.progress.pdf =
                            Some(SavedPdf::new(path, state.progress.section.clone(), position));
                        state.persist();
                    }
                }
            }
            PdfEvent::PageClicked {
                page,
                secondary: false,
                click_count: 1,
                ..
            } if !state.reveal_pdf => {
                state.select_from_pdf(&path, page);
                if let Some(saved) = state.progress.pdf.as_mut().filter(|saved| saved.path == path) {
                    saved.section.clone_from(&state.progress.section);
                }
                state.persist();
                cx.notify();
            }
            PdfEvent::LoadFailed | PdfEvent::LockChanged => cx.notify(),
            _ => {}
        }
    }

    fn change_study(&mut self, cx: &mut Context<Self>, action: impl FnOnce(&mut State)) {
        if let Some(state) = &mut self.study {
            action(state);
            state.persist();
            cx.notify();
        }
    }

    fn toggle_study_memo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &mut self.study else { return };
        if state.memo.take().is_none() {
            let value = state
                .progress
                .memos
                .get(&state.current().id)
                .cloned()
                .unwrap_or_default();
            let input = cx.new(|cx| {
                let mut input = TextareaState::new(window, cx);
                input.set_value(value, window, cx);
                input
            });
            cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && this.study.as_ref().and_then(|s| s.memo.as_ref()) == Some(&input)
                {
                    let text = input.read(cx).value().to_string();
                    this.change_study(cx, |s| {
                        s.progress.memos.insert(s.progress.section.clone(), text);
                    });
                }
            })
            .detach();
            input.focus_handle(cx).focus(window, cx);
            state.memo = Some(input);
        }
        cx.notify();
    }

    pub(super) fn study_reader(&self, state: &State, wide: bool, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let locale = self.locale();
        let section = state.current();
        let source = &section.source;
        let split = [50, 60, 40][state.progress.split];
        let tools = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(
                touch_button("study-contents")
                    .label(locale.text("editor-reader-contents"))
                    .outline()
                    .selected(state.contents)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = &mut this.study {
                            s.contents = !s.contents;
                            cx.notify();
                        }
                    })),
            )
            .child(
                touch_button("study-sync")
                    .label(locale.text("editor-study-sync"))
                    .outline()
                    .selected(!state.progress.independent)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change_study(cx, |s| {
                            s.progress.independent = !s.progress.independent;
                            if !s.progress.independent {
                                s.align(false);
                                s.reveal_pdf = s.pdf_path().is_some();
                            }
                        })
                    })),
            )
            .child(
                touch_button("study-swap")
                    .label("⇄")
                    .ghost()
                    .tooltip(locale.text("editor-swap-sides"))
                    .accessibility_label(locale.text("editor-swap-sides"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change_study(cx, |s| s.progress.swapped = !s.progress.swapped);
                    })),
            )
            .child(
                touch_button("study-split")
                    .label(format!("{split}/{}", 100 - split))
                    .ghost()
                    .tooltip(locale.text("editor-study-split"))
                    .accessibility_label(locale.text("editor-study-split"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change_study(cx, |s| s.progress.split = (s.progress.split + 1) % 3);
                    })),
            )
            .child(
                touch_button("study-terms")
                    .label(locale.text("editor-study-terms"))
                    .ghost()
                    .selected(!state.progress.hide_terms)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change_study(cx, |s| {
                            s.progress.hide_terms = !s.progress.hide_terms;
                            s.definition = None;
                            s.load_paragraphs();
                        });
                    })),
            )
            .child(
                touch_button("study-size")
                    .label(["A", "A+", "A++"][state.size])
                    .ghost()
                    .tooltip(locale.text("editor-reader-text-size"))
                    .accessibility_label(locale.text("editor-reader-text-size"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = &mut this.study {
                            s.size = (s.size + 1) % 3;
                            s.align(true);
                            cx.notify();
                        }
                    })),
            )
            .child(
                touch_button("study-edit-export")
                    .label(locale.text("editor-study-export"))
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.export_study(window, cx))),
            )
            .child(
                touch_button("study-memo")
                    .label(locale.text("editor-study-memo"))
                    .outline()
                    .selected(state.memo.is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_study_memo(window, cx))),
            );
        let location = match (&section.figure, source.page) {
            (Some(figure), Some(page)) => format!("{figure} · p. {page}"),
            (None, Some(page)) => format!("p. {page}"),
            (Some(figure), None) => figure.clone(),
            _ => source.location.clone(),
        };
        let info = div()
            .id("study-info")
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(format!("{} · {}", section.chapter, section.title)),
            )
            .child(
                div()
                    .min_w_0()
                    .max_w(relative(0.35))
                    .truncate()
                    .text_sm()
                    .child(location),
            )
            .child(
                touch_button("study-details")
                    .label(locale.text("editor-study-source-details"))
                    .ghost()
                    .selected(state.details)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = &mut this.study {
                            s.details = !s.details;
                            cx.notify();
                        }
                    })),
            );
        let mut browser = source
            .url
            .as_deref()
            .and_then(|url| url::Url::parse(url).ok())
            .map(|url| {
                // The parser requires HTTP(S), a host and no credentials.
                touch_button("study-url")
                    .label(locale.text("editor-study-browser"))
                    .tooltip(url.as_str().to_owned())
                    .ghost()
                    .on_click(move |_, _, cx| cx.open_url(url.as_str()))
            });

        let mut reader = div()
            .id("study-reader")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(tools)
                    .child(info)
                    .when(state.details, |header| {
                        header.child(
                            div()
                                .id("study-source-details")
                                .max_h(px(140.))
                                .overflow_y_scroll()
                                .text_sm()
                                .child(div().font_semibold().child(state.study.title.clone()))
                                .child(div().child(format!("{} · {}", source.title, source.location)))
                                .child(div().text_color(theme.muted_foreground).child(format!(
                                    "{} · {}",
                                    locale.text("editor-study-rights"),
                                    source.rights
                                ))),
                        )
                    }),
            )
            .when_some(state.error, |root, error| {
                root.child(div().px_3().child(locale.text(error)))
            });
        if state.contents {
            reader = reader.child(
                div()
                    .id("study-chapters")
                    .max_h(px(200.))
                    .overflow_y_scroll()
                    .bg(theme.muted)
                    .p_2()
                    .children(state.study.sections.iter().enumerate().map(|(i, section)| {
                        div().child(
                            touch_button(format!("study-section-{i}"))
                                .ghost()
                                .label(format!("{}   {}", section.chapter, section.title))
                                .selected(i == state.section)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.change_study(cx, |s| {
                                        s.select(i);
                                        s.reveal_pdf = !s.progress.independent && s.pdf_path().is_some();
                                    });
                                })),
                        )
                    }))
                    .when(!state.study.related.is_empty(), |panel| {
                        panel.child(
                            div()
                                .font_semibold()
                                .p_2()
                                .child(locale.text("editor-study-related")),
                        )
                    })
                    .children(state.study.related.iter().enumerate().map(|(i, link)| {
                        let path = link.path.clone();
                        div().child(
                            touch_button(("study-related", i))
                                .label(link.title.clone())
                                .ghost()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_reader_target(&path, 0, window, cx)
                                })),
                        )
                    })),
            );
        }
        if let Some(index) = state.definition {
            let term = &state.study.terms[index];
            reader = reader.child(
                div()
                    .flex()
                    .items_center()
                    .bg(theme.muted)
                    .px_3()
                    .child(
                        div()
                            .id("study-definition")
                            .flex_1()
                            .min_w_0()
                            .max_h(px(108.))
                            .overflow_y_scroll()
                            .child(div().font_semibold().child(term.term.clone()))
                            .child(term.definition.clone()),
                    )
                    .child(
                        touch_button("study-dismiss")
                            .label("×")
                            .ghost()
                            .accessibility_label(locale.text("editor-reader-hide"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(s) = &mut this.study {
                                    s.definition = None;
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        if let Some(input) = &state.memo {
            reader = reader.child(
                div().h(px(104.)).flex_none().p_2().child(
                    Textarea::new(input)
                        .h_full()
                        .aria_label(locale.text("editor-study-memo")),
                ),
            );
        }
        let mut panes = div()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(!wide, |panes| panes.flex_col());
        let mut sides = [Side::Original, Side::Commentary];
        if state.progress.swapped {
            sides.reverse();
        }
        for (side, weight) in sides.into_iter().zip([split, 100 - split]) {
            let browser = if side == Side::Original {
                browser.take()
            } else {
                None
            };
            panes = panes.child(
                self.study_pane(state, side, browser, cx)
                    .flex_1()
                    .flex_grow(weight as f32),
            );
        }
        reader.child(panes)
    }

    fn study_pane(
        &self,
        state: &State,
        side: Side,
        browser: Option<gpui_kit::component::button::Button>,
        cx: &Context<Self>,
    ) -> Div {
        let locale = self.locale();
        let theme = cx.theme();
        let header = div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .min_h(px(44.))
            .px_2();
        let (id, pane, selected, header) = match side {
            Side::Original => (
                "study-original",
                &state.original,
                state.progress.original,
                header
                    .child(div().px_2().font_semibold().child(locale.text("editor-original")))
                    .when(state.current().source.pdf.is_some(), |header| {
                        header.children([(false, "editor-study-text"), (true, "editor-study-pdf")].map(
                            |(pdf, label)| {
                                touch_button(label)
                                    .label(locale.text(label))
                                    .ghost()
                                    .selected(state.progress.show_pdf == pdf)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.change_study(cx, |s| {
                                            s.progress.show_pdf = pdf;
                                            if !pdf {
                                                s.reveal_pdf = false;
                                                s.align(true);
                                            }
                                        });
                                    }))
                            },
                        ))
                    })
                    .children(browser),
            ),
            Side::Commentary => {
                let tabs = [
                    (Tab::Lecture, "editor-study-lecture"),
                    (Tab::Translation, "editor-study-translation"),
                    (Tab::Notes, "editor-study-notes"),
                ];
                (
                    "study-commentary",
                    &state.commentary,
                    state.progress.commentary,
                    header
                        .children(
                            tabs.into_iter()
                                .filter(|(tab, _)| tab.text(state.current()).is_some())
                                .map(|(tab, label)| {
                                    touch_button(label)
                                        .label(locale.text(label))
                                        .ghost()
                                        .selected(state.progress.tab == tab)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.change_study(cx, |s| s.switch_tab(tab))
                                        }))
                                }),
                        )
                        .when(state.current().source.pdf.is_some(), |header| {
                            header.child(
                                touch_button("study-follow")
                                    .label(locale.text("editor-study-follow"))
                                    .ghost()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.change_study(cx, |s| {
                                            s.progress.show_pdf = true;
                                            s.reveal_pdf = true;
                                        })
                                    })),
                            )
                        }),
                )
            }
        };
        let mut panel = div()
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .border_1()
            .border_color(theme.border)
            .child(header);
        if side == Side::Original && state.pdf_path().is_some() {
            if let Some(pdf) = &self.study_pdf {
                if let Some(view) = &pdf.view {
                    let loaded = view.read(cx);
                    if loaded
                        .remote_pdf()
                        .is_some_and(|pdf| pdf.read(cx).load_error().is_none())
                        || (loaded.remote_pdf().is_none() && !loaded.remote_read_failed())
                    {
                        return panel.child(div().flex_1().min_h_0().overflow_hidden().child(view.clone()));
                    }
                } else if !pdf.unavailable {
                    return panel.child(div().p_2().child(locale.text("fuzukue-client-folder-loading")));
                }
            }
            panel = panel.child(
                div()
                    .id("study-pdf-unavailable")
                    .p_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(locale.text("editor-study-pdf-unavailable")),
            );
        }
        let body = div()
            .id(id)
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(&pane.scroll)
            .on_scroll(cx.listener(move |this, _, window, cx| {
                let Some(state) = &this.study else { return };
                let section = state.progress.section.clone();
                let tab = state.progress.tab;
                let view = cx.weak_entity();
                window.defer(cx, move |_, cx| {
                    let _ = view.update(cx, |this, _| {
                        if let Some(s) = &mut this.study {
                            if s.progress.section == section
                                && (side == Side::Original || s.progress.tab == tab)
                            {
                                s.record_scroll(side);
                            }
                        }
                    });
                });
            }))
            .p_2()
            .text_size(px([16., 19., 22.][state.size]))
            .line_height(relative(1.6))
            .when(pane.paragraphs.is_empty(), |body| {
                body.child(
                    div()
                        .p_2()
                        .text_color(theme.muted_foreground)
                        .child(locale.text("editor-study-no-original")),
                )
            })
            .children(pane.paragraphs.iter().enumerate().map(|(index, paragraph)| {
                div()
                    .id(format!("{id}-{index}"))
                    .px_3()
                    .py_2()
                    .mb_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|style| style.bg(theme.muted))
                    .when(index == selected, |row| {
                        row.bg(theme.primary.opacity(0.09))
                            .border_l_2()
                            .border_color(theme.primary)
                    })
                    .child(self.study_text(paragraph, format!("{id}-text-{index}"), cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.change_study(cx, |s| {
                            s.navigate(side, index);
                            if side == Side::Commentary && !s.progress.independent && s.pdf_path().is_some() {
                                s.reveal_pdf = true;
                            }
                        })
                    }))
            }));
        panel.child(body)
    }

    fn study_text(&self, paragraph: &Paragraph, id: String, cx: &Context<Self>) -> gpui_kit::AnyElement {
        if paragraph.marks.is_empty() {
            return paragraph.text.clone().into_any_element();
        }
        let muted = cx.theme().muted_foreground;
        let text = StyledText::new(paragraph.text.clone()).with_highlights(paragraph.marks.iter().map(
            |(range, _)| {
                (
                    range.end - '⁎'.len_utf8()..range.end,
                    HighlightStyle {
                        color: Some(muted),
                        ..Default::default()
                    },
                )
            },
        ));
        let marks = paragraph.marks.clone();
        let viewer = cx.weak_entity();
        let tooltip_viewer = viewer.clone();
        let tooltip_marks = marks.clone();
        InteractiveText::new(id, text)
            .tooltip(move |offset, window, cx| {
                let (_, index) = tooltip_marks.iter().find(|(range, _)| range.contains(&offset))?;
                let view = tooltip_viewer.upgrade()?;
                let term = view.read(cx).study.as_ref()?.study.terms.get(*index)?;
                Some(
                    Tooltip::new(term.definition.clone())
                        .max_w(px(320.))
                        .build(window, cx),
                )
            })
            .on_click(
                marks.iter().map(|(range, _)| range.clone()).collect(),
                move |hit, _, cx| {
                    let _ = viewer.update(cx, |this, cx| {
                        if let Some(state) = &mut this.study {
                            state.definition = Some(marks[hit].1);
                            cx.notify();
                        }
                    });
                },
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document_content::{Content, DocumentFile};
    use fuzukue_server_protocol::{DocumentLocator, DocumentSnapshot};

    const FIXTURE: &str = include_str!("../../../../../tests/fixtures/study-reader/garden.study.md");
    const PDF_FIXTURE: &str = include_str!("../../../../../tests/fixtures/study-reader/garden-pdf.study.md");

    #[test]
    fn study_reader_pdf_resolves_only_a_relative_file_in_the_current_root() {
        let parent = DocumentLocator {
            toryo_id: "host".into(),
            root_id: "project".into(),
            relative_path: "reading/course.study.md".into(),
        };
        let pdf = pdf_locator(&parent, "figures/source.PDF").unwrap();
        assert_eq!(pdf.relative_path, "reading/figures/source.PDF");
        assert_eq!(pdf.toryo_id, parent.toryo_id);
        assert_eq!(pdf.root_id, parent.root_id);
        for path in [
            "../outside.pdf",
            "/other.pdf",
            "a/../other.pdf",
            "C:/other.pdf",
            "a\\other.pdf",
            "a/.. /other.pdf",
            "other.pdf#page=1",
            "other\0.pdf",
            "other.md",
        ] {
            assert!(pdf_locator(&parent, path).is_none(), "{path:?}");
        }
    }

    #[test]
    fn study_reader_pdf_sync_maps_pages_within_the_same_pdf() {
        let mut study = study_reader::parse(PDF_FIXTURE).unwrap();
        study.sections.swap(0, 2);
        let mut state = State::new(study, None);
        assert_eq!(state.current().id, "evening");
        state.select_from_pdf("source.pdf", 0);
        assert_eq!(state.current().id, "dawn");
        assert_eq!(
            pdf_anchor(state.current()),
            (0, Some("Mist covered the roof garden.".into()))
        );
        state.select_from_pdf("source.pdf", 1);
        assert_eq!(state.current().id, "noon");
        assert_eq!(pdf_anchor(state.current()).0, 1);
        assert!(!state.reveal_pdf, "A page click must not jump the PDF again");
        state.select_from_pdf("source.pdf", 4);
        assert_eq!(state.current().id, "noon");
        state.progress.independent = true;
        state.select_from_pdf("source.pdf", 0);
        assert_eq!(state.current().id, "noon");
    }

    #[test]
    fn study_reader_pdf_restore_keeps_layout_and_file_scoped_position() {
        let dir = tempfile::tempdir().unwrap();
        let path = settings_path(dir.path(), "host", "garden-pdf");
        let open = || State::new(study_reader::parse(PDF_FIXTURE).unwrap(), Some(path.clone()));
        let mut state = open();
        state.select(1);
        state.progress.show_pdf = true;
        state.progress.swapped = true;
        state.progress.split = 2;
        state.progress.hide_terms = true;
        let position = ReadingPosition {
            page: 1,
            x: 0.25,
            y: 0.5,
            zoom: Some(1.5),
            fit_page: false,
        };
        state.progress.pdf = Some(SavedPdf::new("source.pdf".into(), "noon".into(), position));
        state.persist();

        let mut restored = open();
        assert_eq!(restored.current().id, "noon");
        assert_eq!(restored.pdf_path(), Some("source.pdf"));
        assert_eq!(restored.saved_pdf_position("source.pdf"), Some(position));
        assert!(!restored.should_follow_pdf("source.pdf"));
        assert!(restored.progress.swapped);
        assert_eq!(restored.progress.split, 2);
        assert!(restored.progress.hide_terms);
        restored.select(0);
        assert!(restored.should_follow_pdf("source.pdf"));
        assert_eq!(
            &*restored.original.paragraphs[0].text,
            "Mist covered the roof garden. When did the mist lift?"
        );
        assert!(restored.original.paragraphs[0].marks.is_empty());
        restored.select(2);
        assert_eq!(restored.pdf_path(), Some("missing.pdf"));
        assert_eq!(restored.saved_pdf_position("missing.pdf"), None);
    }

    #[test]
    fn study_reader_pdf_follows_through_the_native_view() {
        with_study_app(|cx| {
            let address = "127.0.0.1:1".parse().unwrap();
            let locale = Locale::JAPANESE;
            let file = DocumentFile {
                id: "study-native-test".into(),
                locator: DocumentLocator {
                    toryo_id: "fixture".into(),
                    root_id: "root".into(),
                    relative_path: "garden-pdf.study.md".into(),
                },
            };
            let (handle, viewer) = gpui_kit::open_window(
                gpui_kit::WindowOptions {
                    show: false,
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(|_| Viewer::remote(address, file, locale, px(0.))),
            )
            .unwrap();
            cx.update_window(handle.into(), |_, window, cx| {
                viewer.update(cx, |viewer, cx| {
                    let mut state = State::new(study_reader::parse(PDF_FIXTURE).unwrap(), None);
                    state.progress.show_pdf = true;
                    state.select(1);
                    viewer.study = Some(state);

                    // Inject the bytes at the existing document watch boundary.
                    let source = viewer.study_pdf_source().unwrap();
                    let locator =
                        pdf_locator(&viewer.remote.as_ref().unwrap().file.locator, "source.pdf").unwrap();
                    let child = cx.new(|_| {
                        Viewer::remote(
                            address,
                            DocumentFile {
                                id: "pdf-native-test".into(),
                                locator,
                            },
                            locale,
                            px(0.),
                        )
                    });
                    child.update(cx, |child, cx| {
                        let bytes = fuzukue_reading::deck_export::pdf(include_str!(
                            "../../../../../tests/fixtures/study-reader/pages.slides.json"
                        )).unwrap();
                        child.receive_content(
                            Ok(Content::Pdf {
                                revision: format!("{:x}", Sha256::digest(&bytes)),
                                bytes,
                                pdf_revision: None,
                            }),
                            window,
                            cx,
                        );
                    });
                    let pdf = child.read(cx).remote_pdf().unwrap().clone();
                    viewer.study_pdf = Some(PdfPane {
                        source,
                        request: Rc::new(()),
                        task: None,
                        view: Some(child),
                        pdf: None,
                        anchor: None,
                        unavailable: false,
                    });
                    viewer.sync_study_pdf(window, cx);
                    assert_eq!(pdf.read(cx).reading_position().unwrap().page, 1);
                    assert_eq!(
                        viewer.study_pdf.as_ref().unwrap().anchor,
                        Some((1, Some("The roof tiles had dried.".into())))
                    );

                    let click = |secondary| PdfEvent::PageClicked {
                        page: 0,
                        x: 0.5,
                        y: 0.5,
                        position: Default::default(),
                        secondary,
                        click_count: 1,
                    };
                    viewer.study_pdf_event(&pdf, &click(true), cx);
                    assert_eq!(viewer.study.as_ref().unwrap().current().id, "noon");
                    viewer.study_pdf_event(&pdf, &click(false), cx);
                    viewer.sync_study_pdf(window, cx);
                    assert_eq!(viewer.study.as_ref().unwrap().current().id, "dawn");
                    assert_eq!(pdf.read(cx).reading_position().unwrap().page, 1);

                    // A late event from the outgoing view must be ignored.
                    viewer.study.as_mut().unwrap().select(2);
                    viewer.study_pdf_event(&pdf, &click(false), cx);
                    assert_eq!(viewer.study.as_ref().unwrap().current().id, "evening");
                    viewer.release_study_pdf(window, cx);
                })
            })
            .unwrap();
        });
    }

    #[test]
    fn study_reader_only_projects_matching_open_source() {
        let mut viewer = Viewer::from_source("unavailable.study.md".into(), px(0.), FIXTURE.into());
        assert!(viewer.study.is_some());
        assert!(!viewer.reading_only());
        assert_eq!(viewer.document.source, FIXTURE);
        viewer.update_document("ordinary markdown".into());
        assert!(viewer.study.is_none());
        viewer.update_document(FIXTURE.replace("https://example.org/", "file:///example"));
        assert!(viewer.study.is_none());
        viewer.update_document(FIXTURE.into());
        assert!(viewer.study.is_some());
        assert!(Viewer::from_source("ordinary.md".into(), px(0.), FIXTURE.into())
            .study
            .is_none());
    }

    #[test]
    fn study_reader_marks_repeated_terms_and_aliases_at_utf8_boundaries() {
        let terms = [Term {
            term: "霧".into(),
            definition: "mist".into(),
            aliases: vec!["霧雨".into(), "mist".into()],
        }];
        let paragraphs = Glossary::new(&terms).paragraphs("朝の霧雨と霧 mist mist\r\n\r\n霧", true);
        assert_eq!(paragraphs.len(), 2);
        let first = &paragraphs[0];
        assert_eq!(&*first.text, "朝の霧雨⁎と霧⁎ mist⁎ mist⁎");
        assert_eq!(
            first
                .marks
                .iter()
                .map(|(r, _)| &first.text[r.clone()])
                .collect::<Vec<_>>(),
            ["霧雨⁎", "霧⁎", "mist⁎", "mist⁎"]
        );
        assert_eq!(paragraphs[1].marks.len(), 1);
        assert!(Glossary::new(&[]).paragraphs("text", true)[0].marks.is_empty());
    }

    #[test]
    fn study_reader_sync_and_tab_availability() {
        let mut state = State::new(study_reader::parse(FIXTURE).unwrap(), None);
        state.navigate(Side::Original, 1);
        assert_eq!(state.progress.commentary, 1);
        state.switch_tab(Tab::Notes);
        assert_eq!((state.progress.original, state.progress.commentary), (1, 0));
        state.switch_tab(Tab::Translation);
        assert_eq!(state.progress.commentary, 1);
        state.navigate(Side::Commentary, 0);
        assert_eq!(state.progress.original, 0);
        state.progress.independent = true;
        state.navigate(Side::Commentary, 1);
        assert_eq!(state.progress.original, 0);
        state.progress.independent = false;
        state.align(false);
        assert_eq!(state.progress.original, 1);
        state.select(1);
        state.switch_tab(Tab::Translation);
        assert_eq!(state.progress.tab, Tab::Lecture);
        assert_eq!(state.progress.commentary, 0);
        assert!(Tab::Notes.text(state.current()).is_none());
    }

    #[test]
    fn study_reader_preferences_follow_section_ids_and_isolate_documents() {
        let dir = tempfile::tempdir().unwrap();
        let open = |id, study| State::new(study, Some(settings_path(dir.path(), "host", id)));
        let mut state = open("a", study_reader::parse(FIXTURE).unwrap());
        state.switch_tab(Tab::Translation);
        state.navigate(Side::Commentary, 1);
        state.progress.memos.insert("dawn".into(), "sample".into());
        state.persist();
        let mut changed = study_reader::parse(FIXTURE).unwrap();
        changed.sections.reverse();
        let restored = open("a", changed);
        assert_eq!(restored.section, 1);
        assert_eq!(restored.progress.original, 1);
        assert_eq!(restored.progress.tab, Tab::Translation);
        assert_eq!(restored.progress.memos["dawn"], "sample");
        assert!(open("b", study_reader::parse(FIXTURE).unwrap())
            .progress
            .memos
            .is_empty());
    }

    #[test]
    fn study_reader_renders_both_panes_after_remote_content_arrives() {
        with_study_app(|cx| {
            for width in [1440., 420.] {
                let file = DocumentFile {
                    id: "fictional-study-test".into(),
                    locator: DocumentLocator {
                        toryo_id: "fixture".into(),
                        root_id: "root".into(),
                        relative_path: "garden.study.md".into(),
                    },
                };
                let (handle, view) = gpui_kit::open_window(
                    gpui_kit::WindowOptions {
                        window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds::new(
                            Default::default(),
                            gpui_kit::size(px(width), px(900.)),
                        ))),
                        show: false,
                        ..Default::default()
                    },
                    cx,
                    |_, cx| {
                        cx.new(|_| {
                            Viewer::remote(
                                "127.0.0.1:1".parse().unwrap(),
                                file,
                                fuzukue_i18n::Locale::JAPANESE,
                                px(0.),
                            )
                        })
                    },
                )
                .unwrap();
                cx.update_window(handle.into(), |_, window, cx| {
                    window.draw(cx).clear(cx);
                    view.update(cx, |viewer, cx| {
                        assert!(viewer.study.is_none());
                        viewer.receive_content(
                            Ok(Content::Text(DocumentSnapshot::new(FIXTURE.into()))),
                            window,
                            cx,
                        );
                    });
                    window.draw(cx).clear(cx);
                    let state = view.read(cx).study.as_ref().unwrap();
                    assert!(
                        state.panes_ready(width > 860.),
                        "{width}: {:?} {:?}",
                        state.original.scroll.bounds(),
                        state.commentary.scroll.bounds()
                    );
                    for pane in [&state.original, &state.commentary] {
                        assert!(pane.scroll.bounds().size.width > px(0.));
                        assert!(pane.scroll.bounds_for_item(1).is_some());
                    }
                })
                .unwrap();
            }
        });
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn study_bridge_native_export_dialog_and_private_memo() {
        let app = gpui_kit::TestAppContext::single();
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("lesson.html");
        let (handle, view) = app.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::open_window(Default::default(), cx, |_, cx| {
                cx.new(|_| {
                    let mut view = Viewer::from_source(
                        "C:/other-host/garden.study.md".into(), px(0.), PDF_FIXTURE.into(),
                    );
                    view.study.as_mut().unwrap().progress.memos
                        .insert("dawn".into(), "private-memo-sentinel".into());
                    view
                })
            }).unwrap()
        });
        let export = || app.update(|cx| {
            handle.update(cx, |_, window, cx| {
                window.draw(cx).clear(cx);
                view.update(cx, |viewer, cx| {
                    assert!(viewer.study.as_ref().unwrap().panes_ready(viewer.reader_wide(window)));
                    viewer.export_study(window, cx);
                    viewer.locale()
                })
            }).unwrap()
        });
        let locale = export();
        app.simulate_prompt_answer(locale.text("fuzukue-client-cancel"));
        app.run_until_parked();
        assert!(!app.did_prompt_for_new_path());
        export();
        app.simulate_prompt_answer(locale.text("editor-study-save-html"));
        app.run_until_parked();
        app.simulate_new_path_selection(|initial| {
            assert!(!initial.to_string_lossy().contains("other-host"));
            Some(destination.clone())
        });
        app.run_until_parked();
        let html = std::fs::read_to_string(destination).unwrap();
        assert!(html.contains("source.pdf"));
        assert!(!html.contains("private-memo-sentinel") && !html.contains("other-host"));
        assert_eq!(app.pending_prompt().unwrap().0, locale.text("editor-study-saved"));
        app.simulate_prompt_answer(locale.text("editor-study-done"));
        app.run_until_parked();
        app.update(|cx| {
            let viewer = view.read(cx);
            assert_eq!(viewer.document.source, PDF_FIXTURE);
            assert_eq!(viewer.study.as_ref().unwrap().progress.memos["dawn"], "private-memo-sentinel");
        });
    }

    fn with_study_app(check: impl FnOnce(&mut gpui_kit::App) + 'static) {
        let check = move |cx: &mut gpui_kit::App| {
            gpui_kit::init(cx);
            check(cx);
        };
        // AppKit's platform must be created on the main thread. The GPUI
        // test platform supports layout in a Rust test worker.
        #[cfg(target_os = "macos")]
        gpui_kit::TestAppContext::single().update(check);
        #[cfg(not(target_os = "macos"))]
        crate::test_app::headless()
            .with_assets(gpui_kit::assets::Assets)
            .run(move |cx| {
                check(cx);
                cx.spawn(async move |cx| {
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
    }
}
