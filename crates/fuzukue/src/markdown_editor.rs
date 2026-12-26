//! Source coordinates for editable Markdown. Parsing and caret contact are
//! independent of the input buffer and rendering backend.

use std::{collections::HashMap, ops::Range};

use markdown::mdast::Node;

#[path = "markdown_editor/projection.rs"]
mod projection;
pub(crate) use projection::markdown_projection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Style {
    Heading(u8),
    Emphasis,
    Strong,
    Strike,
    Underline,
    InlineCode,
    Code,
    Quote,
    Link,
    TableHeader,
}

#[derive(Clone, Debug)]
pub(crate) struct Symbol {
    pub range: Range<usize>,
    pub replacement: String,
    pub reveal: Option<Range<usize>>,
}

/// Only these leaves can contribute edges to prose spacing. Code, link
/// destinations and block math keep their literal source geometry.
pub(crate) enum Inline {
    Text(Range<usize>),
    Math(Range<usize>),
}

#[derive(Default)]
pub(crate) struct Markdown {
    pub inlines: Vec<Inline>,
    pub symbols: Vec<Symbol>,
    pub styles: Vec<(Range<usize>, Style)>,
    pub links: Vec<(Range<usize>, String)>,
    pub math_exclusions: Vec<Range<usize>>,
    #[allow(dead_code)] // Only the Workbench viewport index needs the block boundaries.
    pub blocks: Vec<Range<usize>>,
}

impl Markdown {
    pub fn parse(source: &str) -> Self {
        let Some(root) = parse_ast(source) else {
            return Self::default();
        };
        let definitions = root
            .children()
            .into_iter()
            .flatten()
            .filter_map(|node| {
                let Node::Definition(definition) = node else {
                    return None;
                };
                Some((definition.identifier.as_str(), definition.url.as_str()))
            })
            .collect::<HashMap<_, _>>();
        let mut markdown = Self {
            blocks: root
                .children()
                .into_iter()
                .flatten()
                .filter_map(node_range)
                .collect(),
            ..Self::default()
        };
        markdown.visit(&root, source, &definitions, 0, None);
        markdown
            .symbols
            .sort_by_key(|symbol| (symbol.range.start, symbol.range.end));
        markdown.symbols.dedup_by(|a, b| a.range == b.range);
        markdown
    }

    fn symbol(&mut self, range: Range<usize>, replacement: impl Into<String>) {
        if !range.is_empty() {
            self.symbols.push(Symbol {
                reveal: None,
                range,
                replacement: replacement.into(),
            });
        }
    }

    fn delimited(&mut self, range: Range<usize>, left: usize, right: usize, style: Style) {
        if range.len() < left + right {
            return;
        }
        self.symbol(range.start..range.start + left, "");
        self.symbol(range.end - right..range.end, "");
        self.styles
            .push((range.start + left..range.end - right, style));
    }

    fn link(&mut self, range: Range<usize>, label: Range<usize>, url: &str, source: &str) {
        if source[range.clone()].starts_with('[') {
            self.symbol(range.start..label.start, "");
            self.symbol(label.end..range.end, "");
            self.math_exclusions.push(label.end..range.end);
        } else if source[range.clone()].starts_with('<') {
            self.symbol(range.start..range.start + 1, "");
            self.symbol(range.end - 1..range.end, "");
        }
        self.styles.push((label.clone(), Style::Link));
        self.links.push((label, url.to_owned()));
    }

    fn visit(
        &mut self,
        node: &Node,
        source: &str,
        definitions: &HashMap<&str, &str>,
        quotes: usize,
        list: Option<usize>,
    ) {
        let Some(range) = node_range(node) else {
            return;
        };
        let group = range.clone();
        let raw = &source[range.clone()];
        let child_range = || {
            let children = node.children()?;
            Some(node_range(children.first()?)?.start..node_range(children.last()?)?.end)
        };
        let first_symbol = self.symbols.len();
        match node {
            Node::Text(_) => self.inlines.push(Inline::Text(range)),
            Node::InlineMath(_) => self.inlines.push(Inline::Math(range)),
            Node::Strong(_) => self.delimited(range, 2, 2, Style::Strong),
            Node::Emphasis(_) => self.delimited(range, 1, 1, Style::Emphasis),
            Node::Delete(_) => {
                let width = raw.bytes().take_while(|byte| *byte == b'~').count();
                self.delimited(range, width, width, Style::Strike);
            }
            Node::InlineCode(_) => {
                let width = raw.bytes().take_while(|byte| *byte == b'`').count();
                self.math_exclusions.push(range.clone());
                // CommonMark removes one space from both sides of a padded code span.
                let body = &raw[width..raw.len() - width];
                let padded = body.starts_with(' ')
                    && body.ends_with(' ')
                    && body.bytes().any(|byte| byte != b' ');
                let width = width + usize::from(padded);
                self.delimited(range, width, width, Style::InlineCode);
            }
            Node::Code(_) => {
                self.math_exclusions.push(range.clone());
                self.code_block(range, source);
                return;
            }
            Node::Yaml(_) | Node::Html(_) => self.math_exclusions.push(range),
            Node::Link(link) => {
                if let Some(label) = child_range() {
                    self.link(range, label, &link.url, source);
                }
            }
            Node::LinkReference(link) => {
                if let Some((label, url)) =
                    child_range().zip(definitions.get(link.identifier.as_str()))
                {
                    self.link(range, label, url, source);
                }
            }
            Node::Definition(_) => {
                self.math_exclusions.push(range.clone());
                for line in lines(range, source) {
                    self.symbol(line, "");
                }
            }
            Node::Heading(heading) => {
                if let Some(body) = child_range() {
                    self.styles
                        .push((body.clone(), Style::Heading(heading.depth)));
                    self.symbol(range.start..body.start, "");
                    for line in lines(body.end..range.end, source) {
                        self.symbol(line, "");
                    }
                } else {
                    self.symbol(range, "");
                }
            }
            Node::Blockquote(_) => {
                self.styles.push((range.clone(), Style::Quote));
                let first = range.start;
                for line in lines(range, source) {
                    // The first line starts at this quote's marker. Subsequent
                    // lines can include ancestor markers or be lazy continuations.
                    let skip = if line.start == first { 0 } else { quotes };
                    if let Some(marker) = quote_marker(&source[line.clone()], skip) {
                        self.symbol(line.start + marker.start..line.start + marker.end, "│ ");
                    }
                }
            }
            Node::ListItem(item) => {
                let marker_end = raw.find([' ', '\t', '\n']).unwrap_or(raw.len());
                let space = raw[marker_end..]
                    .bytes()
                    .take_while(|byte| matches!(byte, b' ' | b'\t'))
                    .count();
                let mut end = range.start + marker_end + space;
                let replacement = if let Some(checked) = item.checked {
                    if let Some(task_end) = source[end..range.end]
                        .strip_prefix('[')
                        .and_then(|tail| tail.find(']').map(|close| end + close + 2))
                    {
                        end = task_end
                            + source[task_end..range.end]
                                .bytes()
                                .take_while(|byte| matches!(byte, b' ' | b'\t'))
                                .count();
                    }
                    if checked {
                        "☑ ".to_owned()
                    } else {
                        "☐ ".to_owned()
                    }
                } else if let Some(number) = list {
                    format!("{number}. ")
                } else {
                    "• ".to_owned()
                };
                self.symbol(range.start..end, replacement);
            }
            Node::Table(table) => {
                if let Some(header) = table.children.first().and_then(node_range) {
                    self.styles.push((header.clone(), Style::TableHeader));
                    let after = header.end
                        + source[header.end..range.end]
                            .find('\n')
                            .map_or(0, |newline| newline + 1);
                    if let Some(separator) = lines(after..range.end, source).next() {
                        self.symbol(separator, "");
                    }
                }
            }
            Node::TableRow(_) => self.table_pipes(range, source),
            Node::ThematicBreak(_) => self.symbol(range, "────────"),
            _ => {}
        }

        // Record the parser's enclosing range before visiting nested spans.
        // Fences are independent: each opens only on its own line.
        if matches!(
            node,
            Node::Strong(_)
                | Node::Emphasis(_)
                | Node::Delete(_)
                | Node::InlineCode(_)
                | Node::Link(_)
                | Node::LinkReference(_)
                | Node::Heading(_)
                | Node::ListItem(_)
        ) {
            for symbol in &mut self.symbols[first_symbol..] {
                symbol.reveal = Some(group.clone());
            }
        }
        if let Some(children) = node.children() {
            let quotes = quotes + usize::from(matches!(node, Node::Blockquote(_)));
            let start = if let Node::List(list) = node {
                list.start
            } else {
                None
            };
            for (index, child) in children.iter().enumerate() {
                self.visit(
                    child,
                    source,
                    definitions,
                    quotes,
                    start.map(|start| start as usize + index),
                );
            }
        }
    }

    fn table_pipes(&mut self, range: Range<usize>, source: &str) {
        let mut escaped = false;
        for (index, byte) in source[range.clone()].bytes().enumerate() {
            if byte == b'|' && !escaped {
                let start = range.start + index;
                self.symbol(start..start + 1, "│");
            }
            escaped = byte == b'\\' && !escaped;
        }
    }

    fn code_block(&mut self, range: Range<usize>, source: &str) {
        let mut rows = lines(range.clone(), source);
        let Some(first) = rows.next() else { return };
        let raw = &source[first.clone()];
        let fence = raw
            .bytes()
            .next()
            .filter(|byte| matches!(byte, b'`' | b'~'));
        let Some(fence) = fence else {
            self.styles.push((range, Style::Code));
            return;
        };
        let width = raw.bytes().take_while(|byte| *byte == fence).count();
        self.symbol(first, "");
        let mut rows = rows.peekable();
        while let Some(row) = rows.next() {
            let raw = &source[row.clone()];
            let body = raw.trim_start_matches([' ', '\t', '>']);
            let count = body.bytes().take_while(|byte| *byte == fence).count();
            if rows.peek().is_none() && count >= width && body[count..].trim().is_empty() {
                self.symbol(row.end - body.len()..row.end, "");
            } else {
                self.styles.push((row, Style::Code));
            }
        }
    }
}

pub(super) fn parse_ast(source: &str) -> Option<Node> {
    // An unfinished fence inside a list can panic in markdown 1.0.0.
    std::panic::catch_unwind(|| {
        let mut options = markdown::ParseOptions::gfm();
        options.constructs.frontmatter = true;
        options.constructs.math_text = true;
        options.constructs.math_flow = true;
        gpui_kit::base::text::parse_markdown_ast(source, &options).ok()
    })
    .ok()
    .flatten()
}

pub(super) fn node_range(node: &Node) -> Option<Range<usize>> {
    let position = node.position()?;
    Some(position.start.offset..position.end.offset)
}

fn lines(range: Range<usize>, source: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    source[range.clone()]
        .split_inclusive('\n')
        .scan(range.start, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some(start..start + line.trim_end_matches(['\n', '\r']).len())
        })
}

fn quote_marker(line: &str, skip: usize) -> Option<Range<usize>> {
    let mut position = 0;
    for index in 0..=skip {
        let tail = &line[position..];
        position += tail.len() - tail.trim_start_matches([' ', '\t']).len();
        let start = position;
        let tail = line[position..].strip_prefix('>')?;
        position += 1 + usize::from(tail.starts_with([' ', '\t']));
        if index == skip {
            return Some(start..position);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symbols(source: &str) -> Vec<(&str, String)> {
        Markdown::parse(source)
            .symbols
            .into_iter()
            .map(|symbol| (&source[symbol.range], symbol.replacement))
            .collect()
    }

    #[test]
    fn nested_links_emphasis_and_math_keep_independent_ranges() {
        let source = "near [**bold $x$** and *tilt*](https://example.com) far";
        let result = Markdown::parse(source);
        assert_eq!(
            symbols(source)
                .into_iter()
                .map(|(raw, _)| raw)
                .collect::<Vec<_>>(),
            ["[", "**", "**", "*", "*", "](https://example.com)"]
        );
        assert_eq!(
            &source[result.links[0].0.clone()],
            "**bold $x$** and *tilt*"
        );
        assert!(result.styles.iter().any(|(range, style)| {
            *style == Style::Strong && &source[range.clone()] == "bold $x$"
        }));
        let math = source.find("$x$").unwrap();
        assert!(!result
            .math_exclusions
            .iter()
            .any(|range| range.contains(&math)));
    }

    #[test]
    fn block_and_code_markers_have_separate_source_ranges() {
        let source = "# Heading\n\n> - `$raw$`\n\n```tex\n$also_raw$\n```\n\n~~strike~~";
        let actual = symbols(source);
        assert_eq!(
            actual.iter().map(|(raw, _)| *raw).collect::<Vec<_>>(),
            ["# ", "> ", "- ", "`", "`", "```tex", "```", "~~", "~~"]
        );
        assert_eq!(actual[2].1, "• ");
        let result = Markdown::parse(source);
        assert_eq!(result.math_exclusions.len(), 2);
        assert!(result.styles.iter().any(|(range, style)| {
            *style == Style::InlineCode && &source[range.clone()] == "$raw$"
        }));
        assert!(result.styles.iter().any(|(range, style)| {
            *style == Style::Code && &source[range.clone()] == "$also_raw$"
        }));
    }

    #[test]
    fn gfm_table_preserves_cell_source_ranges() {
        let source = "| **x** | `a\\|b` |\n| --- | --- |\n| c | d |";
        let result = Markdown::parse(source);
        assert!(result
            .styles
            .iter()
            .any(|(_, style)| *style == Style::TableHeader));
        assert!(result
            .symbols
            .iter()
            .any(|symbol| &source[symbol.range.clone()] == "| --- | --- |"));
    }
}
