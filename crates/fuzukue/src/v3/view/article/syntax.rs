//! Read the syntax tree only. Blog posts are often child modules: evaluating
//! them in isolation would require the site's code and its render context.
use crate::markdown_editor::{Markdown, Style, Symbol};
use std::{ops::Range, sync::Arc};
use yu_syntax::{SyntaxEnvironment, SyntaxKind as K, SyntaxNode};

pub(in crate::view) fn parse(source: &str) -> SyntaxNode {
    let source: Arc<str> = source.into();
    let header = yu_syntax::scan_header(source.clone());
    yu_syntax::parse_file(
        source,
        Arc::new(header),
        Arc::new(SyntaxEnvironment::empty()),
    )
    .source_root()
    .syntax()
    .clone()
}

fn bytes(node: &SyntaxNode) -> Range<usize> {
    let range = node.text_range();
    range.start().into()..range.end().into()
}

// A blank line can occur inside a literal example. Use the grammar for
// quoting, indentation and incomplete fences instead of counting markers.
pub(in crate::view) fn inside_code_fence(original: &str, cursor: usize, insertion: usize) -> bool {
    if !original.contains("```") {
        return false;
    }
    let source = original.trim_start_matches('\u{feff}');
    let offset = original.len() - source.len();
    parse(source).descendants().any(|node| {
        if node.kind() != K::YmCodeFence {
            return false;
        }
        let span = bytes(&node);
        let range = span.start + offset..span.end + offset;
        range.contains(&cursor) || range.contains(&insertion)
    })
}

// Parse only when requested, using the original editor byte offsets.
pub(in crate::view) fn paper_headings(original: &str) -> Vec<(usize, usize, String)> {
    let source = original.trim_start_matches('\u{feff}');
    let prefix = original.len() - source.len();
    parse(source)
        .descendants()
        .filter(|node| node.kind() == K::YmHeading)
        .filter_map(|node| {
            let span = bytes(&node);
            let (head, title) = source.get(span.clone())?.split_once([' ', '\t'])?;
            let level = head.bytes().take_while(|&b| b == b'#').count();
            let offset = prefix + span.end - title.trim_start().len();
            let title = title.trim();
            (level > 0 && !title.is_empty()).then(|| (offset, level, title.to_owned()))
        })
        .collect()
}

#[test]
fn contents_uses_heading_nodes_not_fenced_examples_or_labels() {
    let s =
        "\u{feff}...\r\n\r\n#:start はじめに\r\n\r\n```\r\n# サンプル\r\n```\r\n\r\n## 詳細\r\n";
    let headings = paper_headings(s);
    assert_eq!(
        headings,
        vec![
            (s.find("はじめに").unwrap(), 1, "はじめに".to_owned()),
            (s.find("詳細").unwrap(), 2, "詳細".to_owned())
        ]
    );
}

#[derive(Default, Debug)]
pub(super) struct Header {
    pub start: Option<usize>,
    pub title: Option<(String, Range<usize>)>,
    pub date: Option<String>,
    pub draft: Option<bool>,
    pub journal: bool,
    pub blog: bool,
}

impl Header {
    pub fn detect(source: &str) -> Option<Self> {
        let source_start = source.trim_start_matches('\u{feff}').trim_start();
        let bare = source_start
            .lines()
            .next()
            .is_some_and(|s| s.trim_end() == "...");
        // Cheap rejection for ordinary papers, including use std::mark::article::*.
        if !bare
            && !source_start.lines().any(|line| {
                line.trim_start().starts_with("article") || line.contains(".write_blog")
            })
        {
            return None;
        }
        let header = Self::read(source, None);
        (header.blog || (bare && header.start.is_some())).then_some(header)
    }

    pub fn read(original: &str, previous_body: Option<&ropey::Rope>) -> Self {
        // The lexer would recover the entire first statement as an error
        // if fed the BOM. All editor offsets include the original bytes.
        let source = original.strip_prefix('\u{feff}').unwrap_or(original);
        let offset = original.len() - source.len();
        let root = parse(source);
        let mut header = Self::default();
        for item in root.children() {
            if item.kind() == K::Manuscript {
                // Keep the original marker, its line ending and at most one
                // separator line outside Select All. Other blank lines belong
                // to the author. A marker at EOF needs a newline first.
                let at = bytes(&item).start;
                if let Some((_, rest)) = source[at..].split_once('\n') {
                    // Editing only the title must not hide a leading newline
                    // typed in an initially empty body or reset its undo stack.
                    let rest = if previous_body.is_some_and(|body| body == rest) {
                        rest
                    } else {
                        rest.strip_prefix("\r\n")
                            .or_else(|| rest.strip_prefix('\n'))
                            .unwrap_or(rest)
                    };
                    header.start = Some(original.len() - rest.len());
                }
                break;
            }
            if item.kind() != K::OperatorChain {
                continue;
            }
            let Some(fields) = item
                .descendants()
                .find(|n| n.kind() == K::BracedStatementBlockExpression)
            else {
                continue;
            };
            let call = item
                .descendants_with_tokens()
                .filter_map(|e| e.into_token())
                .take_while(|t| t.text_range().start() < fields.text_range().start())
                .filter(|t| {
                    !matches!(
                        t.kind(),
                        K::Whitespace | K::Newline | K::BlockComment | K::LineComment
                    )
                })
                .map(|t| {
                    &source[usize::from(t.text_range().start())..usize::from(t.text_range().end())]
                })
                .collect::<Vec<_>>();
            match call.as_slice() {
                ["article", "manuscript", "::", "get", "(", ")"] => header.journal = true,
                ["manuscript", "::", "get", "(", ")", ".", "write_blog"] => {}
                _ => continue,
            }
            header.blog = true;
            // Literal fields are for display and navigation only. Never
            // serialize the record back: expressions, comments, extra fields,
            // and even incompletely edited values are all valid editor input.
            for field in fields.children().filter(|n| n.kind() == K::Statement) {
                let Some((name, value)) = source[bytes(&field)].split_once(':') else {
                    continue;
                };
                let raw = value.trim();
                match name.trim() {
                    "title" => {
                        if let Some(title) = literal(&field, raw) {
                            let end =
                                offset + bytes(&field).end - (value.len() - value.trim_end().len());
                            header.title = Some((title, end - raw.len() + 1..end - 1));
                        }
                    }
                    "date" => header.date = literal(&field, raw),
                    "draft" => header.draft = raw.parse().ok(),
                    _ => {}
                }
            }
        }
        header
    }
}

// Only direct quoted strings have an editable title span. Escapes are
// decoded for display; their full spelling stays selected in the source.
fn literal(field: &SyntaxNode, raw: &str) -> Option<String> {
    let literal = field
        .descendants()
        .find(|node| node.kind() == K::StringLiteral)?;
    if bytes(&literal).len() != raw.len()
        || !raw.starts_with('"')
        || !raw.ends_with('"')
        || raw.len() < 2
    {
        return None;
    }
    let mut value = String::new();
    for token in literal
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
    {
        match token.kind() {
            K::StringStart | K::StringEnd if token.text() == "\"" => {}
            K::StringText => value.push_str(token.text()),
            K::StringEscapeLead | K::StringEscapeUnicodeStart | K::StringEscapeUnicodeEnd => {}
            K::StringEscapeUnicodeHex => {
                value.push(char::from_u32(u32::from_str_radix(token.text(), 16).ok()?)?)
            }
            K::StringEscapeSimple => value.push(match token.text() {
                "\\" => '\\',
                "\"" => '"',
                "t" => '\t',
                "n" => '\n',
                "r" => '\r',
                _ => return None,
            }),
            _ => return None,
        }
    }
    Some(value)
}

// The synthetic marker exists only while parsing a slice. GPUI ranges always
// point into the unmodified body, in UTF-8 bytes.
const MARKER: &str = "...\n";

// GPUI requests a fresh projection when the viewport moves or its fonts
// change. Only the editor's document revision invalidates Yumark syntax.
#[derive(Default)]
pub(super) struct MarkupCache {
    revision: Option<u64>,
    spans: Markdown,
}

impl MarkupCache {
    pub(super) fn for_view(&mut self, body: &ropey::Rope, revision: u64) -> Markdown {
        if self.revision != Some(revision) {
            self.spans = markup(&body.to_string());
            self.revision = Some(revision);
        }
        // Keep presentation-specific changes, such as extracting code ranges
        // and resolving dark theme colors, out of the cached syntax.
        Markdown {
            symbols: self.spans.symbols.clone(),
            styles: self.spans.styles.clone(),
            ..Default::default()
        }
    }
}

pub(super) fn markup(body: &str) -> Markdown {
    let root = parse(&format!("{MARKER}{body}"));
    let mut out = Markdown::default();
    for node in root.descendants() {
        let kind = node.kind();
        let span = bytes(&node);
        if span.start < MARKER.len() || span.is_empty() {
            continue;
        }
        let span = span.start - MARKER.len()..span.end - MARKER.len();
        let raw = &body[span.clone()];
        let mut marker = |range, replacement: &str| {
            out.symbols.push(Symbol {
                range,
                replacement: replacement.into(),
                reveal: Some(span.clone()),
            });
        };
        match kind {
            K::YmHeading => {
                if node.children().any(|n| n.kind() == K::Error) {
                    continue;
                }
                let Some((head, title)) = raw.split_once([' ', '\t']) else {
                    continue;
                };
                let depth = head.bytes().take_while(|b| *b == b'#').count();
                let start = span.end - title.trim_start_matches([' ', '\t']).len();
                if depth > 0 && start < span.end {
                    marker(span.start..start, "");
                    out.styles
                        .push((start..span.end, Style::Heading(depth.min(6) as u8)));
                }
            }
            K::YmListItem if raw.starts_with("- ") || raw.starts_with("+ ") => {
                marker(span.start..span.start + 2, "• ");
            }
            K::YmCodeFence => out.styles.push((span, Style::Code)),
            K::YmQuoteBlock => out.styles.push((span, Style::Quote)),
            K::YmInlineCode | K::YmStrong | K::YmEmphasis | K::YmInlineLink | K::YmInlineRef => {
                // Recovery nodes and multiline delimiters stay literal. A
                // broken construct must not swallow the next line of prose.
                if raw.contains(['\n', '\r'])
                    || node.last_token().is_none_or(|t| t.kind() == K::Missing)
                    || node.children().any(|n| n.kind() == K::Error)
                {
                    continue;
                }
                let (style, left, right) = match kind {
                    K::YmInlineCode => (Style::InlineCode, 1, 1),
                    K::YmStrong => (Style::Strong, 2, 2),
                    K::YmEmphasis => (Style::Emphasis, 1, 1),
                    K::YmInlineLink if raw.ends_with(')') => {
                        let Some(label) = node.children().find(|n| n.kind() == K::YmDoc) else {
                            continue;
                        };
                        (Style::Link, 1, bytes(&node).end - bytes(&label).end)
                    }
                    K::YmInlineRef if raw.ends_with(']') => {
                        // Only abbreviate the known one-document form. An
                        // extra argument or an unclosed command stays visible.
                        let Some(arg) = node
                            .children()
                            .find(|n| n.kind() == K::InlineDocumentExpression)
                        else {
                            continue;
                        };
                        if bytes(&arg).end != bytes(&node).end {
                            continue;
                        }
                        let name = &raw[..span.len() - bytes(&arg).len()];
                        let style = match name {
                            "\\strong" => Style::Strong,
                            "\\em" => Style::Emphasis,
                            "\\del" => Style::Strike,
                            "\\ins" => Style::Underline,
                            "\\subhead(2)" => Style::Heading(2),
                            "\\subhead(3)" => Style::Heading(3),
                            _ => continue,
                        };
                        (style, name.len() + 1, 1)
                    }
                    K::YmInlineRef if matches!(raw, "\\more()" | "\\cut()" | "\\rule()") => {
                        // A whole-command replacement must open at either end:
                        // otherwise the next arrow would jump right over it.
                        out.symbols.push(Symbol {
                            range: span,
                            replacement: if raw == "\\rule()" {
                                "────────".into()
                            } else {
                                format!("── {} ──", tr!("v3-article-more"))
                            },
                            reveal: None,
                        });
                        continue;
                    }
                    _ => continue,
                };
                if left + right < span.len() {
                    let inner = span.start + left..span.end - right;
                    marker(span.start..inner.start, "");
                    marker(inner.end..span.end, "");
                    out.styles.push((inner, style));
                }
            }
            _ => {}
        }
    }
    // A parent's closing delimiter is emitted before its nested commands.
    out.symbols.sort_by_key(|s| s.range.start);
    out
}
