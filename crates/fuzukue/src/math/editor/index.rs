//! Source-only indexes. A renderer reads intersecting ranges for the current viewport.

use std::{ops::Range, rc::Rc};

use gpui_kit::base::input::Rope;
use sudare_math::core::{NodeKind, Snapshot, TokenKind};

use crate::markdown_editor::{Markdown, Style, Symbol};

use super::{collect_with_definitions, mask_preamble_directives, mask_ranges};

pub(super) struct DocumentIndex {
    symbols: Ranges<String>,
    styles: Ranges<Style>,
    links: Ranges<String>,
    pub formulas: Ranges<FormulaSource>,
    definitions: Vec<(usize, String)>,
    context: Ranges<()>,
}

pub(super) struct FormulaSource {
    pub kind: NodeKind,
    pub display: bool,
}

impl DocumentIndex {
    pub fn parse(source: String, markdown: bool) -> Self {
        let mut symbols = Vec::new();
        let mut styles = Vec::new();
        let mut links = Vec::new();
        let mut formula_sources = Vec::new();
        let mut definitions = Vec::new();
        let mut context = Vec::new();
        for region in index_regions(&source, markdown) {
            let region_source = &source[region.clone()];
            let shift = |range: Range<usize>| range.start + region.start..range.end + region.start;
            let marks = markdown
                .then(|| Markdown::parse(region_source))
                .unwrap_or_default();
            symbols.extend(
                marks
                    .symbols
                    .into_iter()
                    .map(|symbol| (shift(symbol.range), symbol.replacement)),
            );
            styles.extend(
                marks
                    .styles
                    .into_iter()
                    .map(|(range, style)| (shift(range), style)),
            );
            links.extend(
                marks
                    .links
                    .into_iter()
                    .map(|(range, url)| (shift(range), url)),
            );
            context.extend(marks.blocks.into_iter().map(shift));

            let masked = mask_ranges(region_source.to_owned(), marks.math_exclusions);
            let snapshot = Snapshot::parse(mask_preamble_directives(masked));
            let mut formulas = Vec::new();
            let mut macro_ranges = Vec::new();
            let mut syntax_context = Vec::new();
            collect_with_definitions(
                &snapshot,
                snapshot.nodes(),
                0,
                0,
                &mut formulas,
                &mut macro_ranges,
                &mut syntax_context,
            );
            context.extend(syntax_context.into_iter().map(shift));
            for (node, display) in formulas {
                let range = node.span.start..node.span.end;
                // Masking must never change the contents of a candidate formula.
                if region_source.get(range.clone()) == snapshot.source().get(range.clone()) {
                    let range = shift(range);
                    context.push(range.clone());
                    formula_sources.push((
                        range,
                        FormulaSource {
                            kind: node.kind,
                            display,
                        },
                    ));
                }
            }
            // Sudare's native math prelude collects definitions at brace depth
            // zero. Retain that behavior when indexing and laying out separately.
            macro_ranges.sort_by_key(|range| range.start);
            let mut tokens = snapshot.tokens().iter().peekable();
            let mut brace_depth = 0usize;
            for range in macro_ranges {
                while tokens
                    .peek()
                    .is_some_and(|token| token.span.start < range.start)
                {
                    match tokens.next().unwrap().kind {
                        TokenKind::OpenBrace => brace_depth += 1,
                        TokenKind::CloseBrace => brace_depth = brace_depth.saturating_sub(1),
                        _ => {}
                    }
                }
                if brace_depth == 0 {
                    let range = shift(range);
                    definitions.push((range.end, source[range].to_owned()));
                }
            }
        }
        definitions.sort_by_key(|(end, _)| *end);
        Self {
            symbols: Ranges::new(symbols),
            styles: Ranges::new(styles),
            links: Ranges::new(links),
            formulas: Ranges::new(formula_sources),
            definitions,
            context: Ranges::new(context.into_iter().map(|range| (range, ()))),
        }
    }

    pub fn markdown_in(&self, window: &Range<usize>, offset: usize) -> Markdown {
        let shift = |range: &Range<usize>| range.start + offset..range.end + offset;
        Markdown {
            symbols: self
                .symbols
                .intersecting(window)
                .map(|(range, replacement)| Symbol {
                    range: shift(range),
                    replacement: replacement.clone(),
                    reveal: None, // Workbench reveals each marker independently.
                })
                .collect(),
            styles: self
                .styles
                .intersecting(window)
                .map(|(range, style)| (shift(range), *style))
                .collect(),
            links: self
                .links
                .intersecting(window)
                .map(|(range, url)| (shift(range), url.clone()))
                .collect(),
            math_exclusions: Vec::new(),
            blocks: Vec::new(),
        }
    }

    pub fn expand_context(&self, range: Range<usize>) -> Range<usize> {
        let mut start = range.start;
        let mut end = range.end;
        for (block, _) in self.context.intersecting(&range) {
            start = start.min(block.start);
            end = end.max(block.end);
        }
        start..end
    }

    pub fn definitions_before(&self, byte: usize) -> impl Iterator<Item = &(usize, String)> {
        self.definitions
            .iter()
            .take_while(move |(end, _)| *end <= byte)
    }
}

const INDEX_REGION_BYTES: usize = 64 * 1024;

/// Limit temporary lexer and AST memory for ordinary paragraphs. Keep a shared
/// parser context when a source construct is not safe to split.
fn index_regions(source: &str, markdown: bool) -> Vec<Range<usize>> {
    let whole = 0..source.len();
    if source.len() <= INDEX_REGION_BYTES
        || (markdown
            && (source.starts_with("---")
                || source.contains(['`', '<'])
                || source.contains("~~~")
                || source.contains("]:")))
    {
        return vec![whole];
    }

    let (prefix, body, tail) = if markdown {
        (0..0, whole.clone(), source.len()..source.len())
    } else if let Some((start, end)) = document_body(source) {
        let open = start + r"\begin{document}".len();
        let close = end + r"\end{document}".len();
        (0..start, open..end, close..source.len())
    } else {
        (0..0, whole.clone(), source.len()..source.len())
    };
    let body_text = &source[body.clone()];
    // Environments and bracket/paren math can cross blank lines. The complete
    // parser handles these without guessing a cut inside one.
    if [r"\begin", r"\end", r"\(", r"\["]
        .into_iter()
        .any(|s| body_text.contains(s))
    {
        return vec![whole];
    }
    let mut regions: Vec<_> = [prefix]
        .into_iter()
        .filter(|range| !range.is_empty())
        .collect();
    let mut start = body.start;
    let mut offset = start;
    let mut previous_blank = false;
    let mut braces = 0usize;
    let mut dollars = 0usize;
    for line in body_text.split_inclusive('\n') {
        // A column-zero prose line after a blank cannot continue a Markdown
        // list, quote, table or indented code block.
        let restart = !markdown
            || line.as_bytes().first().is_some_and(|byte| {
                !byte.is_ascii_whitespace()
                    && !matches!(byte, b'>' | b'+' | b'-' | b'*' | b'|' | b'~' | b'0'..=b'9')
            });
        if offset - start >= INDEX_REGION_BYTES
            && previous_blank
            && restart
            && braces == 0
            && dollars == 0
        {
            regions.push(start..offset);
            start = offset;
        }
        let mut bytes = line.bytes().peekable();
        while let Some(byte) = bytes.next() {
            match byte {
                b'\\' => {
                    bytes.next();
                }
                b'%' => break,
                b'{' => braces = braces.saturating_add(1),
                b'}' => braces = braces.saturating_sub(1),
                b'$' => {
                    let width = if bytes.next_if_eq(&b'$').is_some() {
                        2
                    } else {
                        1
                    };
                    dollars = if dollars == width {
                        0
                    } else if dollars == 0 {
                        width
                    } else {
                        dollars
                    };
                }
                _ => {}
            }
        }
        previous_blank = line.trim().is_empty();
        offset += line.len();
    }
    regions.extend(
        [start..body.end, tail]
            .into_iter()
            .filter(|range| !range.is_empty()),
    );
    regions
}

fn document_body(source: &str) -> Option<(usize, usize)> {
    let start = source.find("\n\\begin{document}\n")? + 1;
    let end = source.rfind("\n\\end{document}")? + 1;
    (start < end
        && !source[..start].contains(r"\begin")
        && source[end + r"\end{document}".len()..].trim().is_empty())
    .then_some((start, end))
}

/// Intersect sorted ranges without visiting the offscreen prefix. The prefix
/// maximum preserves nested ranges that start above the viewport.
pub(super) struct Ranges<T> {
    entries: Vec<(Range<usize>, T)>,
    prefix_end: Vec<usize>,
}

impl<T> Ranges<T> {
    fn new(entries: impl IntoIterator<Item = (Range<usize>, T)>) -> Self {
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_by_key(|(range, _)| range.start);
        let mut end = 0;
        let prefix_end = entries
            .iter()
            .map(|(range, _)| {
                end = end.max(range.end);
                end
            })
            .collect();
        Self {
            entries,
            prefix_end,
        }
    }

    pub fn intersecting<'a>(
        &'a self,
        range: &'a Range<usize>,
    ) -> impl Iterator<Item = &'a (Range<usize>, T)> + 'a {
        let first = self.prefix_end.partition_point(|end| *end <= range.start);
        self.entries[first..]
            .iter()
            .take_while(|(entry, _)| entry.start < range.end)
            .filter(|(entry, _)| entry.end > range.start)
    }
}

#[derive(Default)]
pub(super) struct IndexCache {
    pub ready: Option<(u64, Rc<DocumentIndex>)>,
    pub pending: Option<(u64, Rope)>,
    pub building: bool,
    pub requested_revision: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_query_includes_outer_spans_and_excludes_offscreen_siblings() {
        let index = Ranges::new([(0..2, 0), (4..80, 1), (5..7, 2), (20..24, 3), (40..45, 4)]);
        let visible: Vec<_> = index
            .intersecting(&(18..39))
            .map(|(_, value)| *value)
            .collect();
        assert_eq!(visible, [1, 3]);
    }

    #[test]
    fn paragraph_regions_keep_tex_preamble_and_display_formula_offsets() {
        let mut document =
            String::from("\\documentclass{article}\n\\newcommand{\\Foo}{x}\n\\begin{document}\n");
        document.push_str(&"A paragraph with $\\Foo^2$.\n\n".repeat(3000));
        let start = document.len();
        let formula = "$$\n\\frac{a}{b}\n\n+c\n$$";
        document.push_str(formula);
        document.push_str("\n\n\\end{document}\n");
        let regions = index_regions(&document, false);
        assert!(regions.len() > 2);
        assert!(regions
            .iter()
            .any(|range| range.start <= start && start + formula.len() <= range.end));
        let index = DocumentIndex::parse(document, false);
        assert_eq!(index.definitions_before(start).count(), 1);
        assert_eq!(
            index
                .formulas
                .intersecting(&(start..start + formula.len()))
                .count(),
            1
        );
    }

    #[test]
    fn indexed_prelude_keeps_grouped_definitions_local() {
        let source = r"\newcommand{\Outer}{a} {\newcommand{\Inner}{b}} $\Outer$";
        let index = DocumentIndex::parse(source.to_owned(), false);
        let definitions: Vec<_> = index
            .definitions_before(source.len())
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(definitions, [r"\newcommand{\Outer}{a}"]);
    }

    #[test]
    fn reference_definitions_keep_shared_markdown_context() {
        let source = format!(
            "[label][reference]\n\n{}\n[reference]: https://example.com\n",
            "Paragraph.\n\n".repeat(6000)
        );
        assert_eq!(index_regions(&source, true), [0..source.len()]);
        let index = DocumentIndex::parse(source, true);
        assert_eq!(
            index.markdown_in(&(0..20), 0).links[0].1,
            "https://example.com"
        );
    }

    #[test]
    fn indexes_formulas_beyond_the_old_document_limit() {
        let mut source = "**word** and $x^2$.\n\n".repeat(20000);
        source.push_str(&"filler \n\n".repeat(16000));
        let tail = source.len();
        assert!(tail > 512 * 1024);
        source.push_str("**tail** and $y^2$.\n");
        let range = tail..source.len();
        let index = DocumentIndex::parse(source, true);
        assert_eq!(index.formulas.intersecting(&range).count(), 1);
        assert_eq!(index.markdown_in(&range, 0).symbols.len(), 2);
    }
}
