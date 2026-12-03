use std::{collections::{HashMap, HashSet, VecDeque}, sync::Arc};

use fuzukue_proto::{
    ClientMsg, MAX_SOURCE_CARD_QUOTE_BYTES, MathMacro, SOURCE_CARD_COMMENTS_PROTOCOL,
    SOURCE_CARD_SPAN_COMMENTS_PROTOCOL, SOURCE_CARDS_PREVIEW_PROTOCOL, SOURCE_CARDS_PROTOCOL,
    SourceCardAnchor, SourceCardAnchorLocation, SourceCardAnchorPart, SourceCardAnchorStatus,
    SourceCardBody, SourceCardDiagnosticKind, SourceCardDraft, SourceCardDraftIssue, SourceCardDraftOp,
    SourceCardIndex, SourceCardKind, SourceCardResources, SourceCardStatus, SourceCardsChange,
    SourceCardsIssue, SourceCardsIssueKind, SourceCardsList, SourceCardsPage, SourceCardsPreviewRequest, SourceCardsRows,
    SourceCardsSummary, SourceRange,
};
use fuzukue_view::{MathMacros, TexMarkdown};
use gpui_kit::{
    App, AnyElement, Context, Entity, IntoElement, ListAlignment, ListOffset, ListState, MouseButton,
    Pixels, Point, ScrollHandle, Window, div, list, prelude::*, px,
};
use gpui_kit::base::{Disableable as _, ElementExt as _, ScrollBounce, Selectable as _, TextSelection};
use gpui_kit::base::text::TextViewState;
use gpui_kit::component::text::TextView;
use gpui_kit::Focusable as _;
use gpui_kit::component::{ActiveTheme, Sizable as _, h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{scroll::ScrollableElement as _, tooltip::Tooltip};

use crate::{Workbench, composing, scroll_list_by_key};

pub(super) const MANUSCRIPT_CACHE_LIMIT: usize = 6;
const BODY_PAGE: usize = 16;
const BODY_CACHE_RADIUS: usize = 64;
const CARD_HEIGHT_ESTIMATE: f32 = 124.;
const MANUSCRIPT_WIDTH: f32 = 740.;

mod disk_cache;
mod view_sync;
use view_sync::ViewSync;

#[derive(Default)]
pub(super) struct SourceCards {
    book: Option<Book>,
    cached: VecDeque<Book>,
    drafts: HashMap<String, DraftEditor>,
    origin: Option<String>,
    early_preview: Option<String>,
    disk_save: Option<gpui_kit::Task<()>>,
}

struct Book {
    root: String,
    thread: String,
    used: std::time::Instant,
    list: ListState,
    open: Option<u64>,
    loads: HashMap<u64, (SourceCardsList, usize)>,
    summary: Option<SourceCardsSummary>,
    definitions: Arc<[MathMacro]>,
    macros: MathMacros,
    resources: Arc<SourceCardResources>,
    citation_labels: HashMap<String, String>,
    title: Option<Entity<TextViewState>>,
    rows: Vec<Arc<SourceCardIndex>>,
    incoming_index: Vec<Arc<SourceCardIndex>>,
    streaming_index: bool,
    preview_offset: Option<usize>,
    disk_preview: Option<DiskPreview>,
    revalidated_bodies: Vec<Arc<SourceCardBody>>,
    saved_preview: Option<(u64, usize, usize)>,
    bodies: HashMap<String, Body>,
    failed_bodies: HashSet<String>,
    stale_bodies: HashSet<String>,
    chunk: Option<SourceCardBody>,
    changes: Vec<SourceCardsChange>,
    ready: bool,
    issue: Option<SourceCardsIssue>,
    bookmark: Option<Bookmark>,
    view_sync: ViewSync,
    selecting: Option<(String, Point<Pixels>)>,
    selection: Option<(String, Selection)>,
    drafts: Vec<SourceCardDraft>,
    input: Entity<TextareaState>,
    editing: Option<DraftEdit>,
    draft_request: Option<(u64, bool, Option<u64>)>,
    draft_generation: Option<u64>,
    draft_refresh: bool,
    draft_issue: Option<SourceCardDraftIssue>,
    drafts_collapsed: bool,
    draft_scroll: gpui_kit::ScrollHandle,
    details: Option<Details>,
    reconnect: bool,
    reanchor: Option<SourceCardDraft>,
    failure_details: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiskPreview {
    Checking,
    Changed,
    Replacing,
    Verified,
}

struct Details {
    list: SourceCardsList,
    items: Vec<String>,
    next: Option<usize>,
    scroll: ScrollHandle,
}

struct Body {
    source: Arc<SourceCardBody>,
    numbers: Vec<(usize, String)>,
    display: TexMarkdown,
    view: Entity<TextViewState>,
    raw: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub(super) struct Bookmark {
    key: String,
    item: usize,
    offset: f32,
}

struct Selection {
    target: Option<SourceCardAnchor>,
    offset: Point<Pixels>,
}

struct DraftEditor {
    thread: String,
    editing: DraftEdit,
    input: Entity<TextareaState>,
    collapsed: bool,
    scroll: gpui_kit::ScrollHandle,
}

enum DraftEdit {
    Add(SourceCardAnchor),
    Edit(SourceCardDraft),
}

impl SourceCards {
    pub(super) fn remeasure_manuscripts(&self) {
        for book in self.book.iter().chain(&self.cached) {
            book.list.remeasure();
        }
    }

    pub(super) fn remember_origin(&mut self, thread: String) {
        self.origin = Some(thread);
    }

    pub(super) fn oldest(&self) -> Option<std::time::Instant> {
        self.cached.front().or(self.book.as_ref()).map(|book| book.used)
    }

    pub(super) fn evict_oldest(&mut self) {
        if let Some(book) = self.cached.pop_front().or_else(|| self.book.take()) {
            if let Some(editing) = book.editing {
                self.drafts.insert(book.root, DraftEditor {
                    thread: book.thread, editing, input: book.input,
                    collapsed: book.drafts_collapsed, scroll: book.draft_scroll,
                });
            }
        }
    }

    pub(super) fn len(&self) -> usize {
        self.cached.len() + usize::from(self.book.is_some())
    }

    fn workspace_book(&self, root: &str) -> Option<&Book> {
        self.book.iter().chain(&self.cached).find(|book| book.root == root)
    }

    pub(super) fn has_visible_preview(&self, root: &str) -> bool {
        self.workspace_book(root).is_some_and(|book| book.workspace_preview_rows().next().is_some())
    }

    pub(super) fn has_ready_book(&self, root: &str) -> bool {
        self.workspace_book(root).is_some_and(|book| book.ready && book.disk_preview.is_none())
    }

    pub(super) fn suspend(&mut self) {
        for book in self.book.iter_mut().chain(&mut self.cached) {
            book.reconnect = true;
            book.open = None;
            book.loads.clear();
            book.draft_request = None;
            book.draft_generation = None;
            if book.disk_preview.is_none() {
                book.selection = None;
            }
            book.selecting = None;
        }
    }

    fn restore_cached(&mut self, root: &str) -> (bool, Option<Book>) {
        match self.cached.iter().position(|book| book.root == root) {
            Some(index) => (true, std::mem::replace(&mut self.book, self.cached.remove(index))),
            None => (false, None),
        }
    }

    fn return_cached(&mut self, swapped: bool, previous: Option<Book>) {
        if swapped {
            let book = std::mem::replace(&mut self.book, previous).unwrap();
            let index = self.cached.iter().position(|other| other.used > book.used)
                .unwrap_or(self.cached.len());
            self.cached.insert(index, book);
        }
    }
}

impl Book {
    fn new(
        root: String, thread: String, bookmark: Option<Bookmark>, window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 4)
            .placeholder(tr!("workbench-write-a-comment")));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { secondary: true, shift: false } = event {
                this.save_source_card_draft(window, cx);
            }
        }).detach();
        let list = ListState::new(1, ListAlignment::Top, px(320.));
        let owner = cx.entity().downgrade();
        let scroll_root = root.clone();
        list.set_scroll_handler(move |_, window, cx| {
            let owner = owner.clone();
            let root = scroll_root.clone();
            window.defer(cx, move |_, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if let Some(book) = this.source_cards.book.as_mut().filter(|book| book.root == root) {
                        book.view_sync.edit_jump = None;
                    }
                    this.capture_material_positions(cx);
                });
            });
        });
        Self {
            root, thread, input, list,
            used: std::time::Instant::now(),
            open: None,
            loads: HashMap::new(),
            summary: None,
            definitions: Arc::default(),
            macros: MathMacros::default(),
            resources: Arc::default(),
            citation_labels: HashMap::new(),
            title: None,
            rows: Vec::new(),
            incoming_index: Vec::new(),
            streaming_index: false,
            preview_offset: None,
            disk_preview: None,
            revalidated_bodies: Vec::new(),
            saved_preview: None,
            bodies: HashMap::new(),
            failed_bodies: HashSet::new(),
            stale_bodies: HashSet::new(),
            chunk: None,
            changes: Vec::new(),
            ready: false,
            issue: None,
            bookmark,
            view_sync: ViewSync::default(),
            selecting: None,
            selection: None,
            drafts: Vec::new(),
            editing: None,
            draft_request: None,
            draft_generation: None,
            draft_refresh: false,
            draft_issue: None,
            drafts_collapsed: false,
            draft_scroll: gpui_kit::ScrollHandle::new(),
            details: None,
            reconnect: false,
            reanchor: None,
            failure_details: false,
        }
    }

    fn remeasure_tail(&self) {
        let end = self.rows.len();
        self.list.remeasure_items(end..end + 1);
    }

    fn generation(&self) -> Option<u64> {
        self.summary.as_ref().map(|summary| summary.generation)
    }

    fn workspace_preview_rows(&self) -> impl Iterator<Item = (usize, Pixels, &SourceCardIndex, &Body)> {
        let viewport = self.list.viewport_bounds();
        self.list.visible_item_range().filter_map(move |index| {
            let bounds = self.list.bounds_for_item(index)?;
            let row = self.rows.get(index)?;
            if bounds.top() >= viewport.bottom() || bounds.bottom() <= viewport.top()
                || !self.has_current_body(&row.key)
            {
                return None;
            }
            Some((index, bounds.top() - viewport.top(), row.as_ref(), self.bodies.get(&row.key)?))
        })
    }

    fn can_anchor(&self) -> bool {
        self.ready && self.disk_preview.is_none() && !self.reconnect && self.open.is_none() && self.issue.is_none()
    }

    fn anchor_part(
        &self, row: &SourceCardIndex, range: std::ops::Range<usize>,
    ) -> Option<(SourceCardAnchorPart, &str)> {
        if !self.has_current_body(&row.key) || row.revision.is_empty()
            || row.statuses.contains(&SourceCardStatus::Blocked)
        {
            return None;
        }
        let unit = row.id.clone()?;
        let text = self.bodies.get(&row.key)?.source.text.get(range.clone())?;
        if text.is_empty() || text.len() > MAX_SOURCE_CARD_QUOTE_BYTES {
            return None;
        }
        Some((SourceCardAnchorPart {
            unit, revision: row.revision.clone(),
            range: SourceRange { start: range.start, end: range.end },
        }, text))
    }

    fn anchor_span(&self, start: usize, end: usize, cx: &App) -> Option<SourceCardAnchor> {
        let rows = self.rows.get(start..=end)?;
        let mut parts = Vec::new();
        let mut quote = String::new();
        for (index, row) in rows.iter().enumerate() {
            let body = self.bodies.get(&row.key)?;
            let endpoint_range = || {
                body.display.tex_range(body.view.read(cx).selected_source_range()?)
            };
            let range = if index == 0 {
                endpoint_range()?.start..body.source.text.len()
            } else if index == rows.len() - 1 {
                0..endpoint_range()?.end
            } else {
                0..body.source.text.len()
            };
            let (part, text) = self.anchor_part(row, range)?;
            if index > 0 {
                quote.push_str("\n\n");
            }
            if quote.len() + text.len() > MAX_SOURCE_CARD_QUOTE_BYTES {
                return None;
            }
            quote.push_str(text);
            parts.push(part);
        }
        (!quote.trim().is_empty()).then_some(SourceCardAnchor {
            location: SourceCardAnchorLocation::Span { parts }, quote,
        })
    }

    fn comment_ranges(&self, index: usize, row: &SourceCardIndex) -> Vec<SourceRange> {
        if !self.can_anchor() || self.draft_generation != self.generation()
            || !self.has_current_body(&row.key)
        {
            return Vec::new();
        }
        self.drafts.iter().filter(|item| item.status == SourceCardAnchorStatus::Current)
            .filter_map(|item| {
                let parts = item.anchor.parts();
                let part_index = parts.iter().position(|part| row.id.as_ref() == Some(&part.unit))?;
                let start = index.checked_sub(part_index)?;
                let rows = self.rows.get(start..start + parts.len())?;
                rows.iter().zip(parts).all(|(row, part)| {
                    row.id.as_ref() == Some(&part.unit)
                        && row.revision == part.revision
                        && !row.statuses.contains(&SourceCardStatus::Blocked)
                }).then_some(parts[part_index].range)
            })
            .collect()
    }

    fn position(&self) -> Option<Bookmark> {
        let position = self.list.logical_scroll_top();
        let item = position.item_ix.min(self.rows.len().saturating_sub(1));
        Some(Bookmark {
            key: self.rows.get(item)?.key.clone(),
            item: self.preview_offset.unwrap_or(0) + item,
            offset: position.offset_in_item.into(),
        })
    }

    fn restore_position(&mut self) {
        let Some(bookmark) = self.bookmark.take() else { return };
        if self.rows.is_empty() {
            self.bookmark = Some(bookmark);
            return;
        }
        let exact = self.rows.iter().position(|row| row.key == bookmark.key);
        let item_ix = exact.unwrap_or_else(|| {
            bookmark.item.saturating_sub(self.preview_offset.unwrap_or(0)).min(self.rows.len() - 1)
        });
        let offset = if exact.is_some() && bookmark.offset.is_finite() { bookmark.offset.max(0.) } else { 0. };
        self.list.scroll_to(ListOffset { item_ix, offset_in_item: px(offset) });
    }

    fn install_index(&mut self, cx: &mut Context<Workbench>) {
        let rows = std::mem::take(&mut self.incoming_index);
        self.preview_offset = None;
        if self.disk_preview.take() != Some(DiskPreview::Replacing) {
            self.replace_index(rows, cx);
            return;
        }

        // Keep selection and position attached to the old rows until the whole replacement arrives.
        let bodies = std::mem::take(&mut self.revalidated_bodies);
        if let Some((key, selection)) = &mut self.selection {
            let same_revision = rows.iter().any(|row| row.key == *key && self.rows.iter()
                .any(|old| old.key == *key && old.revision == row.revision));
            if !same_revision {
                let same_text = self.bodies.get(key).is_some_and(|old| bodies.iter()
                    .any(|body| body.key == *key && body.text == old.source.text));
                if same_text {
                    selection.target = None;
                } else {
                    self.selection = None;
                }
            }
        }
        self.replace_index(rows, cx);
        for body in bodies {
            if let Some(index) = self.rows.iter().position(|row| row.key == body.key) {
                self.set_body(index, body, cx);
            }
        }
        for key in self.stale_bodies.drain() {
            self.bodies.remove(&key);
        }
    }

    fn replace_index(&mut self, rows: Vec<Arc<SourceCardIndex>>, cx: &mut Context<Workbench>) {
        let old: HashMap<_, _> = self.rows.iter().map(|row| (row.key.as_str(), row.revision.as_str())).collect();
        let new: HashMap<_, _> = rows.iter().map(|row| (row.key.as_str(), row.revision.as_str())).collect();
        self.bodies.retain(|key, _| new.contains_key(key.as_str()));
        self.stale_bodies.retain(|key| self.bodies.contains_key(key));
        self.stale_bodies.extend(self.bodies.keys().filter(|key| {
            let revision = new[key.as_str()];
            revision.is_empty() || old.get(key.as_str()) != Some(&revision)
        }).cloned());
        self.replace_rows(rows);
        self.refresh_numbered_bodies(cx);
    }

    fn display_preview(
        &mut self, offset: usize, rows: Vec<Arc<SourceCardIndex>>, bodies: &[Arc<SourceCardBody>],
        cx: &mut Context<Workbench>,
    ) {
        self.bookmark = self.position().or(self.bookmark.take());
        self.preview_offset = Some(offset);
        self.replace_index(rows, cx);
        for body in bodies {
            if let Some(index) = self.rows.iter().position(|row| row.key == body.key) {
                self.set_body(index, body.clone(), cx);
            }
        }
        self.restore_position();
    }

    fn replace_rows(&mut self, new: Vec<Arc<SourceCardIndex>>) {
        let prefix = self.rows.iter().zip(&new).take_while(|(a, b)| a.key == b.key).count();
        let suffix = self.rows[prefix..].iter().rev().zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a.key == b.key).count();
        let old = prefix..self.rows.len() - suffix;
        let count = new.len() - suffix - prefix;
        if !old.is_empty() || count != 0 {
            self.list.splice_with_height_estimates(old, std::iter::repeat_n(px(CARD_HEIGHT_ESTIMATE), count));
        }
        self.rows = new;
    }

    fn manuscript_text(&self) -> fuzukue_view::ManuscriptText<'_> {
        fuzukue_view::ManuscriptText {
            resources: &self.resources,
            labels: &self.citation_labels,
            references_heading: tr!("source-card-references"),
            references_empty: tr!("source-card-references-empty"),
        }
    }

    fn refresh_title(&mut self, cx: &mut Context<Workbench>) {
        let (title, _) = fuzukue_view::read_manuscript_document(
            r"\maketitle", &self.macros, Some(self.manuscript_text()),
        );
        self.title = (!title.markdown.is_empty()).then(|| {
            cx.new(|cx| TextViewState::markdown(&title.markdown, cx))
        });
        self.list.remeasure_items(0..1);
    }

    fn update_resources(&mut self, summary: &mut SourceCardsSummary, cx: &mut Context<Workbench>) {
        let definitions = summary.math_macros.take().filter(|defs| defs != &self.definitions);
        let resources = summary.resources.take().filter(|resources| resources != &self.resources);
        if definitions.is_none() && resources.is_none() {
            return;
        }
        if let Some(definitions) = definitions {
            self.macros = MathMacros::new(&definitions);
            self.definitions = definitions;
        }
        if let Some(resources) = resources {
            self.citation_labels = resources.bibliography.iter()
                .map(|entry| (entry.key.clone(), entry.label.clone())).collect();
            self.resources = resources;
        }
        self.refresh_title(cx);
        let loaded: Vec<_> = self.rows.iter().enumerate().filter_map(|(offset, row)| {
            self.bodies.get(&row.key).map(|body| (offset, body.source.clone()))
        }).collect();
        for (offset, body) in loaded {
            self.layout_body(offset, body, cx);
        }
    }

    fn set_body(&mut self, offset: usize, source: Arc<SourceCardBody>, cx: &mut Context<Workbench>) {
        self.stale_bodies.remove(&source.key);
        if let Some(cached) = self.bodies.get_mut(&source.key) {
            if cached.source.text == source.text && cached.numbers == self.rows[offset].numbers {
                cached.source = source;
                return;
            }
        }
        self.layout_body(offset, source, cx);
    }

    fn layout_body(&mut self, offset: usize, source: Arc<SourceCardBody>, cx: &mut Context<Workbench>) {
        let started = crate::switch_timing::enabled().then(std::time::Instant::now);
        let numbers = self.rows[offset].numbers.clone();
        let (display, raw) = fuzukue_view::read_numbered_manuscript(
            &source.text, &self.macros, Some(self.manuscript_text()), Some(&numbers),
        );
        let view = self.bodies.get(&source.key).filter(|body| body.display.markdown == display.markdown)
            .map(|body| body.view.clone()).unwrap_or_else(|| cx.new(|cx| TextViewState::markdown(&display.markdown, cx)));
        self.bodies.insert(source.key.clone(), Body { source, numbers, display, view, raw });
        self.list.remeasure_items(offset..offset + 1);
        if let Some(started) = started {
            crate::switch_timing::phase("source_card_prepare", started);
        }
    }

    fn refresh_numbered_bodies(&mut self, cx: &mut Context<Workbench>) {
        let changed: Vec<_> = self.rows.iter().enumerate().filter_map(|(offset, row)| {
            let body = self.bodies.get(&row.key)?;
            (body.numbers != row.numbers && !self.stale_bodies.contains(&row.key))
                .then(|| (offset, body.source.clone()))
        }).collect();
        for (offset, body) in changed {
            self.layout_body(offset, body, cx);
        }
    }

    fn has_current_body(&self, key: &str) -> bool {
        self.bodies.contains_key(key) && !self.stale_bodies.contains(key)
    }

    fn collect_bodies(&mut self, center: usize) {
        let low = center.saturating_sub(BODY_CACHE_RADIUS);
        let high = (center + BODY_CACHE_RADIUS).min(self.rows.len());
        if low < high && self.bodies.len() > BODY_CACHE_RADIUS {
            let visible: HashSet<_> = self.rows[low..high].iter().map(|row| row.key.as_str()).collect();
            self.bodies.retain(|key, _| visible.contains(key.as_str()));
            self.stale_bodies.retain(|key| self.bodies.contains_key(key));
        }
    }

    fn apply_changes(&mut self, cx: &mut Context<Workbench>) {
        let mut rows: HashMap<_, _> = self.rows.iter().map(|row| (row.key.clone(), row.clone())).collect();
        let mut placements = HashMap::new();
        let mut moved = HashSet::new();
        let mut bodies = HashMap::new();
        for change in self.changes.drain(..) {
            match change {
                SourceCardsChange::Remove { key } => {
                    rows.remove(&key);
                    self.bodies.remove(&key);
                    self.stale_bodies.remove(&key);
                }
                SourceCardsChange::Put { unit } => { rows.insert(unit.key.clone(), unit); }
                SourceCardsChange::Place { key, after } => {
                    moved.insert(key.clone());
                    placements.insert(after, key);
                }
                SourceCardsChange::Body { body } => {
                    if self.bodies.contains_key(&body.key) {
                        bodies.insert(body.key.clone(), body);
                    }
                }
                SourceCardsChange::BodyChanged { key } => {
                    if self.bodies.contains_key(&key) {
                        self.stale_bodies.insert(key);
                    }
                }
            }
        }
        // Place operations link moved or inserted keys to their final predecessors.
        // Follow those chains between retained rows in a single pass.
        let mut ordered = Vec::with_capacity(rows.len());
        let first = placements.remove(&None);
        let mut chain = |mut key: Option<String>| {
            while let Some(current) = key {
                if let Some(row) = rows.remove(&current) {
                    ordered.push(row);
                }
                key = placements.remove(&Some(current));
            }
        };
        chain(first);
        for row in &self.rows {
            if !moved.contains(&row.key) {
                chain(Some(row.key.clone()));
            }
        }
        self.replace_rows(ordered);
        for index in 0..self.rows.len() {
            if let Some(body) = bodies.remove(&self.rows[index].key) {
                self.set_body(index, body, cx);
            }
        }
        self.refresh_numbered_bodies(cx);
    }
}

impl Workbench {
    pub(super) fn manuscript_modes_available(&self) -> bool {
        self.tex_screen() && source_cards_available(self.protocol) && self.tex_document().is_some()
    }

    pub(super) fn source_cards_visible(&self) -> bool {
        !self.settings_open && !self.source.tex.line_open && (
            self.source_cards.early_preview.is_some()
                || (self.tex_screen() && source_cards_available(self.protocol)
                    && self.visible_manuscript_root().is_some_and(|root| self.manuscript_cards_selected(root)))
        )
    }

    fn visible_manuscript_root(&self) -> Option<&str> {
        self.tex_document().map(|doc| doc.root.as_str()).or_else(|| {
            let book = self.source_cards.book.as_ref()?;
            let path = self.source.active_path()?;
            (book.disk_preview.is_some() && path == book.root
                && (self.tex_resolution_pending(path) || book.issue.as_ref().is_some_and(|issue| issue.kind == SourceCardsIssueKind::Resolve)
                    || !matches!(self.status, crate::ConnectionStatus::Connected)))
                .then_some(path)
        })
    }

    fn manuscript_disk_cache(&self, root: &str) -> Option<disk_cache::Cache> {
        #[cfg(not(test))]
        let directory = dirs::cache_dir()?.join("fuzukue");
        #[cfg(test)]
        let directory = self.appearance.settings_path()?.parent()?.to_owned();
        Some(disk_cache::Cache::new(
            &directory, self.http.manuscript_cache_server()?, self.workspaces.active.as_deref()?, root,
        ))
    }

    pub(super) fn clear_early_manuscript(&mut self) {
        self.source_cards.early_preview = None;
    }

    pub(super) fn show_early_manuscript(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.manuscript_cards_selected(path) || self.source_cards.book.is_some()
            || !crate::materials::is_tex(path)
        {
            return;
        }
        let Some(preview) = self.manuscript_disk_cache(path).and_then(|cache| cache.load()) else { return };
        self.select_manuscript_book(path.to_owned(), Some(preview), window, cx);
        if let Some(book) = &mut self.source_cards.book {
            book.thread.clear();
        }
        self.source_cards.early_preview = Some(path.to_owned());
        if let Some(timing) = &self.workspaces.switch_timing {
            timing.mark("manuscript_disk_preview_ready");
        }
        self.paper_focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn manuscript_root_resolved(&mut self, path: &str, root: Option<&str>, unavailable: bool) {
        let Some(book) = self.source_cards.book.as_mut().filter(|book| book.disk_preview.is_some() && book.root == path)
            else { return };
        if root == Some(book.root.as_str()) {
            if book.issue.as_ref().is_some_and(|issue| issue.kind == SourceCardsIssueKind::Resolve) {
                book.issue = None;
            }
        } else if unavailable {
            book.issue = Some(SourceCardsIssue {
                kind: SourceCardsIssueKind::Resolve, message: String::new(), diagnostics: Vec::new(),
            });
        } else {
            self.source_cards.early_preview = None;
        }
    }

    fn retry_source_cards(&mut self, cx: &mut Context<Self>) {
        if let Some(book) = self.source_cards.book.as_mut().filter(|book| {
            book.disk_preview.is_some() && book.issue.as_ref().is_some_and(|issue| issue.kind == SourceCardsIssueKind::Resolve)
        }) {
            book.reconnect = true;
            let path = book.root.clone();
            self.refresh_tex_source(path);
        } else {
            self.open_source_cards(cx);
        }
    }

    fn select_manuscript_book(
        &mut self, root: String, preview: Option<disk_cache::Preview>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let origin = self.source_cards.origin.take();
        if self.source_cards.book.as_ref().is_none_or(|book| book.root != root) {
            let (cached, previous) = self.source_cards.restore_cached(&root);
            let previous = if cached { previous } else { self.source_cards.book.take() };
            if let Some(previous) = previous {
                self.source_cards.cached.push_back(previous);
            }
            if let Some(book) = &mut self.source_cards.book {
                book.used = std::time::Instant::now();
            } else {
                let thread = origin.unwrap_or_else(|| self.active.clone());
                let mut book = Book::new(root.clone(), thread, self.manuscript_bookmark(&root), window, cx);
                if let Some(draft) = self.source_cards.drafts.remove(&root) {
                    book.thread = draft.thread;
                    book.editing = Some(draft.editing);
                    book.input = draft.input;
                    book.drafts_collapsed = draft.collapsed;
                    book.draft_scroll = draft.scroll;
                }
                book.reconnect = true;
                if let Some(mut preview) = preview {
                    if book.bookmark.as_ref().is_none_or(|bookmark| !preview.rows.iter().any(|row| row.key == bookmark.key)) {
                        book.bookmark = Some(preview.bookmark);
                    }
                    book.disk_preview = Some(DiskPreview::Checking);
                    book.update_resources(&mut preview.summary, cx);
                    book.summary = Some(preview.summary);
                    book.display_preview(preview.offset, preview.rows, &preview.bodies, cx);
                }
                self.source_cards.book = Some(book);
            }
            self.trim_manuscript_cache();
        }
    }

    pub(super) fn sync_source_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !source_cards_available(self.protocol) || !self.tex_screen() {
            return;
        }
        let Some(root) = self.tex_document().map(|document| document.root.clone()) else { return };
        if self.source_cards_visible() && self.source.active_editor()
            .is_some_and(|editor| editor.read(cx).focus_handle(cx).is_focused(window))
        {
            self.paper_focus.focus(window, cx);
        }
        let in_memory = self.source_cards.book.iter().chain(&self.source_cards.cached).any(|book| book.root == root);
        let preview = (!in_memory).then(|| self.manuscript_disk_cache(&root).and_then(|cache| cache.load())).flatten();
        self.select_manuscript_book(root, preview, window, cx);
        if let Some(book) = &mut self.source_cards.book {
            if book.thread.is_empty() && book.editing.is_none() {
                book.thread.clone_from(&self.active);
            }
        }
        if self.source_cards_visible() && !self.receiving_backlog
            && matches!(self.status, crate::ConnectionStatus::Connected)
            && self.source_cards.book.as_ref().is_some_and(|book| book.reconnect)
        {
            self.open_source_cards(cx);
        }
    }

    pub(super) fn save_manuscript_preview(&mut self, cx: &mut Context<Self>) {
        if !self.source_cards_visible() {
            return;
        }
        let Some(book) = self.source_cards.book.as_ref().filter(|book| {
            book.disk_preview.is_none() && book.open.is_none() && !book.reconnect && book.issue.is_none()
        }) else { return };
        let Some(cache) = self.manuscript_disk_cache(&book.root) else { return };
        let (Some(bookmark), Some(summary)) = (book.position(), book.summary.as_ref()) else { return };
        let start = bookmark.item.saturating_sub(book.preview_offset.unwrap_or(0));
        let rows: Vec<_> = book.rows.iter().skip(start).take(disk_cache::ROWS).cloned().collect();
        if !book.has_current_body(&bookmark.key) {
            return;
        }
        let bodies: Vec<_> = rows.iter().filter(|row| book.has_current_body(&row.key))
            .filter_map(|row| book.bodies.get(&row.key).map(|body| body.source.clone())).collect();
        let stamp = (summary.generation, bookmark.item, bodies.len());
        if book.saved_preview == Some(stamp) {
            return;
        }
        let offset = bookmark.item;
        let summary = SourceCardsSummary {
            math_macros: Some(book.definitions.clone()),
            resources: Some(book.resources.clone()),
            ..summary.clone()
        };
        let preview = disk_cache::Preview { summary, offset, rows, bodies, bookmark };
        self.source_cards.book.as_mut().unwrap().saved_preview = Some(stamp);
        let previous = self.source_cards.disk_save.take();
        self.source_cards.disk_save = Some(cx.background_executor().spawn(async move {
            if let Some(previous) = previous {
                previous.await;
            }
            let _ = cache.save(&preview);
        }));
    }

    pub(super) fn trim_manuscript_cache(&mut self) {
        let total = self.source_cards.len()
            + self.workspaces.saved.values().map(|saved| saved.source_cards.len()).sum::<usize>();
        if total <= MANUSCRIPT_CACHE_LIMIT {
            return;
        }
        let oldest = self.workspaces.saved.values_mut()
            .filter_map(|saved| saved.source_cards.oldest().map(|used| (used, &mut saved.source_cards)))
            .min_by_key(|(used, _)| *used);
        match oldest {
            Some((used, cache)) if self.source_cards.oldest().is_none_or(|current| used < current) => {
                cache.evict_oldest();
            }
            _ => self.source_cards.evict_oldest(),
        }
    }

    pub(super) fn disconnect_source_cards(&mut self) {
        self.source_cards.suspend();
        for book in self.source_cards.book.iter_mut().chain(&mut self.source_cards.cached) {
            if book.issue.is_none() {
                book.issue = Some(SourceCardsIssue {
                    kind: SourceCardsIssueKind::NotOpen, message: String::new(), diagnostics: Vec::new(),
                });
            }
        }
    }

    pub(super) fn source_card_input(&self) -> Option<&Entity<TextareaState>> {
        Some(&self.source_cards.book.as_ref()?.input)
    }

    pub(super) fn source_cards_position(&self) -> Option<(&str, Bookmark)> {
        let book = self.source_cards.book.as_ref()?;
        Some((&book.root, book.position()?))
    }

    pub(super) fn revalidate_workspace_manuscript(&mut self, root: &str, cx: &mut Context<Self>) {
        if matches!(self.status, crate::ConnectionStatus::Connected)
            && self.source_cards.book.as_ref().is_some_and(|book| {
                book.root == root && book.reconnect && book.ready && book.disk_preview.is_none()
            })
        {
            // The workspace is acknowledged. Verify its cached book before
            // subscribing to the heavier background sidebar snapshots.
            self.open_source_cards(cx);
        }
    }

    fn open_source_cards(&mut self, cx: &mut Context<Self>) {
        let Some(book) = &self.source_cards.book else { return };
        if book.disk_preview.is_some() && !self.tex_document().is_some_and(|doc| doc.root == book.root) {
            return;
        }
        let book = self.source_cards.book.as_mut().unwrap();
        book.reconnect = false;
        let request = self.source.id();
        let preview = (self.protocol >= SOURCE_CARDS_PREVIEW_PROTOCOL).then(|| {
            let disk_position = book.disk_preview.and_then(|_| book.position());
            let position = disk_position.as_ref().or(book.bookmark.as_ref());
            let needs_preview = book.rows.is_empty() || book.disk_preview.is_some();
            let bookmark = position
                .filter(|_| needs_preview && self.protocol >= fuzukue_proto::SOURCE_CARDS_BOOKMARK_PROTOCOL)
                .map(|position| fuzukue_proto::SourceCardsBookmark { key: position.key.clone(), item: position.item });
            SourceCardsPreviewRequest {
                generation: book.generation().filter(|_| book.ready || book.disk_preview == Some(DiskPreview::Checking)),
                include_bodies: needs_preview && (position.is_none() || bookmark.is_some()),
                bookmark,
            }
        });
        if self.out.send(ClientMsg::OpenSourceCards {
            request, path: book.root.clone(), root: Some(book.root.clone()), preview,
        }).is_ok() {
            book.open = Some(request);
            book.loads.clear();
            book.chunk = None;
            book.failed_bodies.clear();
        } else {
            book.issue = Some(SourceCardsIssue {
                kind: SourceCardsIssueKind::NotOpen, message: String::new(), diagnostics: Vec::new(),
            });
        }
        cx.notify();
    }

    fn load_source_cards_page(&mut self, list: SourceCardsList, offset: usize) {
        let Some(book) = &mut self.source_cards.book else { return };
        let Some(generation) = book.generation() else { return };
        let request = self.source.id();
        let limit = match list {
            SourceCardsList::Bodies => BODY_PAGE,
            SourceCardsList::Index | SourceCardsList::Changes if self.protocol >= SOURCE_CARDS_PREVIEW_PROTOCOL => 1024,
            _ => 128,
        };
        if self.out.send(ClientMsg::ReadSourceCards {
            request, root: book.root.clone(), generation, list, offset, limit,
        }).is_ok() {
            book.loads.insert(request, (list, offset));
        }
    }

    fn request_source_card_body(&mut self, root: &str, key: &str, offset: usize) {
        let Some(book) = self.source_cards.book.as_mut().filter(|book| book.root == root) else { return };
        let Some(row) = book.rows.get(offset).filter(|row| row.key == key) else { return };
        if book.reconnect || book.disk_preview.is_some() || (!book.ready && !book.streaming_index && book.preview_offset.is_none()) || book.open.is_some() || book.issue.is_some()
            || book.has_current_body(key)
            || book.failed_bodies.contains(key)
            || book.loads.values().any(|(list, _)| matches!(list, SourceCardsList::Bodies | SourceCardsList::BodyChunk { .. }))
        {
            return;
        }
        let unit = book.preview_offset.unwrap_or(0) + offset;
        let list = if row.bytes > 64 * 1024 {
            SourceCardsList::BodyChunk { unit, text_offset: 0, span_offset: 0 }
        } else {
            SourceCardsList::Bodies
        };
        book.collect_bodies(offset);
        self.load_source_cards_page(list, unit);
    }

    pub(super) fn on_source_cards(
        &mut self, request: Option<u64>, root: Option<String>, summary: Option<SourceCardsSummary>,
        page: Option<Arc<SourceCardsPage>>, issue: Option<SourceCardsIssue>, cx: &mut Context<Self>,
    ) {
        if request.is_none() && (page.is_some() || issue.is_some()) {
            if let Some(root) = &root {
                self.mark_tex_pdf_stale(root);
            }
        }
        let current = self.source_cards.book.as_ref().is_some_and(|book| match &root {
            Some(root) => book.root == *root,
            None => request.is_some() && request == book.open,
        });
        if current {
            self.update_source_cards(request, summary, page, issue, cx);
        } else {
            let cached_root = root.or_else(|| self.source_cards.cached.iter()
                .find(|book| request.is_some() && book.open == request).map(|book| book.root.clone()));
            if let Some(root) = cached_root {
                let (swapped, previous) = self.source_cards.restore_cached(&root);
                if swapped {
                    self.update_source_cards(request, summary, page, issue, cx);
                    self.source_cards.return_cached(swapped, previous);
                }
            }
        }
    }

    fn update_source_cards(
        &mut self, request: Option<u64>, summary: Option<SourceCardsSummary>,
        page: Option<Arc<SourceCardsPage>>, issue: Option<SourceCardsIssue>, cx: &mut Context<Self>,
    ) {
        let Some(book) = &mut self.source_cards.book else { return };
        let opening = request.is_some() && request == book.open;
        if matches!(book.disk_preview, Some(DiskPreview::Checking | DiskPreview::Changed)) && !opening {
            return;
        }
        if opening {
            book.open = None;
        }
        let load = request.and_then(|request| book.loads.remove(&request));
        if request.is_some() && !opening && load.is_none() {
            return;
        }
        if let Some(issue) = issue {
            if issue.kind == SourceCardsIssueKind::TooLarge {
                match load {
                    Some((SourceCardsList::Bodies, unit)) => {
                        self.load_source_cards_page(SourceCardsList::BodyChunk { unit, text_offset: 0, span_offset: 0 }, unit);
                        return;
                    }
                    Some((SourceCardsList::BodyChunk { unit, .. }, _)) => {
                        if let Some(row) = unit.checked_sub(book.preview_offset.unwrap_or(0)).and_then(|index| book.rows.get(index)) {
                            book.failed_bodies.insert(row.key.clone());
                        }
                        book.chunk = None;
                        cx.notify();
                        return;
                    }
                    _ => {}
                }
            }
            let reopen = issue.kind == SourceCardsIssueKind::Stale && load.is_some();
            book.issue = Some(issue);
            if book.disk_preview.is_none() {
                book.selection = None;
            }
            book.chunk = None;
            if reopen {
                self.open_source_cards(cx);
            }
            self.refresh_source_card_drafts();
            cx.notify();
            return;
        }
        let Some(mut summary) = summary else { return };
        if let Some(state) = book.disk_preview.filter(|_| opening) {
            let replacing = state == DiskPreview::Replacing || book.generation() != Some(summary.generation);
            if replacing {
                match page.as_deref().map(|page| &page.rows) {
                    Some(SourceCardsRows::Preview { bodies, .. }) => book.revalidated_bodies.clone_from(bodies),
                    _ if state == DiskPreview::Checking => {
                        // A delta needs a complete index. Ask for a fresh viewport first.
                        book.disk_preview = Some(DiskPreview::Changed);
                        self.open_source_cards(cx);
                        return;
                    }
                    _ => book.revalidated_bodies.clear(),
                }
            }
            book.disk_preview = Some(if replacing { DiskPreview::Replacing } else { DiskPreview::Verified });
            book.incoming_index.clear();
            book.issue = None;
            book.update_resources(&mut summary, cx);
            book.summary = Some(summary);
            self.load_source_cards_page(SourceCardsList::Index, 0);
            if let Some(timing) = &self.workspaces.switch_timing {
                timing.mark("source_cards_open_applied");
            }
            cx.notify();
            return;
        }
        let changed = book.generation() != Some(summary.generation);
        if changed && book.disk_preview.is_some() {
            book.disk_preview = Some(DiskPreview::Changed);
            self.open_source_cards(cx);
            return;
        }
        let was_ready = book.ready;
        let was_stale = book.issue.take().is_some();
        if was_stale { book.failure_details = false; }
        let mut next = None;
        let mut reload = false;
        if changed || (opening && !book.ready) {
            book.loads.clear();
            book.failed_bodies.clear();
            book.selection = None;
            book.selecting = None;
            book.changes.clear();
            book.incoming_index.clear();
            book.chunk = None;
            let can_delta = book.ready && book.generation().is_some()
                && book.generation() == summary.delta_from;
            book.ready = false;
            book.streaming_index = !can_delta && book.rows.is_empty() && book.bookmark.is_none();
            if can_delta {
                if page.as_ref().is_none_or(|page| !matches!(page.rows, SourceCardsRows::Changes(_))) {
                    next = Some((SourceCardsList::Changes, 0));
                }
            } else {
                reload = page.as_ref().is_none_or(|page| !matches!(page.rows,
                    SourceCardsRows::Index(_) | SourceCardsRows::Preview { .. }));
            }
        }
        book.update_resources(&mut summary, cx);
        book.summary = Some(summary);
        if reload {
            self.load_source_cards_page(SourceCardsList::Index, 0);
        } else if let Some(page) = page.filter(|_| next.is_none()) {
            let book = self.source_cards.book.as_mut().unwrap();
            match &page.rows {
                SourceCardsRows::Preview { index, bodies }
                    if opening && book.rows.is_empty() && book.bookmark.is_some() && !index.is_empty() =>
                {
                    // Use a small viewport while the complete index arrives.
                    book.preview_offset = Some(page.offset);
                    book.rows.extend(index.iter().cloned());
                    book.list.splice_with_height_estimates(0..0,
                        std::iter::repeat_n(px(CARD_HEIGHT_ESTIMATE), index.len()));
                    for (index, body) in bodies.iter().enumerate() {
                        if book.rows.get(index).is_some_and(|row| row.key == body.key) {
                            book.set_body(index, body.clone(), cx);
                        }
                    }
                    book.restore_position();
                    next = Some((SourceCardsList::Index, 0));
                }
                SourceCardsRows::Index(_) | SourceCardsRows::Preview { .. }
                    if book.streaming_index && page.offset == book.rows.len() =>
                {
                    let (rows, bodies) = match &page.rows {
                        SourceCardsRows::Index(rows) => (rows, &[][..]),
                        SourceCardsRows::Preview { index, bodies } => (index, bodies.as_slice()),
                        _ => unreachable!(),
                    };
                    let position = book.list.logical_scroll_top();
                    book.list.splice_with_height_estimates(page.offset..page.offset,
                        std::iter::repeat_n(px(CARD_HEIGHT_ESTIMATE), rows.len()));
                    book.rows.extend(rows.iter().cloned());
                    for (index, body) in (page.offset..).zip(bodies) {
                        if book.rows.get(index).is_some_and(|row| row.key == body.key) {
                            book.set_body(index, body.clone(), cx);
                        }
                    }
                    if page.offset == 0 {
                        book.list.scroll_to(ListOffset::default());
                    } else if position.item_ix == page.offset {
                        book.list.scroll_to(position);
                    }
                    next = page.next.map(|offset| (SourceCardsList::Index, offset));
                    book.ready = next.is_none();
                    book.streaming_index = !book.ready;
                }
                SourceCardsRows::Index(rows) if !book.ready && page.offset == book.incoming_index.len() => {
                    book.incoming_index.extend(rows.iter().cloned());
                    next = page.next.map(|offset| (SourceCardsList::Index, offset));
                    if next.is_none() {
                        book.bookmark = book.position().or(book.bookmark.take());
                        book.install_index(cx);
                        book.ready = true;
                        book.restore_position();
                    }
                }
                SourceCardsRows::Changes(changes) => {
                    book.changes.extend(changes.iter().cloned());
                    if let Some(offset) = page.next {
                        next = Some((SourceCardsList::Changes, offset));
                    } else {
                        book.bookmark = book.position().or(book.bookmark.take());
                        book.apply_changes(cx);
                        book.ready = true;
                        book.restore_position();
                    }
                }
                SourceCardsRows::Bodies(bodies) => {
                    for (unit, body) in (page.offset..).zip(bodies) {
                        if let Some(index) = unit.checked_sub(book.preview_offset.unwrap_or(0)) {
                            if book.rows.get(index).is_some_and(|row| row.key == body.key) && !book.has_current_body(&body.key) {
                                book.set_body(index, body.clone(), cx);
                            }
                        }
                    }
                }
                SourceCardsRows::BodyChunk(chunk) => {
                    let body = book.chunk.get_or_insert_with(|| SourceCardBody {
                        key: chunk.key.clone(), text: String::new(), spans: Vec::new(),
                    });
                    if body.key == chunk.key && body.text.len() == chunk.text_offset && body.spans.len() == chunk.span_offset {
                        body.text.push_str(&chunk.text);
                        body.spans.extend(chunk.spans.iter().cloned());
                        if chunk.next_text.is_some() || chunk.next_span.is_some() {
                            next = Some((SourceCardsList::BodyChunk {
                                unit: page.offset,
                                text_offset: body.text.len(),
                                span_offset: body.spans.len(),
                            }, page.offset));
                        } else if let Some(body) = book.chunk.take() {
                            if let Some(index) = page.offset.checked_sub(book.preview_offset.unwrap_or(0)) {
                                book.set_body(index, Arc::new(body), cx);
                            }
                        }
                    }
                }
                _ => {
                    if let Some(details) = &mut book.details {
                        if load.is_some_and(|(list, _)| list == details.list) {
                            details.push(&page);
                        }
                    }
                }
            }
        }
        if let Some((list, offset)) = next {
            self.load_source_cards_page(list, offset);
        }
        if opening {
            if let Some(timing) = &self.workspaces.switch_timing {
                timing.mark("source_cards_open_applied");
            }
        }
        if opening || changed || was_stale || (!was_ready && self.source_cards.book.as_ref().is_some_and(|book| {
            book.ready && book.draft_generation != book.generation() && book.draft_request.is_none()
        })) {
            self.refresh_source_card_drafts();
        }
        if self.source_cards.book.as_ref().is_some_and(|book| !book.bodies.is_empty()) {
            self.finish_manuscript_git_refresh();
            self.save_manuscript_preview(cx);
        }
        cx.notify();
    }
}


impl Workbench {
    fn source_card_draft_request(&mut self, op: SourceCardDraftOp) {
        if self.protocol < SOURCE_CARD_COMMENTS_PROTOCOL {
            return;
        }
        let Some(book) = &mut self.source_cards.book else { return };
        if book.disk_preview.is_some() || (!matches!(op, SourceCardDraftOp::Load) && !book.can_anchor()) {
            return;
        }
        if book.draft_request.is_some() {
            if matches!(op, SourceCardDraftOp::Load) {
                book.draft_refresh = true;
            }
            return;
        }
        if self.protocol < SOURCE_CARD_SPAN_COMMENTS_PROTOCOL
            && matches!(&op, SourceCardDraftOp::Add { anchor, .. } | SourceCardDraftOp::Reanchor { anchor, .. }
                if anchor.spans_units())
        {
            book.draft_issue = Some(SourceCardDraftIssue::Unavailable);
            return;
        }
        let close_editor = matches!(op, SourceCardDraftOp::Add { .. } | SourceCardDraftOp::Edit { .. });
        let request = self.source.id();
        if self.out.send(ClientMsg::SourceCardDrafts {
            request, root: book.root.clone(), thread: book.thread.clone(), op,
        }).is_ok() {
            book.draft_request = Some((request, close_editor, book.generation()));
            book.draft_issue = None;
        } else {
            book.draft_issue = Some(SourceCardDraftIssue::Unavailable);
        }
    }

    fn refresh_source_card_drafts(&mut self) {
        self.source_card_draft_request(SourceCardDraftOp::Load);
    }

    pub(super) fn on_source_card_drafts(
        &mut self, request: u64, root: &str, result: Result<Vec<SourceCardDraft>, SourceCardDraftIssue>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let current = self.source_cards.book.as_ref().is_some_and(|book| book.root == root);
        let (swapped, previous) = if current { (false, None) } else { self.source_cards.restore_cached(root) };
        if current || swapped {
            self.update_source_card_drafts(request, result, window, cx);
            self.source_cards.return_cached(swapped, previous);
        }
    }

    fn update_source_card_drafts(
        &mut self, request: u64, result: Result<Vec<SourceCardDraft>, SourceCardDraftIssue>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        let Some(book) = &mut self.source_cards.book else { return };
        let Some((_, close_editor, generation)) = book.draft_request
            .filter(|(current, ..)| *current == request) else { return };
        book.draft_request = None;
        match result {
            Ok(drafts) => {
                book.drafts = drafts;
                book.draft_generation = generation;
                book.reanchor = None;
                book.draft_issue = None;
                if close_editor {
                    book.editing = None;
                    book.input.update(cx, |input, cx| input.clean(window, cx));
                }
            }
            Err(issue) => book.draft_issue = Some(issue),
        }
        book.remeasure_tail();
        if std::mem::take(&mut book.draft_refresh) {
            self.refresh_source_card_drafts();
        }
        cx.notify();
    }

    pub(super) fn finish_source_card_selection(
        &mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>,
    ) {
        if !self.source_cards_visible() {
            return;
        }
        let Some(book) = &mut self.source_cards.book else { return };
        let Some((key, start)) = book.selecting.take() else { return };
        let Some(index) = book.rows.iter().position(|row| row.key == key) else { return };
        let root = book.root.clone();
        let generation = book.generation();
        let workbench = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let selected = TextSelection::selected_text(window, cx);
            let region = format!("source-card-body-{index}").into();
            let within_unit = !TextSelection::quote_text(&region, window, cx).is_empty();
            let snapshot = TextSelection::snapshot(window, cx).filter(|snapshot| !snapshot.is_selecting());
            let _ = workbench.update(cx, |this, cx| {
                let Some(book) = this.source_cards.book.as_mut().filter(|book| {
                    book.root == root && book.generation() == generation
                }) else { return };
                let Some(row) = book.rows.get(index).filter(|row| row.key == key) else { return };
                let Some(body) = book.bodies.get(&key) else { return };
                let state = body.view.read(cx);
                let mut bounds = state.bounds();
                let mut popup_key = key;
                let mut math_bounds = None;
                let cross = snapshot.and_then(|snapshot| {
                    let anchor = snapshot.anchor().entity_id()?;
                    let cursor = snapshot.cursor().entity_id()?;
                    if anchor == cursor { return None; }
                    let row_for = |id| book.rows.iter().position(|row| {
                        book.bodies.get(&row.key).is_some_and(|body| {
                            body.view.read(cx).selection_participant_id() == id
                        })
                    });
                    row_for(anchor).zip(row_for(cursor))
                });
                let target = if let Some((anchor, cursor)) = cross {
                    let cursor_row = &book.rows[cursor];
                    popup_key = cursor_row.key.clone();
                    bounds = book.bodies[&popup_key].view.read(cx).bounds();
                    if selected.trim().is_empty() { return; }
                    (this.protocol >= SOURCE_CARD_SPAN_COMMENTS_PROTOCOL && book.can_anchor())
                        .then(|| book.anchor_span(anchor.min(cursor), anchor.max(cursor), cx)).flatten()
                } else {
                    let distance = position - start;
                    let click = distance.x.abs() <= px(3.) && distance.y.abs() <= px(3.);
                    let range = if let Some((region, range)) = state.selected_region(cx) {
                        math_bounds = Some(region);
                        Some(range)
                    } else if within_unit && !selected.trim().is_empty()
                        && selected.trim() == state.selected_text().trim()
                    {
                        state.selected_source_range()
                    } else if selected.is_empty() && click {
                        state.source_range_at(position).filter(|range| {
                            body.display.markdown.get(range.clone()).is_some_and(|source| {
                                let source = source.trim();
                                source.starts_with('$') && source.ends_with('$') && source.len() > 2
                            })
                        })
                    } else {
                        None
                    };
                    if range.is_none() && selected.trim().is_empty() { return; }
                    range.filter(|_| book.can_anchor())
                        .and_then(|range| body.display.tex_range(range))
                        .and_then(|range| book.anchor_part(row, range))
                        .filter(|(_, quote)| !quote.trim().is_empty())
                        .map(|(part, quote)| SourceCardAnchor {
                            location: SourceCardAnchorLocation::Single(part), quote: quote.to_owned(),
                        })
                };
                let mut offset = position - bounds.origin;
                if let Some(region) = math_bounds {
                    offset.x = region.right() + px(8.) - bounds.left();
                }
                offset.x = offset.x.clamp(px(0.), (bounds.size.width - px(180.)).max(px(0.)));
                offset.y = (offset.y - px(33.)).clamp(px(0.), (bounds.size.height - px(24.)).max(px(0.)));
                book.selection = Some((popup_key, Selection { target, offset }));
                cx.notify();
            });
        });
    }

    fn start_source_card_draft(&mut self, target: SourceCardAnchor, window: &mut Window, cx: &mut Context<Self>) {
        let Some(book) = &mut self.source_cards.book else { return };
        if !book.can_anchor() || book.draft_request.is_some() || book.editing.is_some() {
            return;
        }
        let reanchor = book.reanchor.take().zip(book.generation());
        book.selection = None;
        book.drafts_collapsed = false;
        book.remeasure_tail();
        if let Some((item, generation)) = reanchor {
            self.source_card_draft_request(SourceCardDraftOp::Reanchor {
                id: item.id, previous: item.anchor, generation, anchor: target,
            });
        } else {
            book.editing = Some(DraftEdit::Add(target));
            book.input.update(cx, |input, cx| input.clean(window, cx));
            book.input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn save_source_card_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(book) = &self.source_cards.book else { return };
        if composing(&book.input, window, cx) {
            return;
        }
        let text = book.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        let op = match &book.editing {
            Some(DraftEdit::Add(anchor)) if book.can_anchor() => {
                let Some(generation) = book.generation() else { return };
                SourceCardDraftOp::Add { generation, anchor: anchor.clone(), text }
            }
            Some(DraftEdit::Edit(item)) => SourceCardDraftOp::Edit {
                id: item.id.clone(), previous: item.text.clone(), text,
            },
            Some(DraftEdit::Add(_)) | None => return,
        };
        self.source_card_draft_request(op);
        cx.notify();
    }

    pub(super) fn manuscript_view_button(&self, edit: bool, cx: &Context<Self>) -> Button {
        let (id, label) = if edit {
            ("source-cards-hide", tr!("source-card-source-and-pdf"))
        } else {
            ("source-cards-show", tr!("source-card-view"))
        };
        Button::new(id).ghost().xsmall().compact().flex_none().label(label)
            .on_click(cx.listener(move |this, _, window, cx| this.show_source_cards(!edit, window, cx)))
    }

    fn render_manuscript_edit_header(&self, cx: &mut Context<Self>) -> Option<gpui_kit::Stateful<gpui_kit::Div>> {
        let root = self.source_cards.early_preview.as_deref().or_else(|| self.visible_manuscript_root())?;
        let manuscript = crate::materials::Material::tex(root);
        Some(gpui_pdf::pane_header(self.appearance.pdf_style.get())
            .id("manuscript-edit-header")
            .occlude()
            .when(self.tex_document().is_some() && self.source_cards.book.as_ref().is_none_or(|book| book.disk_preview.is_none()),
                |header| header.child(self.manuscript_view_button(true, cx)))
            .child(self.file_header_name(root, "manuscript-edit-name", manuscript.name().to_owned()).flex_1())
            .child(self.file_header_menu(root, cx))
            .when(self.source_cards.book.as_ref().is_some_and(|book| book.resources.stale_numbers), |header| {
                header.child(div().id("source-card-stale-numbers").flex_none().text_xs()
                    .text_color(cx.theme().muted_foreground).child(tr!("source-card-stale-numbers")))
            })
            .children(self.render_source_card_status(cx).map(|status| {
                div().min_w_0().max_w(px(320.)).child(status)
            })))
    }

    fn render_source_card_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let book = self.source_cards.book.as_ref()?;
        let diagnostic = book.summary.as_ref().and_then(|summary| {
            if summary.diagnostics > 0 { Some(SourceCardsList::Diagnostics) }
            else if summary.blocked > 0 { Some(SourceCardsList::Blocked) }
            else if summary.missing > 0 { Some(SourceCardsList::Missing) }
            else { None }
        });
        let issue = book.issue.as_ref();
        let message = if issue.is_some() {
            if book.rows.is_empty() { tr!("source-card-view-unavailable") } else { tr!("source-card-stale") }
        } else if matches!(book.disk_preview, Some(DiskPreview::Changed | DiskPreview::Replacing)) {
            tr!("source-card-stale")
        } else if book.disk_preview.is_some() {
            tr!("source-card-checking-cache")
        } else if self.source.active_path().is_some_and(|path| self.source.material_dirty(path)) {
            tr!("source-card-unsaved")
        } else if diagnostic.is_some() {
            tr!("source-card-problem")
        } else {
            return None;
        };
        let has_details = issue.map_or(book.disk_preview.is_none() && diagnostic.is_some(), |issue| {
            !issue.message.is_empty() || !issue.diagnostics.is_empty()
        });
        Some(h_flex().id("source-card-status").min_w_0().gap_1().text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().truncate().child(message))
            .when(issue.is_some(), |line| line.child(
                Button::new("source-card-retry").ghost().xsmall().label(tr!("source-card-retry"))
                    .on_click(cx.listener(|this, _, _, cx| this.retry_source_cards(cx))),
            ))
            .when(has_details, |line| line.child(
                Button::new("source-card-details").ghost().xsmall().label(tr!("source-card-details-open"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(book) = &mut this.source_cards.book else { return };
                        if book.issue.is_some() {
                            book.failure_details = !book.failure_details;
                        } else if book.details.take().is_none() {
                            if let Some(list) = diagnostic {
                                this.open_source_card_details(list);
                            }
                        }
                        cx.notify();
                    })),
            )).into_any_element())
    }

    pub(super) fn render_source_cards(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let pane = v_flex().id("source-cards-pane").size_full().min_h_0().min_w_0()
            .children(self.render_manuscript_edit_header(cx));
        let Some(book) = &self.source_cards.book else { return pane.into_any_element() };
        let overlay = book.editing.is_some() || !book.drafts.is_empty() || book.draft_issue.is_some();
        let window_height = window.viewport_size().height - gpui_kit::component::TITLE_BAR_HEIGHT - gpui_pdf::PANE_HEADER_HEIGHT;
        let composer_height = if self.input.read(cx).focus_handle(cx).is_focused(window) {
            window_height * 0.42
        } else {
            px(47.)
        };
        let overlay_height = (window_height - composer_height - px(24.)).max(px(0.)).min(px(400.));
        let tail = if overlay && !book.drafts_collapsed { overlay_height + px(16.) } else { px(48.) };
        let root = book.root.clone();
        let entity = cx.entity();
        let reader = list(book.list.clone(), move |index, window, cx| {
            let missing = entity.read(cx).source_cards.book.as_ref().filter(|book| book.root == root)
                .and_then(|book| book.rows.get(index).filter(|row| !book.has_current_body(&row.key)))
                .map(|row| row.key.clone());
            if let Some(key) = missing {
                let (entity, root) = (entity.downgrade(), root.clone());
                window.defer(cx, move |_, cx| {
                    let _ = entity.update(cx, |this, _| this.request_source_card_body(&root, &key, index));
                });
            }
            let this = entity.read(cx);
            if let Some((book, row)) = this.source_cards.book.as_ref().filter(|book| book.root == root)
                .and_then(|book| book.rows.get(index).map(|row| (book, row)))
            {
                let ranges = book.comment_ranges(index, row);
                let highlights = book.bodies.get(&row.key).map(|body| {
                    let color = cx.theme().link.alpha(0.18);
                    let highlights = ranges.iter().filter_map(|range| {
                        Some((body.display.markdown_range(range.start..range.end)?, color))
                    }).collect();
                    (body.view.clone(), highlights)
                });
                let card = this.render_source_card_row(book, row, index, !ranges.is_empty(), &entity, cx);
                let card = if index == 0 && book.title.is_some() {
                    v_flex().min_w_0().w_full()
                        .children(this.render_source_title(book, cx)).child(card).into_any_element()
                } else {
                    card
                };
                if let Some((view, highlights)) = highlights {
                    TextViewState::set_source_highlights(&view, highlights, cx);
                }
                return card;
            }
            div().h(tail).into_any_element()
        }).with_height_estimates(0, move |_, _| px(CARD_HEIGHT_ESTIMATE));
        let mut scroll = ScrollBounce::new("source-cards-scroll", &book.list, reader.size_full());
        if book.view_sync.edit_jump.is_some() {
            let owner = cx.weak_entity();
            let root = book.root.clone();
            scroll = scroll.on_scroll(move |_, cx| {
                let _ = owner.update(cx, |this, _| {
                    if let Some(book) = this.source_cards.book.as_mut().filter(|book| book.root == root) {
                        book.view_sync.edit_jump = None;
                    }
                });
            });
        }
        let owner = cx.weak_entity();
        let gesture_capture = gpui_kit::canvas(|bounds, _, _| bounds, move |_, bounds, window, _| {
            let owner = owner.clone();
            window.on_mouse_event(move |event: &gpui_kit::LongPressEvent, phase, window, cx| {
                if !phase.capture() { return; }
                match event.phase {
                    gpui_kit::TouchPhase::Started if bounds.contains(&event.start_position)
                        && TextSelection::is_selectable_at(event.start_position, window, cx) => {
                        let _ = owner.update(cx, |this, cx| {
                            if let Some(book) = &mut this.source_cards.book {
                                let key = book.rows.iter().find_map(|row| {
                                    let body = book.bodies.get(&row.key)?;
                                    body.view.read(cx).bounds().contains(&event.start_position).then(|| row.key.clone())
                                });
                                book.selecting = key.map(|key| (key, event.start_position));
                                book.selection = None;
                            }
                        });
                    }
                    gpui_kit::TouchPhase::Ended => {
                        let _ = owner.update(cx, |this, cx| this.finish_source_card_selection(event.position, window, cx));
                    }
                    gpui_kit::TouchPhase::Cancelled => {
                        let _ = owner.update(cx, |this, _| {
                            if let Some(book) = &mut this.source_cards.book { book.selecting = None; }
                        });
                    }
                    _ => {}
                }
            });
        }).absolute().inset_0().size_full();
        let list_section = div().id("source-cards-viewport").size_full().relative().min_h_0()
            .child(gesture_capture)
            .track_focus(&self.paper_focus).tab_index(0)
            .when(book.view_sync.edit_jump.is_some(), |viewport| {
                let owner = cx.weak_entity();
                let root = book.root.clone();
                viewport.on_prepaint(move |_, window, _| {
                    let (owner, root) = (owner.clone(), root.clone());
                    window.on_next_frame(move |_, cx| {
                        let _ = owner.update(cx, |this, cx| this.finish_edit_center(&root, cx));
                    });
                })
            })
            .on_key_down(cx.listener(|this, event: &gpui_kit::KeyDownEvent, window, cx| {
                let Some(book) = &this.source_cards.book else { return };
                // Let the platform deliver text (including Space) to the focused editor.
                if book.input.read(cx).focus_handle(cx).is_focused(window)
                    || this.comment_input.read(cx).focus_handle(cx).is_focused(window)
                    || this.input.read(cx).focus_handle(cx).is_focused(window)
                {
                    return;
                }
                if scroll_list_by_key(&book.list, &event.keystroke, window) {
                    if let Some(book) = &mut this.source_cards.book {
                        book.view_sync.edit_jump = None;
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(scroll)
            .vertical_scrollbar(&book.list)
            .children(book.issue.as_ref().filter(|_| book.rows.is_empty()).map(|issue| {
                let reason = issue.message.lines().find(|line| !line.trim().is_empty())
                    .unwrap_or_else(|| tr!("source-card-view-unavailable"));
                v_flex().id("source-card-error-empty").absolute().inset_0()
                    .p_4().gap_2().text_sm().text_color(theme.muted_foreground)
                    .child(div().child(reason.to_owned()))
                    .when(self.tex_document().is_some(), |notice| {
                        notice.child(div().child(tr!("source-card-open-source-hint")))
                    })
            }))
            .when(book.ready && book.rows.is_empty() && book.issue.is_none(), |pane| pane.child(div().absolute().inset_0()
                .p_4().text_color(theme.muted_foreground).child(tr!("source-card-empty"))))
            .children(book.details.as_ref().filter(|_| !book.failure_details)
                .map(|details| self.render_source_card_details(details, cx)))
            .children(book.issue.as_ref().filter(|_| book.failure_details).map(|issue| {
                v_flex().id("source-card-failure-details").absolute().right_3().top_2().occlude()
                    .w_full().max_w(px(470.)).min_h_0().max_h(px(180.)).overflow_y_scroll()
                    .bg(theme.background).border_1().border_color(theme.border).rounded_lg().shadow_lg()
                    .px_4().py_2().gap_2().text_sm()
                    .children((!issue.message.is_empty()).then(|| div().child(issue.message.clone())))
                    .children(issue.diagnostics.iter().enumerate().map(|(index, diagnostic)| {
                        div().id(("source-card-failure-diagnostic", index))
                            .child(source_card_diagnostic_label(diagnostic))
                    }))
            }))
            .children((book.rows.is_empty() && !book.ready && book.issue.is_none()).then(|| {
                div().absolute().top_3().left_4().text_color(theme.muted_foreground)
                    .child(tr!("source-card-loading"))
            }))
            .children(overlay.then(|| h_flex().absolute().left_3().right_3().bottom_3().justify_end()
                .child(self.render_source_draft_stack(book, overlay_height, cx))))
            .text_selection_region(self.reader_selection_scope);
        pane.child(div().flex_1().min_h_0().child(list_section)).into_any_element()
    }

    pub(super) fn render_workspace_manuscript_preview(
        &self, cards: &SourceCards, root: &str, cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let book = cards.workspace_book(root)?;
        // Reuse the visible rows and their offsets without scrolling or
        // fetching bodies on behalf of a workspace the server has not selected.
        let rows: Vec<_> = book.workspace_preview_rows().map(|(index, top, row, body)| {
            let card = div().w_full().flex().justify_center().px_3()
                .child(self.source_card_row_layout(book, row, index)
                    .child(self.render_source_card_text(index, body, false, cx)));
            let row = v_flex().w_full()
                .children((index == 0).then(|| self.render_source_title(book, cx)).flatten())
                .child(card);
            div().absolute().top(top).w_full().child(row)
        }).collect();
        if rows.is_empty() { return None; }
        let manuscript = crate::materials::Material::tex(root);
        let header = gpui_pdf::pane_header(self.appearance.pdf_style.get())
            .child(self.manuscript_view_button(true, cx).disabled(true))
            .child(div().flex_1().min_w_0().truncate().child(manuscript.name().to_owned()))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(tr!("workbench-loading")));
        Some(v_flex().id("workspace-manuscript-preview").size_full().min_h_0()
            .child(header)
            .child(div().relative().flex_1().min_h_0().w_full().overflow_hidden().children(rows)
                .child(div().absolute().inset_0().occlude()))
            .into_any_element())
    }

    fn source_card_row_layout(&self, book: &Book, row: &SourceCardIndex, index: usize) -> gpui_kit::Div {
        div().relative().w_full().max_w(px(MANUSCRIPT_WIDTH)).min_w_0().px_4()
            .when(index == 0 && book.title.is_none(), |row| row.pt_6())
            .when(row.kind == SourceCardKind::Heading && index != 0, |row| row.pt_3())
            .when(row.kind == SourceCardKind::Figure, |row| row.pt_2())
            .pb_2()
    }

    fn render_source_card_text(
        &self, index: usize, body: &Body, selectable: bool, cx: &App,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        self.appearance.style_manuscript(div().relative().w_full().min_w_0())
            .id(format!("source-card-body-{index}"))
            .child(crate::paper::manuscript_text(TextView::new(&body.view), None, cx).selectable(selectable))
    }

    fn render_source_title(&self, book: &Book, cx: &App) -> Option<AnyElement> {
        let title = book.title.as_ref()?;
        let title_size = px(self.appearance.settings.paper_font_size * 1.75);
        let title = crate::paper::manuscript_text(TextView::new(title), Some(title_size), cx);
        Some(div().id("source-card-title").w_full().flex().justify_center().px_3()
            .child(self.appearance.style_manuscript(div().w_full().max_w(px(MANUSCRIPT_WIDTH)).min_w_0())
                .px_4().pt_7().pb_5().text_center().child(title))
            .into_any_element())
    }

    fn render_source_card_row(
        &self, book: &Book, row: &SourceCardIndex, index: usize, has_comment: bool,
        entity: &Entity<Self>, cx: &App,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let body = book.bodies.get(&row.key);
        if body.is_some_and(|body| body.display.markdown.trim().is_empty()) {
            return div().into_any_element();
        }
        let mut labels = [
            (SourceCardStatus::Blocked, tr!("source-card-review")),
            (SourceCardStatus::Deleted, tr!("source-card-deleted")),
            (SourceCardStatus::MergeRetired, tr!("source-card-merged")),
            (SourceCardStatus::MergeSurvivor, tr!("source-card-merged")),
            (SourceCardStatus::SplitParent, tr!("source-card-split")),
            (SourceCardStatus::SplitChild, tr!("source-card-split")),
            (SourceCardStatus::Changed, tr!("source-card-changed")),
            (SourceCardStatus::Moved, tr!("source-card-moved")),
            (SourceCardStatus::Added, tr!("source-card-added")),
        ].into_iter().filter(|(status, _)| row.statuses.contains(status)).map(|(_, label)| label).collect::<Vec<_>>();
        labels.dedup();
        if book.summary.as_ref().is_some_and(|summary| summary.initial_additions) {
            labels.retain(|label| *label != tr!("source-card-added"));
        }
        if row.id.is_none() && !row.statuses.contains(&SourceCardStatus::Added)
            && labels.first().copied() != Some(tr!("source-card-review"))
        {
            labels.insert(0, tr!("source-card-review"));
        }
        if body.is_some_and(|body| body.raw) {
            labels.push(tr!("source-card-raw"));
        }
        let status = (!labels.is_empty()).then(|| {
            let label = labels.join(" · ");
            div().id("source-card-status-mark").absolute().left_0().top_1().bottom_1()
                .w_3().flex().justify_center()
                .child(div().w(px(2.)).h_full().bg(theme.muted_foreground.alpha(0.55)))
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        });
        let content = if let Some(body) = body {
            let entity = entity.clone();
            let key = row.key.clone();
            let target = book.selection.as_ref().filter(|(key, _)| *key == row.key);
            let mut content = self.render_source_card_text(index, body, true, cx)
                .capture_any_mouse_down({
                    let entity = entity.clone();
                    move |event, window, cx| {
                        if event.button == MouseButton::Left {
                            let selectable = TextSelection::is_selectable_at(event.position, window, cx);
                            entity.update(cx, |this, cx| {
                                if let Some(book) = &mut this.source_cards.book {
                                    if book.selection.is_some() && !selectable { return; }
                                    book.selecting = Some((key.clone(), event.position));
                                    book.selection = None;
                                }
                                cx.notify();
                            });
                        }
                    }
                });
            if self.workspaces.switch_timing.as_ref().is_some_and(|timing| timing.awaiting_body()) {
                let owner = entity.downgrade();
                content = content.on_prepaint(move |_, _, cx| {
                    if let Some(owner) = owner.upgrade() {
                        if let Some(timing) = &owner.read(cx).workspaces.switch_timing {
                            timing.body();
                        }
                    }
                });
            }
            if let Some((_, selection)) = target {
                let dismiss = entity.clone();
                let popup = h_flex().id("source-card-selection").absolute().left(selection.offset.x).top(selection.offset.y)
                    .occlude().shadow_md().rounded_md().bg(theme.background)
                    .on_mouse_down_out(move |_, _, cx| dismiss.update(cx, |this, cx| {
                        if let Some(book) = &mut this.source_cards.book {
                            book.selection = None;
                        }
                        cx.notify();
                    }));
                let popup = if let Some(anchor) = selection.target.clone().filter(|_| book.can_anchor() && self.protocol >= SOURCE_CARD_COMMENTS_PROTOCOL) {
                    let label = if book.reanchor.is_some() { tr!("source-card-use-selection") } else { tr!("source-card-comment") };
                    popup.child(Button::new("source-card-comment").primary().label(label)
                        .on_click(move |_, window, cx| {
                            entity.update(cx, |this, cx| this.start_source_card_draft(anchor.clone(), window, cx));
                        }))
                } else {
                    popup.child(div().p_2().text_xs().child(tr!("source-card-selection-unavailable")))
                };
                content = content.child(popup);
            }
            content.into_any_element()
        } else {
            div().min_h(px(45.)).text_sm().text_color(theme.muted_foreground)
                .child(if book.failed_bodies.contains(&row.key) { tr!("source-card-load-error") } else { tr!("source-card-loading") })
                .into_any_element()
        };
        div().w_full().flex().justify_center().px_3()
            .child(self.source_card_row_layout(book, row, index).id(format!("source-card-{index}"))
                .child(content).children(status)
                .when(has_comment, |row| row.child(
                    div().id(format!("source-card-comment-mark-{index}"))
                        .absolute().right_1().top_1().bottom_2().w(px(2.))
                        .rounded_sm().bg(theme.link.alpha(0.55)),
                )))
            .into_any_element()
    }
}

pub(super) fn source_cards_available(protocol: u32) -> bool {
    protocol >= SOURCE_CARDS_PROTOCOL
}


impl Workbench {
    fn render_source_draft_quote(
        &self, book: &Book, anchor: &SourceCardAnchor, cx: &App,
    ) -> impl IntoElement {
        let math = (|| {
            let [part] = anchor.parts() else { return None };
            let row = book.rows.iter().find(|row| {
                row.id.as_ref() == Some(&part.unit) && row.revision == part.revision
            })?;
            let display = &book.bodies.get(&row.key)?.display;
            display.math_quote(part.range.start..part.range.end)
        })();
        let quote = div().text_sm().text_color(cx.theme().muted_foreground);
        if let Some(math) = math {
            quote.child(crate::paper::paper_text(TextView::markdown("source-card-draft-quote", math), cx))
        } else {
            quote.child(fuzukue_view::truncate(&anchor.quote, 160))
        }
    }

    fn render_source_draft_stack(&self, book: &Book, height: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let title = tr!("source-card-drafts", count = book.drafts.len() as i64);
        let busy = book.draft_request.is_some();
        let has_thread = !book.thread.is_empty();
        let controls = h_flex().justify_between().gap_1().w_full().flex_none()
            .child(Button::new("source-card-toggle-drafts").ghost().label(title)
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(book) = &mut this.source_cards.book {
                        book.drafts_collapsed = !book.drafts_collapsed;
                        book.remeasure_tail();
                    }
                    cx.notify();
                })))
            .children(self.threads.iter().find(|thread| thread.id == book.thread)
                .filter(|thread| !thread.title.is_empty() && !book.drafts_collapsed)
                .map(|thread| div().text_xs().truncate().text_color(theme.muted_foreground)
                    .child(tr!("source-card-destination", thread = thread.title.as_str()))));
        let pane = v_flex().id("source-card-drafts").occlude()
            .w(px(360.)).max_w_full().max_h(height).overflow_hidden().gap_1().p_2()
            .shadow_lg().border_1().border_color(theme.border).rounded_lg().bg(theme.background)
            .child(controls);
        if book.drafts_collapsed {
            return pane.into_any_element();
        }
        let mut content = v_flex().id("source-card-draft-scroll").w_full().min_h_0().gap_2()
            .overflow_y_scroll().track_scroll(&book.draft_scroll);
        if let Some(edit) = &book.editing {
            let anchor = match edit {
                DraftEdit::Add(anchor) => anchor,
                DraftEdit::Edit(item) => &item.anchor,
            };
            content = content.child(v_flex().id("source-card-draft-editor").w_full().gap_1()
                .child(self.render_source_draft_quote(book, anchor, cx))
                .child(Textarea::new(&book.input).aria_label(tr!("workbench-write-a-comment"))));
        }
        if let Some(issue) = book.draft_issue {
            let message = match issue {
                SourceCardDraftIssue::Unavailable => tr!("source-card-drafts-unavailable"),
                SourceCardDraftIssue::Stale => tr!("source-card-draft-stale"),
                SourceCardDraftIssue::Invalid => tr!("source-card-draft-invalid"),
                SourceCardDraftIssue::NoThread => tr!("source-card-no-thread"),
                SourceCardDraftIssue::Conflict => tr!("source-card-draft-conflict"),
                SourceCardDraftIssue::Storage => tr!("source-card-draft-storage"),
                SourceCardDraftIssue::Send => tr!("source-card-draft-send-error"),
            };
            content = content.child(h_flex().justify_between().gap_1()
                .child(div().text_sm().text_color(theme.danger).child(message))
                .child(Button::new("source-card-drafts-reload").ghost().label(tr!("source-card-retry"))
                    .disabled(busy).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_source_card_drafts();
                        cx.notify();
                    }))));
        } else if !has_thread {
            content = content.child(div().text_xs().text_color(theme.muted_foreground).child(tr!("source-card-no-thread")));
        }
        if book.reanchor.is_some() {
            content = content.child(h_flex().justify_between().gap_1()
                .child(div().text_xs().child(tr!("source-card-reanchor-hint")))
                .child(Button::new("source-card-reanchor-cancel").ghost().label(tr!("source-card-cancel"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(book) = &mut this.source_cards.book {
                            book.reanchor = None;
                        }
                        cx.notify();
                    }))));
        }
        let locked = busy || book.editing.is_some();
        for item in &book.drafts {
            let edit = item.clone();
            let remove = item.clone();
            let reanchor = item.clone();
            let status = match item.status {
                SourceCardAnchorStatus::Current => None,
                SourceCardAnchorStatus::NeedsCheck => Some(tr!("source-card-anchor-check")),
                SourceCardAnchorStatus::Orphan => Some(tr!("source-card-anchor-orphan")),
            };
            content = content.child(v_flex().id(format!("source-card-draft-{}", item.id)).w_full()
                .border_t_1().border_color(theme.border).pt_2().gap_1()
                .children(status.map(|status| div().text_xs().text_color(theme.danger).child(status)))
                .child(self.render_source_draft_quote(book, &item.anchor, cx))
                .child(div().text_sm().child(item.text.clone()))
                .child(h_flex().gap_1().flex_wrap()
                    .child(Button::new(format!("source-card-edit-{}", item.id)).ghost().xsmall().label(tr!("source-card-edit"))
                        .disabled(locked).on_click(cx.listener(move |this, _, window, cx| {
                            let Some(book) = &mut this.source_cards.book else { return };
                            book.editing = Some(DraftEdit::Edit(edit.clone()));
                            book.reanchor = None;
                            book.input.update(cx, |input, cx| input.set_value(&edit.text, window, cx));
                            book.input.read(cx).focus_handle(cx).focus(window, cx);
                            cx.notify();
                        })))
                    .child(Button::new(format!("source-card-delete-{}", item.id)).ghost().xsmall().label(tr!("source-card-delete"))
                        .disabled(locked).on_click(cx.listener(move |this, _, _, cx| {
                            this.source_card_draft_request(SourceCardDraftOp::Delete { id: remove.id.clone(), previous: remove.text.clone() });
                            cx.notify();
                        })))
                    .when(status.is_some(), |row| row.child(
                        Button::new(format!("source-card-reanchor-{}", item.id)).ghost().xsmall().label(tr!("source-card-reanchor"))
                            .disabled(locked).on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(book) = &mut this.source_cards.book {
                                    book.reanchor = Some(reanchor.clone());
                                    book.selection = None;
                                }
                                cx.notify();
                            })),
                    ))));
        }
        let footer = if book.editing.is_some() {
            h_flex().justify_end().gap_1().flex_none()
                .child(Button::new("source-card-cancel").ghost().label(tr!("source-card-cancel"))
                    .disabled(busy).on_click(cx.listener(|this, _, window, cx| {
                        if let Some(book) = &mut this.source_cards.book {
                            book.editing = None;
                            book.remeasure_tail();
                            book.input.update(cx, |input, cx| input.clean(window, cx));
                        }
                        cx.notify();
                    })))
                .child(Button::new("source-card-save-draft").primary().label(tr!("source-card-save"))
                    .disabled(busy).on_click(cx.listener(|this, _, window, cx| this.save_source_card_draft(window, cx))))
                .into_any_element()
        } else {
            Button::new("source-card-send").primary().label(tr!("source-card-send")).w_full().flex_none()
                .disabled(busy || !has_thread || book.drafts.is_empty())
                .on_click(cx.listener(|this, _, _, cx| {
                    let Some(book) = &this.source_cards.book else { return };
                    let expected = book.drafts.clone();
                    this.source_card_draft_request(SourceCardDraftOp::Send { expected });
                    cx.notify();
                })).into_any_element()
        };
        pane.child(div().relative().w_full().min_h_0().flex_1().overflow_hidden().child(content)
            .vertical_scrollbar(&book.draft_scroll)).child(footer).into_any_element()
    }
}


fn source_card_diagnostic_label(row: &fuzukue_proto::SourceCardDiagnostic) -> String {
    let message = if row.message.is_empty() {
        match row.kind {
            SourceCardDiagnosticKind::Io => tr!("source-card-diagnostic-io"),
            SourceCardDiagnosticKind::InvalidUtf8 => tr!("source-card-diagnostic-utf8"),
            SourceCardDiagnosticKind::InvalidInput => tr!("source-card-diagnostic-input"),
            SourceCardDiagnosticKind::InputCycle => tr!("source-card-diagnostic-cycle"),
            SourceCardDiagnosticKind::Incomplete => tr!("source-card-diagnostic-incomplete"),
            SourceCardDiagnosticKind::Unsupported => tr!("source-card-raw"),
            SourceCardDiagnosticKind::SkippedLatexdiff => tr!("source-card-diagnostic-latexdiff"),
            SourceCardDiagnosticKind::Limit => tr!("source-card-diagnostic-limit"),
        }
    } else {
        &row.message
    };
    format!("{} · {message}", row.span.path)
}

impl Details {
    fn push(&mut self, page: &SourceCardsPage) {
        match &page.rows {
            SourceCardsRows::Missing(rows) => {
                self.items.extend(rows.iter().map(|row| format!("{} · {}", row.id, row.text)));
            }
            SourceCardsRows::Blocked(rows) => {
                self.items.extend(rows.iter().map(|row| {
                    let retained = row.retained.join(", ");
                    let observed = row.observed.iter().map(|unit| unit.text.as_str()).collect::<Vec<_>>().join("\n");
                    if retained.is_empty() { observed } else { format!("{retained}\n{observed}") }
                }));
            }
            SourceCardsRows::Diagnostics(rows) => {
                self.items.extend(rows.iter().map(source_card_diagnostic_label));
            }
            _ => return,
        }
        self.next = page.next;
    }
}

impl Workbench {
    fn open_source_card_details(&mut self, list: SourceCardsList) {
        let Some(book) = &mut self.source_cards.book else { return };
        if book.disk_preview.is_some() {
            return;
        }
        book.details = Some(Details { list, items: Vec::new(), next: None, scroll: ScrollHandle::new() });
        self.load_source_cards_page(list, 0);
    }

    fn render_source_card_details(&self, details: &Details, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let mut rows = v_flex().id("source-card-details-rows").max_h(px(210.)).min_h_0()
            .overflow_y_scroll().track_scroll(&details.scroll).vertical_scrollbar(&details.scroll)
            .pr_2().gap_2().text_sm().children(details.items.iter().map(|line| {
                div().flex_none().border_b_1().border_color(theme.border).pb_2().child(line.clone())
            }));
        if let Some(offset) = details.next {
            let list = details.list;
            rows = rows.child(Button::new("source-card-details-more").ghost().label(tr!("source-card-more"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let Some(book) = &mut this.source_cards.book else { return };
                    if let Some(details) = &mut book.details {
                        details.next = None;
                    }
                    this.load_source_cards_page(list, offset);
                    cx.notify();
                })));
        }
        let bar = h_flex().flex_none().gap_1().flex_wrap()
            .children([
                ("source-card-details-missing", tr!("source-card-missing-items"), SourceCardsList::Missing),
                ("source-card-details-blocked", tr!("source-card-blocked-items"), SourceCardsList::Blocked),
                ("source-card-details-diagnostics", tr!("source-card-diagnostics"), SourceCardsList::Diagnostics),
            ].map(|(id, label, list)| {
                Button::new(id).ghost().label(label).selected(details.list == list)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_source_card_details(list);
                        cx.notify();
                    }))
            }))
            .child(Button::new("source-card-details-close").ghost().label(tr!("source-card-close"))
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(book) = &mut this.source_cards.book {
                        book.details = None;
                    }
                    cx.notify();
                })));
        h_flex().absolute().left_3().right_3().top_2().bottom_2().items_start().justify_end()
            .child(v_flex().id("source-card-details-panel").occlude().w_full().max_w(px(470.)).max_h_full().gap_2()
                .bg(theme.background).border_1().border_color(theme.border).rounded_lg().shadow_lg().p_2()
                .child(bar).child(rows))
            .into_any_element()
    }
}


#[cfg(all(target_os = "linux", feature = "headless-shot"))]
impl Workbench {
    #[cfg(test)]
    pub(super) fn prepare_source_card_key_test(
        &mut self, root: &str, window: &mut Window, cx: &mut Context<Self>,
    ) -> ListState {
        let mut book = Book::new(root.to_owned(), self.active.clone(), None, window, cx);
        book.ready = true;
        book.summary = Some(SourceCardsSummary {
            generation: 1, units: 32, pending_count: 0, initial_additions: false,
            missing: 0, blocked: 0, diagnostics: 0, delta_from: None, delta_count: 0,
            details_changed: Default::default(), math_macros: None, resources: None,
        });
        let text = "A synthetic passage for keyboard navigation.";
        let rows = (0..32).map(|index| {
            let key = format!("passage-{index}");
            Arc::new(SourceCardIndex {
                id: Some(key.clone()), key, kind: SourceCardKind::Paragraph, section_path: vec![],
                statuses: vec![], entry_key: None, content_hash: String::new(), bytes: text.len(),
                revision: "revision".into(), first_span: None, extra_spans: Vec::new(), numbers: Default::default(),
            })
        }).collect();
        book.replace_rows(rows);
        for (index, row) in book.rows.clone().iter().enumerate() {
            book.set_body(index, Arc::new(SourceCardBody {
                key: row.key.clone(), text: text.to_owned(), spans: vec![],
            }), cx);
        }
        let anchor = SourceCardAnchor {
            location: SourceCardAnchorLocation::Single(SourceCardAnchorPart {
                unit: book.rows[0].key.clone(), revision: "revision".into(),
                range: SourceRange { start: 0, end: text.len() },
            }),
            quote: text.to_owned(),
        };
        let list = book.list.clone();
        self.set_manuscript_cards_selected(root.to_owned(), true, cx);
        self.source_cards.book = Some(book);
        self.start_source_card_draft(anchor, window, cx);
        list
    }

    #[cfg(test)]
    pub(super) fn prepare_source_card_selection_test(&mut self, root: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_source_card_key_test(root, window, cx);
        let book = self.source_cards.book.as_mut().unwrap();
        book.editing = None;
        book.remeasure_tail();
        cx.notify();
    }

    #[cfg(test)]
    pub(super) fn source_card_selection_test_result(&self) -> Option<Option<SourceCardAnchor>> {
        self.source_cards.book.as_ref()?.selection.as_ref().map(|(_, selection)| selection.target.clone())
    }

    pub(super) fn source_card_shot_body(&self, row: usize) -> Option<&str> {
        if !self.source_cards_visible() { return None; }
        let book = self.source_cards.book.as_ref()?;
        let row = book.rows.get(row)?;
        Some(book.bodies.get(&row.key)?.source.text.as_str())
    }

    pub(super) fn source_card_shot_drafts(&self) -> Option<&[SourceCardDraft]> {
        Some(&self.source_cards.book.as_ref()?.drafts)
    }

    pub(super) fn source_card_shot_counts(&self, window: &Window) -> (usize, usize, Option<usize>) {
        let Some(book) = self.source_cards.book.as_ref() else { return (0, 0, None) };
        let frame = book.list.frame_stats();
        let first = frame.first_painted.and_then(|start| {
            (start..start + frame.painted).find(|index| {
                window.shot_element_bounds(&format!("source-card-body-{index}")).is_some()
            })
        });
        (book.rows.len(), book.bodies.len(), first)
    }
}

#[cfg(all(test, target_os = "linux", feature = "headless-shot"))]
mod cache_tests;
