//! Sudare formulas projected over the editors' original TeX or Markdown bytes.
use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::{Rc, Weak},
};

use gpui_kit::{
    base::input::{Rope, SourceSpan, SourceSpanCommand, SourceSpanEditor, SourceSpanProvider},
    component::{ActiveTheme as _, input::EditorState},
    fill, point, px, size, App, Bounds, Context, Entity, Pixels, Window,
};
use sudare_core::{
    FileProvider, Limits, MathEditor, MathKind, MathMotion, Node, NodeKind, OpaqueReason, Snapshot,
    SourceEdit, SourceRange,
};
#[cfg(test)]
use sudare_math::MeasureText;
use sudare_math::{
    BoxNode, layout_with, parse_document_node_with, parse_range_with, source_caret_rect,
    source_selection_rects,
};

use super::{glyphs::HostTextMeasure, Formula, FormulaCache};
use crate::{appearance::UiTypography, conn::HttpTarget, materials::relative_path, Workbench};

pub(crate) fn enabled(language: &str) -> bool {
    matches!(language, "tex" | "markdown")
        && std::env::var_os("FUZUKUE_SUDARE_MATH").is_some_and(|value| value == "1")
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
        if !enabled(language) {
            return;
        }
        let fallback = if use_card_macros {
            card_macros(&self.doc_math_macros)
        } else {
            String::new()
        };
        let local = local_definitions(prefix);
        let prelude = Rc::new(RefCell::new([fallback.as_str(), local.as_str()].concat()));
        let span_provider = editor.update(cx, |state, cx| {
            let span_provider = provider(language, prelude.clone(), cx);
            state.set_source_span_provider(span_provider.clone(), cx);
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
        let document = if language == "markdown" {
            mask_markdown_code(document.to_owned())
        } else {
            document.to_owned()
        };
        let editor = editor.downgrade();
        cx.spawn(async move |_, cx| {
            let external = cx
                .background_executor()
                .spawn(async move {
                    let limits = Limits {
                        max_index_files: 32,
                        ..Limits::default()
                    };
                    sudare_core::resolve_preamble(&files, &path, &document, before, &limits).source
                })
                .await;
            if !external.is_empty() {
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

fn provider(
    language: &'static str,
    prelude: Rc<RefCell<String>>,
    cx: &mut Context<EditorState>,
) -> SourceSpanProvider {
    let target = Rc::new(OnceCell::new());
    let font_changes = cx.observe_global::<UiTypography>({
        let target = target.clone();
        move |state, cx| {
            if let Some(provider) = target.get().and_then(Weak::upgrade) {
                state.refresh_source_span_provider(&provider, cx);
            }
        }
    });
    let snapshot = RefCell::new(Snapshot::parse(String::new()));
    let provider: SourceSpanProvider = Rc::new(move |text: &Rope, window, cx| {
        // Keep the font observer alive for exactly as long as this provider.
        let _font_changes = &font_changes;
        let source = text.to_string();
        // Bound synchronous parsing and layout on the UI thread.
        if source.len() > 512 * 1024 {
            return Vec::new();
        }
        let source = if language == "markdown" {
            mask_markdown_code(source)
        } else {
            source
        };
        let source: Rc<str> = Rc::from(mask_preamble_directives(source));
        let mut snapshot = snapshot.borrow_mut();
        update_snapshot(&mut snapshot, &source);
        let prelude = prelude.borrow();
        let mut nodes = Vec::new();
        collect(&snapshot, snapshot.nodes(), 0, 0, &mut nodes);
        if nodes.is_empty() {
            return Vec::new();
        }
        super::init(cx);
        let cache = cx.global::<FormulaCache>();
        let font_size = super::text_size(window);
        let color = window.text_style().color;
        let measure = HostTextMeasure::new(window, crate::appearance::ui_font(cx), font_size, color);
        nodes
            .into_iter()
            .filter_map(|(node, display)| {
                let range = node.span.start..node.span.end;
                let parsed_source = node.span.slice(snapshot.source())?;
                // A masked literal or file directive inside the formula changes its meaning.
                if !text.slice(range.clone()).bytes().eq(parsed_source.bytes()) {
                    return None;
                }
                let syntax = Rc::new(parse_formula(&snapshot, &node, &prelude)?);
                let root = Rc::new(layout_with(&syntax, display, &measure).ok()?);
                let formula = Rc::new(Formula::from_sudare(
                    &root,
                    &measure,
                    &mut cache.fonts.borrow_mut(),
                )?);
                Some(SourceSpan {
                    range,
                    size: formula.size,
                    display,
                    editor: Some(formula_editor(syntax, root, source.clone(), formula.clone(), font_size)),
                    paint: Rc::new(move |bounds, window, cx| {
                        formula.paint_sudare(bounds, window, cx)
                    }),
                })
            })
            .collect()
    });
    assert!(target.set(Rc::downgrade(&provider)).is_ok());
    provider
}

fn update_snapshot(snapshot: &mut Snapshot, source: &str) {
    let old = snapshot.source();
    let mut start = old.bytes().zip(source.bytes()).take_while(|(a, b)| a == b).count();
    if start == old.len() && start == source.len() {
        return;
    }
    while !source.is_char_boundary(start) {
        start -= 1;
    }
    let mut suffix = old[start..].bytes().rev().zip(source[start..].bytes().rev())
        .take_while(|(a, b)| a == b).count();
    while !source.is_char_boundary(source.len() - suffix) {
        suffix -= 1;
    }
    let edit = SourceEdit {
        range: SourceRange::new(start, old.len() - suffix),
        replacement: source[start..source.len() - suffix].to_owned(),
    };
    snapshot.apply_edit(&edit).expect("diff aligns with UTF-8 source boundaries");
}

fn formula_editor(
    syntax: Rc<sudare_math::Node>,
    root: Rc<BoxNode>,
    source: Rc<str>,
    formula: Rc<Formula>,
    font_size: f32,
) -> SourceSpanEditor {
    let preview_source = source.clone();
    SourceSpanEditor {
        navigate: Rc::new(move |command, selection, cursor| {
            use SourceSpanCommand::*;
            let editor = MathEditor::new(&source, &*syntax)?;
            if command == Expand {
                let mut range = SourceRange::new(selection.start, selection.end);
                if selection.is_empty() {
                    let byte = cursor.clamp(syntax.span.start, syntax.span.end);
                    range = SourceRange::new(byte, byte);
                }
                let target = editor.expand_selection(range)?;
                return Some(target.start..target.end);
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
            let offset = editor.move_caret(cursor, motion)?;
            Some(offset..offset)
        }),
        preview: Rc::new(move |bounds, selection, window, cx| {
            paint_preview(&formula, &root, &preview_source, font_size, bounds, selection, window, cx);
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
    let origin = bounds.origin + point(px((font_size / 16.).max(1.)) * scale, formula.baseline * scale);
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
    let caret = selection.is_empty()
        .then(|| source_caret_rect(root, source, selection.start))
        .flatten()
        .map(|rect| (rect_bounds(rect, px(1.5)), theme.link));
    formula.paint_sudare(bounds, window, cx);
    if let Some((bounds, color)) = caret {
        window.paint_quad(fill(bounds, color));
    }
}

fn mask_markdown_code(source: String) -> String {
    fn visit(node: &markdown::mdast::Node, ranges: &mut Vec<Range<usize>>) {
        use markdown::mdast::Node;
        if matches!(node, Node::Code(_) | Node::InlineCode(_) | Node::Yaml(_)) {
            if let Some(position) = node.position() {
                ranges.push(position.start.offset..position.end.offset);
            }
        } else if let Some(children) = node.children() {
            children.iter().for_each(|node| visit(node, ranges));
        }
    }
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.frontmatter = true;
    let Ok(root) = markdown::to_mdast(&source, &options) else {
        return source;
    };
    let mut ranges = Vec::new();
    visit(&root, &mut ranges);
    mask_ranges(source, ranges)
}

fn mask_preamble_directives(source: String) -> String {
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

fn collect(
    snapshot: &Snapshot,
    nodes: &[Node],
    offset: usize,
    depth: usize,
    out: &mut Vec<(Node, bool)>,
) {
    if depth >= 16 {
        return;
    }
    for node in nodes {
        let display = match node.kind {
            NodeKind::Math(kind) => matches!(kind, MathKind::Brackets | MathKind::DisplayDollar),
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
                    continue;
                }
                if !matches!(name, "equation" | "equation*" | "align" | "align*") {
                    let inner = Snapshot::parse(source[body.clone()].to_owned());
                    collect(
                        &inner,
                        inner.nodes(),
                        offset + node.span.start + body.start,
                        depth + 1,
                        out,
                    );
                    continue;
                }
                true
            }
            NodeKind::MacroDefinition | NodeKind::MacroCall => continue,
            _ => {
                collect(snapshot, &node.children, offset, depth + 1, out);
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
    if let Some(spans) = node.math_spans() {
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
        for source in [r"前 $\text{狗é}$ 後", r"前 $\text{}$ 後", r"前 $\text{猫©}$ 後"] {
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
