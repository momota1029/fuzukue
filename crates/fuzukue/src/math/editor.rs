//! Sudare formulas projected over the editors' original TeX or Markdown bytes.
use std::{
    cell::{OnceCell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::{Rc, Weak},
};

use gpui_kit::{
    base::input::{Rope, SourceSpan, SourceSpanProvider},
    component::input::EditorState,
    Context, Entity,
};
use sudare_core::{FileProvider, Limits, MathKind, Node, NodeKind, OpaqueReason, Snapshot};
use sudare_math::{layout_with, parse_document_node_with, parse_range_with, BoxNode, MeasureText};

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
        let snapshot = Snapshot::parse(mask_preamble_directives(source));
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
                let root = typeset(&snapshot, &node, display, &prelude, &measure)?;
                let formula = Rc::new(Formula::from_sudare(
                    &root,
                    &measure,
                    &mut cache.fonts.borrow_mut(),
                )?);
                Some(SourceSpan {
                    range,
                    size: formula.size,
                    display,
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

fn typeset(
    snapshot: &Snapshot,
    node: &Node,
    display: bool,
    prelude: &str,
    measure: &dyn MeasureText,
) -> Option<BoxNode> {
    let syntax = if let Some(spans) = node.math_spans() {
        parse_range_with(snapshot, spans.body, prelude).ok()?
    } else {
        parse_document_node_with(snapshot, node, prelude).ok()?
    };
    layout_with(&syntax, display, measure).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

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
