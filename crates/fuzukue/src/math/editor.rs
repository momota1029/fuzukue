//! Sudare formulas projected over the editors' original TeX or Markdown bytes.
use std::{
    cell::{OnceCell, RefCell},
    collections::{HashMap, VecDeque},
    ops::Range,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

use gpui_kit::{
    base::input::{
        InputBaseState, InputModeKind, Rope, RopeExt as _, SourceProjection, SourceSpan,
        SourceSpanCommand, SourceSpanEditor, SourceSpanProvider, SourceViewport,
    },
    component::{
        input::{EditorState, TextareaState},
        ActiveTheme as _,
    },
    fill, point, px, size, App, Bounds, Context, Entity, FontStyle, FontWeight, HighlightStyle,
    Pixels, StrikethroughStyle, UnderlineStyle, Window,
};
use sudare_math::core::{
    self as sudare_core, FileProvider, Limits, MathEditor, MathKind, MathMotion, Node, NodeKind,
    OpaqueReason, Snapshot, SourceRange,
};
#[cfg(test)]
use sudare_math::MeasureText;
use sudare_math::{
    layout_with, parse_document_node_with, parse_range_with, source_caret_rect,
    source_selection_rects, BoxNode,
};

use super::render::{glyphs::{Formula, HostTextMeasure}, text_size, FormulaCache};
#[cfg(test)]
use sudare_math::core::SourceEdit;

mod index;
use index::{DocumentIndex, IndexCache};

use crate::{
    appearance::UiTypography,
    conn::HttpTarget,
    markdown_editor::{Markdown, Style},
    materials::relative_path,
    Workbench,
};

pub(crate) fn supports(language: &str) -> bool {
    matches!(language, "tex" | "markdown")
}

struct PaperFiles {
    http: HttpTarget,
    editor_route: bool,
    candidates: Vec<String>,
    open: HashMap<String, String>,
    reads: RefCell<HashMap<String, Option<String>>>,
}

impl FileProvider for PaperFiles {
    fn read(&self, path: &str) -> Option<String> {
        if relative_path(path).as_deref() != Some(path) {
            return None;
        }
        if let Some(text) = self.open.get(path) {
            return Some(text.clone());
        }
        self.reads
            .borrow_mut()
            .entry(path.to_owned())
            .or_insert_with(|| {
                self.http.fetch_preamble_file(
                    path,
                    self.editor_route,
                    Limits::default().max_file_bytes,
                )
            })
            .clone()
    }

    fn tex_files(&self) -> Vec<String> {
        self.candidates.clone()
    }
}

impl Workbench {
    pub(crate) fn install_editor_math(
        &self,
        editor: &Entity<EditorState>,
        language: &'static str,
        path: &str,
        document: &str,
        prefix: &str,
        use_card_macros: bool,
        cx: &mut Context<Self>,
    ) {
        if !supports(language) {
            return;
        }
        let fallback = if use_card_macros {
            card_macros(&self.doc_math_macros)
        } else {
            String::new()
        };
        let prelude = Rc::new(RefCell::new(fallback.clone()));
        let link_tx = self.link_tx.clone();
        let workbench = cx.weak_entity();
        let span_provider = editor.update(cx, |state, cx| {
            let span_provider = provider(language, prelude.clone(), cx);
            state.set_source_span_provider(span_provider.clone(), cx);
            if language == "markdown" {
                state.set_source_link_handler(Rc::new(move |url, _, cx| {
                    let workspace = workbench
                        .upgrade()
                        .and_then(|workbench| workbench.read(cx).workspaces.active.clone());
                    crate::route_markdown_link(url, workspace, &link_tx, cx);
                }));
            }
            span_provider
        });
        if relative_path(path).as_deref() != Some(path) {
            return;
        }

        let open = self.source.math_buffers(cx);
        let known_root = self.source.tex.document(path).map(|doc| doc.root.as_str());
        let mut candidates: Vec<_> = known_root
            .into_iter()
            .chain(
                self.manuscript_entries()
                    .filter(|entry| entry.deck == self.deck)
                    .map(|entry| entry.tex.as_str()),
            )
            .chain(open.keys().map(String::as_str))
            .chain(
                self.cards
                    .iter()
                    .flat_map(|card| card.tex.iter().map(String::as_str)),
            )
            .filter(|path| path.ends_with(".tex"))
            .map(str::to_owned)
            .collect();
        let parent = std::path::Path::new(path)
            .parent()
            .unwrap_or_else(|| std::path::Path::new(""));
        candidates.sort_by_key(|candidate| {
            (
                Some(candidate.as_str()) != known_root,
                !std::path::Path::new(candidate).starts_with(parent),
                candidate.clone(),
            )
        });
        candidates.dedup();
        let files = PaperFiles {
            http: self.http.clone(),
            editor_route: self.protocol >= fuzukue_proto::EDITOR_PROTOCOL,
            candidates,
            open,
            reads: RefCell::default(),
        };
        let path = path.to_owned();
        let before = if prefix.is_empty() {
            preamble_end(document)
        } else {
            prefix.len()
        };
        let document = document.to_owned();
        let prefix_len = prefix.len();
        let editor = editor.downgrade();
        cx.spawn(async move |_, cx| {
            let (external, local) = cx
                .background_executor()
                .spawn(async move {
                    let local = local_definitions(&document[..prefix_len]);
                    let document = if language == "markdown" && has_preamble_directives(&document) {
                        mask_markdown_code(document)
                    } else {
                        document
                    };
                    let limits = Limits {
                        max_index_files: 32,
                        ..Limits::default()
                    };
                    let fallback_document = if !has_preamble_directives(&document) {
                        // With no local directives, resolve only the ancestor chain.
                        ""
                    } else {
                        &document
                    };
                    let external = sudare_core::resolve_preamble(
                        &files,
                        &path,
                        fallback_document,
                        before,
                        &limits,
                    )
                    .source;
                    (external, local)
                })
                .await;
            if !external.is_empty() || !local.is_empty() {
                *prelude.borrow_mut() = [fallback, external, local].concat();
                let _ = editor.update(cx, |state, cx| {
                    state.refresh_source_span_provider(&span_provider, cx);
                });
            }
        })
        .detach();
    }
}

fn preamble_end(text: &str) -> usize {
    text.find(r"\begin{document}").unwrap_or(text.len())
}

fn local_definitions(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let snapshot = Snapshot::parse(mask_preamble_directives(text.to_owned()));
    let mut definitions = String::new();
    for definition in snapshot
        .nodes()
        .iter()
        .filter(|node| node.kind == NodeKind::MacroDefinition)
        .filter_map(|node| node.span.slice(text))
    {
        definitions.push_str(definition);
        definitions.push('\n');
    }
    definitions
}

fn card_macros(macros: &[fuzukue_proto::MathMacro]) -> String {
    use fuzukue_proto::MathMacroParameter::{Optional, Required};
    let mut out = String::new();
    for definition in macros {
        let name = definition.name.trim_start_matches('\\');
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'@') {
            continue;
        }
        let default = match definition.parameters.as_slice() {
            [] => None,
            [Optional(Some(default)), rest @ ..] if rest.iter().all(|p| *p == Required) => {
                Some(default)
            }
            parameters if parameters.iter().all(|p| *p == Required) => None,
            _ => continue,
        };
        let mut arguments = String::new();
        if definition.arguments > 0 {
            arguments = format!("[{}]", definition.arguments);
        }
        if let Some(default) = default {
            arguments.push_str(&format!("[{default}]"));
        }
        out.push_str(&format!(
            "\\newcommand{{\\{name}}}{arguments}{{{}}}\n",
            definition.body
        ));
    }
    out
}

pub(crate) fn install_composer(
    state: &mut TextareaState,
    handler: gpui_kit::base::input::SourceLinkHandler,
    cx: &mut Context<TextareaState>,
) {
    state.set_source_span_provider(provider("markdown", Rc::default(), cx), cx);
    state.set_source_link_handler(handler);
}

fn provider<M: InputModeKind>(
    language: &'static str,
    prelude: Rc<RefCell<String>>,
    cx: &mut Context<InputBaseState<M>>,
) -> SourceSpanProvider {
    let target = Rc::new(OnceCell::new());
    let refresh = {
        let target = target.clone();
        move |state: &mut InputBaseState<M>, cx: &mut Context<InputBaseState<M>>| {
            if let Some(provider) = target.get().and_then(Weak::upgrade) {
                state.refresh_source_span_provider(&provider, cx);
            }
        }
    };
    let font_changes = cx.observe_global::<UiTypography>(refresh.clone());
    let markdown_style_changes = (language == "markdown").then(|| {
        (
            cx.observe_global::<gpui_kit::base::text::CodeTypography>(refresh.clone()),
            cx.observe_global::<gpui_kit::component::Theme>(refresh),
        )
    });
    let indexes = Rc::new(RefCell::new(IndexCache::default()));
    let formula_cache = RefCell::new(FormulaWindowCache::default());
    let entity = cx.weak_entity();
    let invalidate = target.clone();
    let provider: SourceSpanProvider = Rc::new(move |text: &Rope, viewport, window, cx| {
        // Keep the font observer alive for exactly as long as this provider.
        let _observers = (&font_changes, &markdown_style_changes);
        let markdown = language == "markdown";
        let indexed = indexes
            .borrow()
            .ready
            .as_ref()
            .filter(|(revision, _)| *revision == viewport.revision)
            .map(|(_, indexed)| indexed.clone());
        let (indexed, offset, window_bytes, exact) = if let Some(indexed) = indexed {
            (indexed, 0, viewport.bytes.clone(), true)
        } else if viewport.bytes == (0..text.len()) && viewport.bytes.len() <= SYNC_INDEX_BYTES {
            let indexed = Rc::new(DocumentIndex::parse(text.to_string(), markdown));
            indexes.borrow_mut().ready = Some((viewport.revision, indexed.clone()));
            (indexed, 0, viewport.bytes.clone(), true)
        } else {
            let indexes = indexes.clone();
            let entity = entity.clone();
            let invalidate = invalidate.clone();
            queue_index(&indexes, viewport, text, markdown, cx, move |cx| {
                if let Some(provider) = invalidate.get().and_then(Weak::upgrade) {
                    let _ = entity.update(cx, |state, cx| {
                        state.refresh_source_span_provider(&provider, cx)
                    });
                }
            });

            // Preserve immediate feedback for typing while a new exact index
            // is pending. Only the line-aligned viewport is parsed on this path.
            let prior = indexes
                .borrow()
                .ready
                .as_ref()
                .map(|(_, indexed)| indexed.clone());
            if prior.is_none() && viewport.bytes.start != 0 {
                return SourceProjection::default();
            }
            let range = prior.as_ref().map_or_else(
                || viewport.bytes.clone(),
                |prior| prior.expand_context(viewport.bytes.clone()),
            );
            let start_row = text.offset_to_point(range.start.min(text.len())).row;
            let end_row = text.offset_to_point(range.end.min(text.len())).row;
            let range = text.line_start_offset(start_row)..text.line_start_offset(end_row + 1);
            if range.len() > SYNC_INDEX_BYTES {
                return SourceProjection::default();
            }
            let source = text.slice(range.clone()).to_string();
            let indexed = Rc::new(DocumentIndex::parse(source, markdown));
            let local = viewport.bytes.start - range.start..viewport.bytes.end - range.start;
            (indexed, range.start, local, false)
        };

        let mut presentation = if markdown {
            markdown_projection(indexed.markdown_in(&window_bytes, offset), window, cx)
        } else {
            SourceProjection::default()
        };
        presentation.indexed = exact;
        let mut formulas = indexed.formulas.intersecting(&window_bytes).peekable();
        if formulas.peek().is_none() {
            return presentation;
        }
        super::init(cx);
        let cache = cx.global::<FormulaCache>();
        let font_size = text_size(window);
        let color = window.text_style().color;
        let font = crate::appearance::ui_font(cx);
        let measure = HostTextMeasure::new(window, font.clone(), font_size, color);
        let mut formulas_cache = formula_cache.borrow_mut();
        formulas_cache.update_style(font, font_size, color);
        let mut definitions = indexed.definitions_before(window_bytes.end).peekable();
        let mut inherited = prelude.borrow().clone();
        if offset != 0 {
            if let Some((_, prior)) = &indexes.borrow().ready {
                for (_, definition) in prior.definitions_before(offset) {
                    inherited.push_str(definition);
                    inherited.push('\n');
                }
            }
        }
        let mut prelude: Rc<str> = Rc::from(inherited);
        let mut rendered = Vec::new();
        for (range, formula) in formulas {
            let mut definitions_before_formula = String::new();
            while definitions
                .peek()
                .is_some_and(|(end, _)| *end <= range.start)
            {
                let (_, definition) = definitions.next().expect("peeked at a definition");
                definitions_before_formula.push_str(definition);
                definitions_before_formula.push('\n');
            }
            if !definitions_before_formula.is_empty() {
                prelude = Rc::from([prelude.as_ref(), &definitions_before_formula].concat());
            }

            if range.len() > MAX_FORMULA_SOURCE_BYTES {
                continue;
            }
            let range = range.start + offset..range.end + offset;
            let source: Rc<str> = Rc::from(text.slice(range.clone()).to_string());
            let key = FormulaKey {
                source: source.clone(),
                prelude: prelude.clone(),
                display: formula.display,
            };
            if let Some(layout) = formulas_cache.get_or_render(key, || {
                render_formula(
                    source.clone(),
                    formula.kind,
                    formula.display,
                    &prelude,
                    &measure,
                    cache,
                    FORMULA_RENDER_BUDGET,
                )
            }) {
                rendered.push(layout.span(range, source, formula.display, markdown, font_size));
            }
        }
        presentation.spans.retain(|symbol| {
            !rendered.iter().any(|formula| {
                symbol.range.start < formula.range.end && formula.range.start < symbol.range.end
            })
        });
        presentation.spans.extend(rendered);
        presentation
    });
    assert!(target.set(Rc::downgrade(&provider)).is_ok());
    provider
}

const SYNC_INDEX_BYTES: usize = 32 * 1024;
// Measured with the desktop renderer on generated formulas. See report.md.
const MAX_FORMULA_SOURCE_BYTES: usize = 1024;
const FORMULA_RENDER_BUDGET: Duration = Duration::from_millis(4);
const FORMULA_CACHE_ENTRIES: usize = 512;

/// At most one index job per editor. During a burst of input, keep just the
/// latest revision and wait for a pause before parsing the full document again.
fn queue_index(
    indexes: &Rc<RefCell<IndexCache>>,
    viewport: &SourceViewport,
    text: &Rope,
    markdown: bool,
    cx: &mut App,
    invalidate: impl Fn(&mut App) + 'static,
) {
    let mut index = indexes.borrow_mut();
    if index.requested_revision == Some(viewport.revision) {
        return;
    }
    index.requested_revision = Some(viewport.revision);
    index.pending = Some((viewport.revision, text.clone()));
    if index.building {
        return;
    }
    index.building = true;
    let indexes = Rc::downgrade(indexes);
    cx.spawn(async move |cx| loop {
        let Some(cache) = indexes.upgrade() else {
            break;
        };
        let (pending, debounce) = {
            let state = cache.borrow();
            (
                state.pending.as_ref().map(|(rev, _)| *rev),
                state.ready.is_some(),
            )
        };
        let Some(revision) = pending else {
            cache.borrow_mut().building = false;
            break;
        };
        drop(cache);

        if debounce {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
        }
        let Some(cache) = indexes.upgrade() else {
            break;
        };
        let Some((revision, text)) = ({
            let mut cache = cache.borrow_mut();
            if cache
                .pending
                .as_ref()
                .is_some_and(|(rev, _)| *rev == revision)
            {
                cache.pending.take()
            } else {
                None
            }
        }) else {
            continue;
        };
        drop(cache);
        let parsed = cx
            .background_executor()
            .spawn(async move { DocumentIndex::parse(text.to_string(), markdown) })
            .await;
        let Some(cache) = indexes.upgrade() else {
            break;
        };
        let mut cache = cache.borrow_mut();
        if cache
            .ready
            .as_ref()
            .is_none_or(|(ready, _)| *ready <= revision)
        {
            cache.ready = Some((revision, Rc::new(parsed)));
            if cache.requested_revision == Some(revision) {
                drop(cache);
                cx.update(|cx| invalidate(cx));
            }
        }
    })
    .detach();
}

#[derive(Hash, PartialEq, Eq)]
struct FormulaKey {
    source: Rc<str>,
    prelude: Rc<str>,
    display: bool,
}

#[derive(Default)]
struct FormulaWindowCache {
    style: Option<(gpui_kit::Font, u32, gpui_kit::Hsla)>,
    entries: HashMap<Rc<FormulaKey>, Option<Rc<FormulaRendering>>>,
    order: VecDeque<Rc<FormulaKey>>,
}

impl FormulaWindowCache {
    fn update_style(&mut self, font: gpui_kit::Font, size: f32, color: gpui_kit::Hsla) {
        let style = (font, size.to_bits(), color);
        if self.style.as_ref() != Some(&style) {
            self.style = Some(style);
            self.entries.clear();
            self.order.clear();
        }
    }

    fn get_or_render(
        &mut self,
        key: FormulaKey,
        render: impl FnOnce() -> Option<Rc<FormulaRendering>>,
    ) -> Option<Rc<FormulaRendering>> {
        if let Some(entry) = self.entries.get(&key) {
            return entry.clone();
        }
        let span = render();
        let key = Rc::new(key);
        self.entries.insert(key.clone(), span.clone());
        self.order.push_back(key);
        if self.order.len() > FORMULA_CACHE_ENTRIES {
            if let Some(key) = self.order.pop_front() {
                self.entries.remove(&key);
            }
        }
        span
    }
}

struct FormulaRendering {
    syntax: Rc<sudare_math::Node>,
    root: Rc<BoxNode>,
    paint: Rc<Formula>,
}

impl FormulaRendering {
    fn span(
        &self,
        range: Range<usize>,
        source: Rc<str>,
        display: bool,
        markdown: bool,
        font_size: f32,
    ) -> SourceSpan {
        let inline = markdown && !display && !source.contains('\n');
        let editor = formula_editor(
            self.syntax.clone(),
            self.root.clone(),
            source,
            self.paint.clone(),
            font_size,
            range.start,
        );
        let formula = self.paint.clone();
        SourceSpan {
            range,
            size: formula.size,
            display,
            inline,
            editor: Some(editor),
            paint: Rc::new(move |bounds, window, cx| formula.paint_sudare(bounds, window, cx)),
        }
    }
}

fn render_formula(
    source: Rc<str>,
    kind: NodeKind,
    display: bool,
    prelude: &str,
    measure: &HostTextMeasure<'_>,
    cache: &FormulaCache,
    budget: Duration,
) -> Option<Rc<FormulaRendering>> {
    let started = Instant::now();
    let snapshot = Snapshot::parse(source.to_string());
    let node = Node {
        kind,
        span: SourceRange::new(0, source.len()),
        children: Vec::new(),
    };
    let syntax = Rc::new(parse_formula(&snapshot, &node, prelude)?);
    if started.elapsed() > budget {
        return None;
    }
    let root = Rc::new(layout_with(&syntax, display, measure).ok()?);
    if started.elapsed() > budget {
        return None;
    }
    let formula = Rc::new(Formula::from_sudare(
        &root,
        measure,
        &mut cache.fonts.borrow_mut(),
    )?);
    if started.elapsed() > budget {
        return None;
    }
    Some(Rc::new(FormulaRendering {
        syntax,
        root,
        paint: formula,
    }))
}

#[cfg(all(target_os = "linux", feature = "headless-shot"))]
pub(crate) fn benchmark_formula_costs(window: &Window, cx: &mut App) {
    super::init(cx);
    let font_size = text_size(window);
    let measure = HostTextMeasure::new(
        window,
        crate::appearance::ui_font(cx),
        font_size,
        window.text_style().color,
    );
    let cache = cx.global::<FormulaCache>();
    for length in [32_usize, 128, 512, 1024, 2048, 4096, 8192] {
        let term = r"\frac{x_{i}+1}{2}+";
        let source: Rc<str> = Rc::from(format!("${}x$", term.repeat(length.div_ceil(term.len()))));
        let mut samples = Vec::new();
        let mut successes = 0;
        for _ in 0..7 {
            let started = Instant::now();
            let result = render_formula(
                source.clone(),
                NodeKind::Math(MathKind::InlineDollar),
                false,
                "",
                &measure,
                cache,
                Duration::MAX,
            );
            samples.push(started.elapsed().as_secs_f64() * 1000.);
            successes += usize::from(result.is_some());
        }
        samples.sort_by(f64::total_cmp);
        eprintln!(
            "SUDARE_FORMULA_BENCH {}",
            serde_json::json!({
                "bytes": source.len(), "rendered": successes, "samples": samples.len(),
                "p50_ms": samples[samples.len() / 2], "max_ms": samples[samples.len() - 1],
            })
        );
    }
}

fn markdown_projection(markdown: Markdown, window: &Window, cx: &App) -> SourceProjection {
    let text_style = window.text_style();
    let size = text_style.font_size.to_pixels(window.rem_size());
    let theme = cx.theme();
    let spans = markdown
        .symbols
        .into_iter()
        .map(|symbol| {
            let text = if symbol.replacement.is_empty() {
                None
            } else {
                let len = symbol.replacement.len();
                Some(window.text_system().shape_line(
                    symbol.replacement.into(),
                    size,
                    &[text_style.to_run(len)],
                    None,
                ))
            };
            let width = text.as_ref().map_or(px(0.), |line| line.width);
            SourceSpan {
                range: symbol.range,
                size: gpui_kit::size(width, window.line_height()),
                inline: true,
                display: false,
                editor: None,
                paint: Rc::new(move |bounds, window, cx| {
                    if let Some(line) = &text {
                        let _ = line.paint(
                            bounds.origin,
                            bounds.size.height,
                            gpui_kit::TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                }),
            }
        })
        .collect();
    let code_font = crate::appearance::code_font(cx);
    let font_scale = cx
        .try_global::<gpui_kit::base::text::CodeTypography>()
        .map_or(1., |code| code.size_scale);
    let mut fonts = Vec::new();
    let styles = markdown
        .styles
        .into_iter()
        .map(|(range, kind)| {
            let mut style = HighlightStyle::default();
            match kind {
                Style::Heading(1 | 2) => style.font_weight = Some(FontWeight::BOLD),
                Style::Heading(_) | Style::TableHeader => {
                    style.font_weight = Some(FontWeight::SEMIBOLD)
                }
                Style::Strong => style.font_weight = Some(FontWeight::BOLD),
                Style::Emphasis => style.font_style = Some(FontStyle::Italic),
                Style::Strike => {
                    style.strikethrough = Some(StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    })
                }
                Style::Code => {
                    style.background_color = Some(theme.muted);
                    fonts.push((range.clone(), code_font.clone()));
                }
                Style::Quote => style.color = Some(theme.muted_foreground),
                Style::Link => {
                    style.color = Some(theme.link);
                    style.underline = Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(theme.link),
                        wavy: false,
                    });
                }
            }
            (range, style)
        })
        .collect();
    let links = markdown
        .links
        .into_iter()
        .map(|(range, url)| (range, url.into()))
        .collect();
    SourceProjection {
        spans,
        styles,
        links,
        fonts,
        font_scale,
        indexed: false,
    }
}

#[cfg(test)]
fn update_snapshot(snapshot: &mut Snapshot, source: &str) {
    let old = snapshot.source();
    let mut start = old
        .bytes()
        .zip(source.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    if start == old.len() && start == source.len() {
        return;
    }
    while !source.is_char_boundary(start) {
        start -= 1;
    }
    let mut suffix = old[start..]
        .bytes()
        .rev()
        .zip(source[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !source.is_char_boundary(source.len() - suffix) {
        suffix -= 1;
    }
    let edit = SourceEdit {
        range: SourceRange::new(start, old.len() - suffix),
        replacement: source[start..source.len() - suffix].to_owned(),
    };
    snapshot
        .apply_edit(&edit)
        .expect("diff aligns with UTF-8 source boundaries");
}

fn formula_editor(
    syntax: Rc<sudare_math::Node>,
    root: Rc<BoxNode>,
    source: Rc<str>,
    formula: Rc<Formula>,
    font_size: f32,
    offset: usize,
) -> SourceSpanEditor {
    let preview_source = source.clone();
    SourceSpanEditor {
        navigate: Rc::new(move |command, selection, cursor| {
            use SourceSpanCommand::*;
            let editor = MathEditor::new(&source, &*syntax)?;
            let selection =
                selection.start.saturating_sub(offset)..selection.end.saturating_sub(offset);
            let cursor = cursor.saturating_sub(offset);
            if command == Expand {
                let mut range = SourceRange::new(selection.start, selection.end);
                if selection.is_empty() {
                    let byte = cursor.clamp(syntax.span.start, syntax.span.end);
                    range = SourceRange::new(byte, byte);
                }
                let target = editor.expand_selection(range)?;
                return Some(target.start + offset..target.end + offset);
            }
            let motion = match command {
                Left => MathMotion::Left,
                Right => MathMotion::Right,
                Up => MathMotion::Up,
                Down => MathMotion::Down,
                NextSlot => MathMotion::NextSlot,
                PreviousSlot => MathMotion::PreviousSlot,
                Expand => unreachable!(),
            };
            let cursor = if matches!(command, NextSlot | PreviousSlot) {
                cursor.clamp(syntax.span.start, syntax.span.end)
            } else {
                cursor
            };
            let target = editor.move_caret(cursor, motion)? + offset;
            Some(target..target)
        }),
        preview: Rc::new(move |bounds, selection, window, cx| {
            let selection =
                selection.start.saturating_sub(offset)..selection.end.saturating_sub(offset);
            paint_preview(
                &formula,
                &root,
                &preview_source,
                font_size,
                bounds,
                selection,
                window,
                cx,
            );
        }),
    }
}

fn paint_preview(
    formula: &Formula,
    root: &BoxNode,
    source: &str,
    font_size: f32,
    bounds: Bounds<Pixels>,
    selection: Range<usize>,
    window: &mut Window,
    cx: &mut App,
) {
    let scale = f32::from(bounds.size.width) / f32::from(formula.size.width);
    let em = |value: f64| px(value as f32 * font_size) * scale;
    let origin = bounds.origin
        + point(
            px((font_size / 16.).max(1.)) * scale,
            formula.baseline * scale,
        );
    let rect_bounds = |rect: sudare_math::Rect, minimum_width| {
        Bounds::new(
            origin + point(em(rect.x), em(rect.y)),
            size(em(rect.width).max(minimum_width), em(rect.height)),
        )
    };

    let theme = cx.theme();
    if !selection.is_empty() {
        for rect in source_selection_rects(root, SourceRange::new(selection.start, selection.end)) {
            window.paint_quad(fill(rect_bounds(rect, px(0.)), theme.selection));
        }
    }
    let caret = selection
        .is_empty()
        .then(|| source_caret_rect(root, source, selection.start))
        .flatten()
        .map(|rect| (rect_bounds(rect, px(1.5)), theme.link));
    formula.paint_sudare(bounds, window, cx);
    if let Some((bounds, color)) = caret {
        window.paint_quad(fill(bounds, color));
    }
}

fn mask_markdown_code(source: String) -> String {
    let ranges = Markdown::parse(&source).math_exclusions;
    mask_ranges(source, ranges)
}

fn has_preamble_directives(source: &str) -> bool {
    [
        r"\documentclass",
        r"\input",
        r"\include",
        r"\usepackage",
        r"\RequirePackage",
    ]
    .into_iter()
    .any(|command| source.contains(command))
}

fn mask_preamble_directives(source: String) -> String {
    if !has_preamble_directives(&source) {
        return source;
    }
    let ranges = sudare_core::preamble_directives(&source)
        .into_iter()
        .map(|span| span.start..span.end);
    mask_ranges(source, ranges)
}

fn mask_ranges(source: String, ranges: impl IntoIterator<Item = Range<usize>>) -> String {
    let mut bytes = source.into_bytes();
    for range in ranges {
        if let Some(slice) = bytes.get_mut(range) {
            for byte in slice {
                if !matches!(*byte, b'\r' | b'\n') {
                    *byte = b' ';
                }
            }
        }
    }
    String::from_utf8(bytes).expect("masking complete character ranges preserves UTF-8")
}

#[cfg(test)]
fn collect(
    snapshot: &Snapshot,
    nodes: &[Node],
    offset: usize,
    depth: usize,
    out: &mut Vec<(Node, bool)>,
) {
    collect_with_definitions(
        snapshot,
        nodes,
        offset,
        depth,
        out,
        &mut Vec::new(),
        &mut Vec::new(),
    );
}

fn collect_with_definitions(
    snapshot: &Snapshot,
    nodes: &[Node],
    offset: usize,
    depth: usize,
    out: &mut Vec<(Node, bool)>,
    definitions: &mut Vec<Range<usize>>,
    context: &mut Vec<Range<usize>>,
) {
    if depth >= 16 {
        return;
    }
    for node in nodes {
        let display = match node.kind {
            NodeKind::Math(kind) => matches!(kind, MathKind::Brackets | MathKind::DisplayDollar | MathKind::Environment { .. }),
            NodeKind::Opaque(OpaqueReason::UnknownEnvironment) => {
                let Some(source) = node.span.slice(snapshot.source()) else {
                    continue;
                };
                let Some((name, body)) = environment(source) else {
                    continue;
                };
                if matches!(
                    name,
                    "verbatim" | "verbatim*" | "lstlisting" | "minted" | "comment"
                ) {
                    context.push(node.span.start + offset..node.span.end + offset);
                    continue;
                }
                if !matches!(name, "equation" | "equation*" | "align" | "align*") {
                    let inner = Snapshot::parse(source[body.clone()].to_owned());
                    collect_with_definitions(
                        &inner,
                        inner.nodes(),
                        offset + node.span.start + body.start,
                        depth + 1,
                        out,
                        definitions,
                        context,
                    );
                    continue;
                }
                true
            }
            NodeKind::MacroDefinition => {
                definitions.push(node.span.start + offset..node.span.end + offset);
                continue;
            }
            NodeKind::MacroCall => continue,
            _ => {
                collect_with_definitions(
                    snapshot,
                    &node.children,
                    offset,
                    depth + 1,
                    out,
                    definitions,
                    context,
                );
                continue;
            }
        };
        out.push((
            Node {
                kind: node.kind,
                span: sudare_core::SourceRange::new(
                    node.span.start + offset,
                    node.span.end + offset,
                ),
                children: Vec::new(),
            },
            display,
        ));
    }
}

fn environment(source: &str) -> Option<(&str, Range<usize>)> {
    let open = source
        .strip_prefix(r"\begin")?
        .trim_start()
        .strip_prefix('{')?;
    let (name, body) = open.split_once('}')?;
    let close = body.rfind(r"\end")?;
    let end = body[close..]
        .strip_prefix(r"\end")?
        .trim_start()
        .strip_prefix('{')?;
    (end.strip_suffix('}')? == name).then(|| {
        let start = source.len() - body.len();
        (name, start..start + close)
    })
}

#[cfg(test)]
fn typeset(
    snapshot: &Snapshot,
    node: &Node,
    display: bool,
    prelude: &str,
    measure: &dyn MeasureText,
) -> Option<BoxNode> {
    layout_with(&parse_formula(snapshot, node, prelude)?, display, measure).ok()
}

fn parse_formula(snapshot: &Snapshot, node: &Node, prelude: &str) -> Option<sudare_math::Node> {
    if let Some(spans) = node.math_spans().filter(|_| {
        !matches!(node.kind, NodeKind::Math(MathKind::Environment { .. }))
    }) {
        parse_range_with(snapshot, spans.body, prelude).ok()
    } else {
        parse_document_node_with(snapshot, node, prelude).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_math_snapshot_preserves_utf8_ranges() {
        let mut snapshot = Snapshot::parse(r"前 $\text{猫©}$ 後".into());
        for source in [
            r"前 $\text{狗é}$ 後",
            r"前 $\text{}$ 後",
            r"前 $\text{猫©}$ 後",
        ] {
            update_snapshot(&mut snapshot, source);
            let full = Snapshot::parse(source.into());
            assert_eq!(snapshot.source(), source);
            assert_eq!(snapshot.tokens(), full.tokens());
            assert_eq!(snapshot.nodes(), full.nodes());
        }
    }

    #[test]
    fn finds_original_ranges_in_document_and_nested_environments() {
        let source = r"\documentclass{article}
\newcommand{\ident}[1]{#1^2}
\begin{document}
日本語 $x$ and \(\ident{y}\).
\begin{proof}
\[
\frac{1}{2}
\]
$$x+y$$
\begin{equation}z^2\end{equation}
\begin{align*}a&=b\\c&=d\end{align*}
\end{proof}
\end{document}";
        let snapshot = Snapshot::parse(mask_preamble_directives(source.into()));
        let mut nodes = Vec::new();
        collect(&snapshot, snapshot.nodes(), 0, 0, &mut nodes);
        let math: Vec<_> = nodes
            .iter()
            .map(|(node, display)| {
                assert!(
                    typeset(&snapshot, node, *display, "", &sudare_math::FallbackMeasure).is_some(),
                    "{node:?}"
                );
                (node.span.slice(source).unwrap(), *display)
            })
            .collect();
        assert_eq!(
            math,
            [
                ("$x$", false),
                (r"\(\ident{y}\)", false),
                ("\\[\n\\frac{1}{2}\n\\]", true),
                ("$$x+y$$", true),
                (r"\begin{equation}z^2\end{equation}", true),
                (r"\begin{align*}a&=b\\c&=d\end{align*}", true),
            ]
        );
    }

    #[test]
    fn literal_tex_environments_stay_as_source() {
        let source = r"\begin{document}
\begin{verbatim}
$x$
\end{verbatim}
\begin{lstlisting}
$y$
\end{lstlisting}
$z$
\end{document}";
        let snapshot = Snapshot::parse(source.into());
        let mut nodes = Vec::new();
        collect(&snapshot, snapshot.nodes(), 0, 0, &mut nodes);
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].0.span.slice(source), Some("$z$"));
    }

    #[test]
    fn code_mask_preserves_offsets_and_protects_following_delimiters() {
        let source = "です \x60$字\x60 and $x$";
        let masked = mask_markdown_code(source.into());
        let snapshot = Snapshot::parse(masked);
        let mut nodes = Vec::new();
        collect(&snapshot, snapshot.nodes(), 0, 0, &mut nodes);
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].0.span.slice(source), Some("$x$"));
    }

    #[test]
    fn resolves_parent_and_included_definitions_for_math() {
        struct Files;
        impl FileProvider for Files {
            fn read(&self, path: &str) -> Option<String> {
                match path {
                    "paper/main.tex" => {
                        Some(r"\documentclass{article}\input{macros}\input{part}".into())
                    }
                    "paper/macros.tex" => Some(r"\newcommand{\squareof}[1]{#1^2}".into()),
                    _ => None,
                }
            }
            fn tex_files(&self) -> Vec<String> {
                vec!["paper/main.tex".into()]
            }
        }
        let source = r"$\squareof{x}$";
        let prelude = sudare_core::resolve_preamble(
            &Files,
            "paper/part.tex",
            source,
            source.len(),
            &Limits::default(),
        );
        let snapshot = Snapshot::parse(source.into());
        let node = &snapshot.nodes()[0];
        let measure = sudare_math::FallbackMeasure;
        assert!(typeset(&snapshot, node, false, "", &measure).is_none());
        assert!(typeset(&snapshot, node, false, &prelude.source, &measure).is_some());
    }
}
