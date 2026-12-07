//! Lossless boundaries for the experimental rich document format.

pub mod chat;
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub line: usize,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub attributes: BTreeMap<String, String>,
    pub range: Range<usize>,
    pub content_range: Range<usize>,
    pub children: Vec<Element>,
    pub line: usize,
}
impl Element {
    pub fn id(&self) -> Option<&str> {
        self.attributes.get("id").map(String::as_str)
    }
    pub fn raw<'a>(&self, source: &'a str) -> &'a str {
        &source[self.range.clone()]
    }
    pub fn content<'a>(&self, source: &'a str) -> &'a str {
        &source[self.content_range.clone()]
    }
    pub fn known(&self) -> bool {
        matches!(
            self.name.as_str(),
            "grid"
                | "cell"
                | "focus"
                | "markdown"
                | "sticky"
                | "mechanism"
                | "node"
                | "edge"
                | "materials"
                | "tabs"
                | "tab"
                | "reader"
                | "section"
                | "details"
                | "figure"
                | "anchor"
                | "views"
                | "view"
                | "filters"
                | "filter"
                | "tags"
                | "tag"
        )
    }
}

#[derive(Debug, Clone)]
pub struct Document {
    pub source: String,
    pub elements: Vec<Element>,
    pub diagnostics: Vec<Diagnostic>,
    /// Source ranges the parser could not interpret. Render these verbatim.
    pub opaque_ranges: Vec<Range<usize>>,
    ids: BTreeMap<String, Option<usize>>,
}

/// The text, raw source, and child elements in a contiguous document region.
pub enum Part<'a> {
    Markdown(Range<usize>),
    Opaque(Range<usize>),
    Element(&'a Element),
}

#[derive(Debug)]
struct Line<'a> {
    text: &'a str,
    start: usize,
    end: usize,
    number: usize,
    active: bool,
}
#[derive(Debug)]
enum TagLine {
    Open(String, BTreeMap<String, String>, bool),
    Close(String),
    Invalid(String),
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}
fn parse_tag(s: &str) -> Option<TagLine> {
    let s = s.trim();
    let (closing, rest) = if let Some(rest) = s.strip_prefix("</fuzukue:") {
        (true, rest)
    } else if let Some(rest) = s.strip_prefix("<fuzukue:") {
        (false, rest)
    } else {
        return None;
    };
    let n = rest.find(|c: char| !name_char(c)).unwrap_or(rest.len());
    if n == 0 {
        return Some(TagLine::Invalid("invalid element name".into()));
    }
    let name = rest[..n].to_string();
    let mut rest = &rest[n..];
    if closing {
        return Some(if rest.trim() == ">" {
            TagLine::Close(name)
        } else {
            TagLine::Invalid("invalid closing tag".into())
        });
    }
    let mut attrs = BTreeMap::new();
    loop {
        rest = rest.trim_start();
        if rest == ">" {
            return Some(TagLine::Open(name, attrs, false));
        }
        if rest == "/>" {
            return Some(TagLine::Open(name, attrs, true));
        }
        let n = rest.find(|c: char| !name_char(c)).unwrap_or(rest.len());
        if n == 0 {
            return Some(TagLine::Invalid("invalid attribute or tag ending".into()));
        }
        let key = &rest[..n];
        rest = &rest[n..];
        let Some(value) = rest.strip_prefix("=\"") else {
            return Some(TagLine::Invalid("expected attribute=\"value\"".into()));
        };
        let Some(end) = value.find('"') else {
            return Some(TagLine::Invalid("unterminated attribute".into()));
        };
        let raw = &value[..end];
        let mut decoded = String::new();
        let mut parts = raw;
        while !parts.is_empty() {
            if let Some(next) = parts.strip_prefix("&amp;") {
                decoded.push('&');
                parts = next;
            } else if let Some(next) = parts.strip_prefix("&lt;") {
                decoded.push('<');
                parts = next;
            } else if let Some(next) = parts.strip_prefix("&quot;") {
                decoded.push('"');
                parts = next;
            } else {
                let c = parts.chars().next().unwrap();
                if c == '&' || c == '<' {
                    return Some(TagLine::Invalid("invalid attribute escape".into()));
                }
                decoded.push(c);
                parts = &parts[c.len_utf8()..];
            }
        }
        if attrs.insert(key.to_string(), decoded).is_some() {
            return Some(TagLine::Invalid("duplicate attribute".into()));
        }
        rest = &value[end + 1..];
        if !rest.starts_with(char::is_whitespace) && rest != ">" && rest != "/>" {
            return Some(TagLine::Invalid(
                "attributes must be separated by whitespace".into(),
            ));
        }
    }
}

fn lines(source: &str) -> Vec<Line<'_>> {
    let mut result = Vec::new();
    let mut offset = 0;
    let mut fence: Option<(u8, usize)> = None;
    let mut math = false;
    for (i, text) in source.split_inclusive('\n').enumerate() {
        let t = text.trim();
        let bytes = t.as_bytes();
        let run = bytes
            .first()
            .filter(|c| **c == b'`' || **c == b'~')
            .map(|c| (*c, bytes.iter().take_while(|x| *x == c).count()));
        let active = fence.is_none() && !math;
        if let Some((ch, len)) = fence {
            if let Some((c, n)) = run {
                if c == ch && n >= len && t[n..].trim().is_empty() {
                    fence = None;
                }
            }
        } else if math {
            if t == "$$" {
                math = false;
            }
        } else if t == "$$" {
            math = true;
        } else if let Some((ch, n)) = run {
            if n >= 3 {
                fence = Some((ch, n));
            }
        }
        result.push(Line {
            text,
            start: offset,
            end: offset + text.len(),
            number: i + 1,
            active,
        });
        offset += text.len();
    }
    result
}

// On a mismatched parent close, leave it for the caller; the unmatched child is
// opaque through that boundary. Thus recovery never invents a closing tag.
fn parse_children(
    lines: &[Line<'_>],
    index: &mut usize,
    parent: Option<&str>,
    diagnostics: &mut Vec<Diagnostic>,
    opaque_ranges: &mut Vec<Range<usize>>,
) -> (Vec<Element>, Option<usize>) {
    let mut elements = Vec::new();
    while *index < lines.len() {
        let line = &lines[*index];
        let tag = if line.active {
            parse_tag(line.text)
        } else {
            None
        };
        match tag {
            Some(TagLine::Close(name)) if parent == Some(name.as_str()) => {
                let end = *index;
                *index += 1;
                return (elements, Some(end));
            }
            Some(TagLine::Close(name)) if parent.is_some() => {
                diagnostics.push(Diagnostic {
                    line: line.number,
                    message: format!("mismatched closing tag: {name}"),
                });
                return (elements, None);
            }
            Some(TagLine::Close(name)) => {
                diagnostics.push(Diagnostic {
                    line: line.number,
                    message: format!("unexpected closing tag: {name}"),
                });
                opaque_ranges.push(line.start..line.end);
                *index += 1;
            }
            Some(TagLine::Invalid(message)) => {
                diagnostics.push(Diagnostic {
                    line: line.number,
                    message,
                });
                opaque_ranges.push(line.start..line.end);
                *index += 1;
            }
            Some(TagLine::Open(name, attributes, empty)) => {
                let start = *index;
                *index += 1;
                if empty {
                    elements.push(Element {
                        name,
                        attributes,
                        range: line.start..line.end,
                        content_range: line.end..line.end,
                        children: vec![],
                        line: line.number,
                    });
                } else {
                    let (children, close) =
                        parse_children(lines, index, Some(&name), diagnostics, opaque_ranges);
                    if let Some(close) = close {
                        elements.push(Element {
                            name,
                            attributes,
                            range: lines[start].start..lines[close].end,
                            content_range: lines[start].end..lines[close].start,
                            children,
                            line: lines[start].number,
                        });
                    } else {
                        diagnostics.push(Diagnostic {
                            line: lines[start].number,
                            message: format!("unclosed element: {name}"),
                        });
                        let end = lines
                            .get(*index)
                            .map_or_else(|| lines.last().unwrap().end, |line| line.start);
                        opaque_ranges.push(lines[start].start..end);
                    }
                }
            }
            None => *index += 1,
        }
    }
    (elements, None)
}
fn walk<'a>(elements: &'a [Element], out: &mut Vec<&'a Element>) {
    for e in elements {
        out.push(e);
        walk(&e.children, out);
    }
}
impl Document {
    pub fn parse(source: impl Into<String>) -> Self {
        let source = source.into();
        let lines = lines(&source);
        let mut diagnostics = Vec::new();
        let mut opaque_ranges = Vec::new();
        let (elements, _) =
            parse_children(&lines, &mut 0, None, &mut diagnostics, &mut opaque_ranges);
        opaque_ranges.sort_unstable_by_key(|range| (range.start, std::cmp::Reverse(range.end)));
        let mut end = 0;
        opaque_ranges.retain(|range| {
            if range.end <= end {
                return false;
            }
            end = range.end;
            true
        });
        let mut all = Vec::new();
        walk(&elements, &mut all);
        let mut ids = BTreeMap::new();
        for element in all {
            if let Some(id) = element.id() {
                if ids.insert(id.to_owned(), Some(element.range.start)).is_some() {
                    ids.insert(id.to_owned(), None);
                    diagnostics.push(Diagnostic {
                        line: element.line,
                        message: format!("duplicate id: {id}"),
                    });
                }
            }
        }
        Self {
            source,
            elements,
            diagnostics,
            opaque_ranges,
            ids,
        }
    }
    pub fn elements(&self) -> Vec<&Element> {
        let mut out = Vec::new();
        walk(&self.elements, &mut out);
        out
    }
    /// A top-level reader element opts the document into the reading layout.
    pub fn reader(&self) -> Option<&Element> {
        self.elements.iter().find(|element| element.name == "reader")
    }

    /// Direct sections with a title and an unambiguous anchor, in reading order.
    pub fn reader_sections(&self) -> impl Iterator<Item = (&str, &str)> {
        self.reader()
            .into_iter()
            .flat_map(|reader| &reader.children)
            .filter_map(|section| {
                if section.name != "section" {
                    return None;
                }
                let id = section.id().filter(|id| !id.trim().is_empty())?;
                let title = section.attributes.get("title")?.trim();
                (!title.is_empty() && self.by_id(id).is_some()).then_some((id, title))
            })
    }

    pub fn by_id(&self, id: &str) -> Option<&Element> {
        let offset = self.ids.get(id).copied().flatten()?;
        let mut elements = self.elements.as_slice();
        loop {
            let index = elements.partition_point(|element| element.range.start <= offset);
            let element = elements.get(index.checked_sub(1)?)?;
            if element.range.start == offset {
                return Some(element);
            }
            elements = &element.children;
        }
    }
    pub fn parts<'a>(&self, range: Range<usize>, children: &'a [Element]) -> Vec<Part<'a>> {
        let mut parts = Vec::new();
        let mut start = range.start;
        let mut opaque = self.opaque_ranges.iter().peekable();
        for child in children.iter().map(Some).chain(std::iter::once(None)) {
            let end = child.map_or(range.end, |child| child.range.start);
            while let Some(raw) = opaque.peek().filter(|raw| raw.start < end) {
                if raw.start >= start && raw.end <= end {
                    if start < raw.start {
                        parts.push(Part::Markdown(start..raw.start));
                    }
                    parts.push(Part::Opaque((*raw).clone()));
                    start = raw.end;
                }
                opaque.next();
            }
            if start < end {
                parts.push(Part::Markdown(start..end));
            }
            if let Some(child) = child {
                parts.push(Part::Element(child));
                start = child.range.end;
            }
        }
        parts
    }

    /// Return the tabs only when the entire container has a valid, lossless shape.
    pub fn tabs<'a>(&self, element: &'a Element) -> Option<&'a [Element]> {
        if element.name != "tabs"
            || element.id().filter(|id| !id.is_empty()).is_none()
            || self.by_id(element.id().unwrap()).is_none()
            || element.children.is_empty()
            || element
                .children
                .iter()
                .any(|tab| tab.id().is_some_and(|id| self.by_id(id).is_none()))
            || element.children.iter().any(|tab| {
                tab.name != "tab"
                    || tab.id().filter(|id| !id.is_empty()).is_none()
                    || tab
                        .attributes
                        .get("label")
                        .filter(|label| !label.is_empty())
                        .is_none()
            })
            || self
                .opaque_ranges
                .iter()
                .any(|range| range.start < element.range.end && range.end > element.range.start)
            || self
                .parts(element.content_range.clone(), &element.children)
                .iter()
                .any(|part| match part {
                    Part::Element(_) => false,
                    Part::Markdown(range) => !self.source[range.clone()].trim().is_empty(),
                    Part::Opaque(_) => true,
                })
        {
            return None;
        }
        Some(&element.children)
    }

    pub fn markdown_events(&self, range: Range<usize>) -> Vec<Event<'_>> {
        let mut opts = Options::empty();
        opts.insert(Options::ENABLE_TABLES | Options::ENABLE_MATH);
        Parser::new_ext(&self.source[range], opts).collect()
    }
    pub fn missing_references(&self) -> Vec<(usize, String)> {
        let all = self.elements();
        let ids: BTreeSet<_> = all.iter().filter_map(|e| e.id()).collect();
        let mut missing = Vec::new();
        for e in &all {
            for key in ["source", "figure", "target", "within", "from", "to"] {
                if let Some(id) = e.attributes.get(key).and_then(|value| {
                    if e.name == "view" && key == "target" {
                        value.strip_prefix('#')
                    } else {
                        Some(value.as_str())
                    }
                }) {
                    if !ids.contains(id) {
                        missing.push((e.line, id.to_owned()));
                    }
                }
            }
            if let Some(list) = e.attributes.get("highlight") {
                for id in list.split_whitespace() {
                    if !ids.contains(id) {
                        missing.push((e.line, id.into()));
                    }
                }
            }
        }
        self.missing_markdown_references(0..self.source.len(), &self.elements, &ids, &mut missing);
        missing
    }

    fn missing_markdown_references(
        &self,
        range: Range<usize>,
        children: &[Element],
        ids: &BTreeSet<&str>,
        missing: &mut Vec<(usize, String)>,
    ) {
        for part in self.parts(range, children) {
            match part {
                Part::Element(element) if element.known() => self.missing_markdown_references(
                    element.content_range.clone(),
                    &element.children,
                    ids,
                    missing,
                ),
                Part::Markdown(range) => {
                    let line = 1 + self.source[..range.start]
                        .bytes()
                        .filter(|b| *b == b'\n')
                        .count();
                    let options = Options::ENABLE_TABLES | Options::ENABLE_MATH;
                    for (event, offset) in
                        Parser::new_ext(&self.source[range.clone()], options).into_offset_iter()
                    {
                        if let Event::Start(Tag::Link { dest_url, .. }) = event {
                            if let Some(id) = dest_url.strip_prefix('#') {
                                if !ids.contains(id) {
                                    let offset = range.start + offset.start;
                                    let lines = self.source[range.start..offset]
                                        .bytes()
                                        .filter(|b| *b == b'\n')
                                        .count();
                                    missing.push((line + lines, id.into()));
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    /// Save normalized coordinates by replacing just the node's opening line.
    pub fn move_node(&self, id: &str, expected: &str, x: f32, y: f32) -> Result<String, String> {
        if ![x, y].into_iter().all(|value| (0.0..=1.0).contains(&value)) {
            return Err("node positions must be between 0 and 1".into());
        }
        let node = self
            .by_id(id)
            .filter(|element| element.name == "node")
            .ok_or("missing or ambiguous node id")?;
        let raw = node.raw(&self.source);
        let first = raw.split_inclusive('\n').next().ok_or("empty node")?;
        let tag = first.trim();
        let suffix = if tag.ends_with("/>") { "/>" } else { ">" };
        let mut attributes = node.attributes.clone();
        attributes.insert("x".into(), format!("{x:.4}"));
        attributes.insert("y".into(), format!("{y:.4}"));
        let mut opening = String::from("<fuzukue:node");
        for (key, value) in attributes {
            let value = value
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('"', "&quot;");
            opening.push_str(&format!(" {key}=\"{value}\""));
        }
        opening.push_str(suffix);
        let replacement = first.replacen(tag, &opening, 1) + &raw[first.len()..];
        self.replace(id, expected, &replacement)
    }

    /// Replace one whole element after checking its old text and the resulting document.
    pub fn replace(&self, id: &str, expected: &str, replacement: &str) -> Result<String, String> {
        if !self.diagnostics.is_empty() {
            return Err("document has parse errors".into());
        }
        let element = self.by_id(id).ok_or("missing or ambiguous id")?;
        if element.raw(&self.source) != expected {
            return Err("element changed concurrently".into());
        }
        let fragment = Self::parse(replacement);
        if !fragment.diagnostics.is_empty()
            || fragment.elements.len() != 1
            || fragment.elements[0].id() != Some(id)
            || fragment.elements[0].range != (0..replacement.len())
        {
            return Err("replacement must be exactly one element with the same id".into());
        }
        let old_ids: BTreeSet<String> = {
            let mut all = Vec::new();
            walk(std::slice::from_ref(element), &mut all);
            all.into_iter()
                .filter_map(|e| e.id().map(str::to_owned))
                .collect()
        };
        let mut source = self.source.clone();
        source.replace_range(element.range.clone(), replacement);
        let updated = Self::parse(source);
        if !updated.diagnostics.is_empty() {
            return Err("replacement has parse errors or duplicate ids".into());
        }
        let new_ids: BTreeSet<_> = updated
            .elements()
            .into_iter()
            .filter_map(|e| e.id().map(str::to_owned))
            .collect();
        if !old_ids.is_subset(&new_ids) {
            return Err("replacement removes an existing id".into());
        }
        for material in self.elements().into_iter().filter(|child| {
            child.name == "materials" && element.content_range.contains(&child.range.start)
        }) {
            let unchanged = material
                .id()
                .and_then(|id| updated.by_id(id))
                .is_some_and(|child| child.raw(&updated.source) == material.raw(&self.source));
            if !unchanged {
                return Err("replace the embedded material by its own id".into());
            }
        }
        if !updated.missing_references().is_empty() {
            return Err("replacement leaves missing references".into());
        }
        Ok(updated.source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_outline_lists_direct_sections_with_unique_anchors() {
        let document = Document::parse(
            r#"<fuzukue:reader title="Paper">
<fuzukue:section id="overview" title="Overview">
[Proof](#proof)
<fuzukue:details id="proof" title="Proof">
<fuzukue:markdown id="calculation">
An inline formula is $x^2$.
</fuzukue:markdown>
</fuzukue:details>
</fuzukue:section>
<fuzukue:section id="notes" title="Notes" />
<fuzukue:section id="notes" title="Duplicate" />
<fuzukue:section id="blank" title=" " />
<fuzukue:section id="appendix" title="Appendix" />
</fuzukue:reader>"#,
        );

        assert_eq!(
            document.reader_sections().collect::<Vec<_>>(),
            [("overview", "Overview"), ("appendix", "Appendix")]
        );
        assert!(document.missing_references().is_empty());
        let proof = document.by_id("proof").unwrap();
        let calculation = document.by_id("calculation").unwrap();
        assert!(proof.content_range.contains(&calculation.range.start));
    }

    #[test]
    fn reader_layout_requires_a_top_level_marker() {
        let document = Document::parse(
            r#"<fuzukue:markdown id="legacy">
<fuzukue:reader title="Nested" />
</fuzukue:markdown>"#,
        );
        assert!(document.reader().is_none());
        assert_eq!(document.reader_sections().count(), 0);
    }

    #[test]
    fn tabs_preserve_nested_content_and_allow_block_replacement() {
        let source = "<fuzukue:tabs id=\"choices\">\n<fuzukue:tab id=\"first\" label=\"First\">\nA\n</fuzukue:tab>\n<fuzukue:tab id=\"second\" label=\"Second\">\n<fuzukue:markdown id=\"target\">\n| x | y |\n| - | - |\n| 1 | 2 |\n\n$x$\n</fuzukue:markdown>\n</fuzukue:tab>\n</fuzukue:tabs>\n";
        let document = Document::parse(source);
        assert!(document.diagnostics.is_empty());
        assert_eq!(
            document
                .tabs(document.by_id("choices").unwrap())
                .unwrap()
                .len(),
            2
        );
        let target = document.by_id("target").unwrap();
        let replacement = "<fuzukue:markdown id=\"target\">\nChanged.\n</fuzukue:markdown>\n";
        let updated = document
            .replace("target", target.raw(source), replacement)
            .unwrap();
        assert_eq!(updated, source.replace(target.raw(source), replacement));
        assert!(Document::parse(updated).by_id("second").is_some());
    }

    #[test]
    fn tabs_can_contain_grids_and_figures_in_materials() {
        let source = "<fuzukue:materials id=\"m\">\n<fuzukue:tabs id=\"t\">\n<fuzukue:tab id=\"a\" label=\"A\">\n<fuzukue:grid id=\"g\">\n<fuzukue:cell id=\"c\">\n<fuzukue:mechanism id=\"figure\">\n<fuzukue:node id=\"n\" label=\"N\"/>\n</fuzukue:mechanism>\n</fuzukue:cell>\n</fuzukue:grid>\n</fuzukue:tab>\n</fuzukue:tabs>\n</fuzukue:materials>\n";
        let document = Document::parse(source);
        assert!(document.diagnostics.is_empty());
        assert!(document.tabs(document.by_id("t").unwrap()).is_some());
        assert!(document
            .by_id("a")
            .unwrap()
            .content_range
            .contains(&document.by_id("n").unwrap().range.start));
    }

    #[test]
    fn invalid_tab_shapes_are_not_interpreted() {
        for source in [
            "<fuzukue:tabs id=\"t\">\n<fuzukue:tab id=\"a\">\nA\n</fuzukue:tab>\n</fuzukue:tabs>\n",
            "<fuzukue:tabs id=\"t\">\nstray text\n<fuzukue:tab id=\"a\" label=\"A\">\nA\n</fuzukue:tab>\n</fuzukue:tabs>\n",
        ] {
            let document = Document::parse(source);
            let container = document.by_id("t").unwrap();
            assert!(document.tabs(container).is_none());
            assert_eq!(container.raw(source), source);
        }
    }

    #[test]
    fn fictional_sample_keeps_materials_when_body_is_replaced() {
        let source = include_str!("../../../examples/rich-document/drug-a.md");
        let document = Document::parse(source);
        assert!(
            document.diagnostics.is_empty(),
            "{:?}",
            document.diagnostics
        );
        assert!(document.missing_references().is_empty());
        let intro = document.by_id("intro").unwrap();
        let material = document.by_id("ref-binding").unwrap().raw(source);
        let replacement = "<fuzukue:markdown id=\"intro\">\n変更した仮説。\n</fuzukue:markdown>\n";
        let updated = document
            .replace("intro", intro.raw(source), replacement)
            .unwrap();
        let reparsed = Document::parse(updated);
        assert_eq!(
            reparsed.by_id("ref-binding").unwrap().raw(&reparsed.source),
            material
        );
        assert!(reparsed.by_id("binding").is_some());
    }

    #[test]
    fn moved_node_round_trips_without_changing_other_elements() {
        let source = include_str!("../../../examples/rich-document/drug-a.md");
        let document = Document::parse(source);
        let before = document.by_id("drug-a").unwrap();
        let updated = document
            .move_node("drug-a", before.raw(source), 0.25, 0.75)
            .unwrap();
        assert!(updated.starts_with(&source[..before.range.start]));
        assert!(updated.ends_with(&source[before.range.end..]));
        let reloaded = Document::parse(updated);
        let node = reloaded.by_id("drug-a").unwrap();
        assert_eq!(node.attributes["x"], "0.2500");
        assert_eq!(node.attributes["y"], "0.7500");
        assert!(reloaded.missing_references().is_empty());
    }

    #[test]
    fn nested_and_literal_content_round_trip() {
        let source = "before < &\n<fuzukue:grid id=\"g\">\n<fuzukue:markdown id=\"m\" label=\"A &amp; B &lt; &quot;x&quot;\">\n$c < 2$ & text\n```html\n<fuzukue:node id=\"fake\"/>\n```\n$$\n<fuzukue:node id=\"math\"/>\n$$\n</fuzukue:markdown>\n</fuzukue:grid>\n";
        let d = Document::parse(source);
        assert!(d.diagnostics.is_empty(), "{:?}", d.diagnostics);
        assert_eq!(d.source, source);
        assert_eq!(d.elements().len(), 2);
        assert_eq!(d.by_id("m").unwrap().attributes["label"], "A & B < \"x\"");
        assert!(d
            .markdown_events(d.by_id("m").unwrap().content_range.clone())
            .iter()
            .any(|e| matches!(e, Event::InlineMath(_))));
    }

    #[test]
    fn fence_lengths_and_types_are_respected() {
        let source = "~~~~rust\n<fuzukue:node id=\"a\"/>\n~~~\n<fuzukue:node id=\"b\"/>\n~~~~\n<fuzukue:node id=\"real\"/>\n";
        let d = Document::parse(source);
        assert_eq!(d.elements().len(), 1);
        assert!(d.by_id("real").is_some());
    }

    #[test]
    fn malformed_and_unknown_are_preserved() {
        let source = "<fuzukue:grid id=\"outer\">\n<fuzukue:future id=\"unknown\">\ntext & <\n</fuzukue:future>\n<fuzukue:cell id=\"broken\">\n<fuzukue:node id=\"lost\"/>\n</fuzukue:grid>\n<fuzukue:node id=bad/>\n";
        let d = Document::parse(source);
        assert_eq!(d.source, source);
        assert_eq!(
            d.by_id("unknown").unwrap().raw(&d.source),
            "<fuzukue:future id=\"unknown\">\ntext & <\n</fuzukue:future>\n"
        );
        assert!(!d.by_id("unknown").unwrap().known());
        assert!(d.by_id("broken").is_none());
        assert!(d.diagnostics.len() >= 2);
        let raw: Vec<_> = d
            .opaque_ranges
            .iter()
            .map(|range| &source[range.clone()])
            .collect();
        assert_eq!(
            raw,
            [
                "<fuzukue:cell id=\"broken\">\n<fuzukue:node id=\"lost\"/>\n",
                "<fuzukue:node id=bad/>\n",
            ]
        );
    }

    #[test]
    fn replacement_checks_links_in_document_prose_and_protects_nested_materials() {
        let source = "[Original note](#ref)\n\n<fuzukue:cell id=\"parent\">\n<fuzukue:materials id=\"materials\">\n<fuzukue:markdown id=\"ref\">\nEvidence\n</fuzukue:markdown>\n</fuzukue:materials>\n</fuzukue:cell>\n";
        let document = Document::parse(source);
        let parent = document.by_id("parent").unwrap().raw(source);
        assert!(document.missing_references().is_empty());
        assert!(document
            .replace("parent", parent, &parent.replace("Evidence", "Changed"))
            .is_err());

        let prose = Document::parse(source.replace("#ref)", "#missing)"));
        assert_eq!(prose.missing_references(), [(1, "missing".into())]);
    }

    #[test]
    fn duplicate_ids_and_safe_replacement() {
        let source = "<fuzukue:markdown id=\"intro\">\nold\n</fuzukue:markdown>\n<fuzukue:materials id=\"materials\">\n<fuzukue:markdown id=\"ref\">\nsource\n</fuzukue:markdown>\n</fuzukue:materials>\n";
        let d = Document::parse(source);
        let old = d.by_id("intro").unwrap().raw(source);
        let new = "<fuzukue:markdown id=\"intro\">\n[new](#ref)\n</fuzukue:markdown>\n";
        let updated = d.replace("intro", old, new).unwrap();
        assert!(updated.ends_with(d.by_id("materials").unwrap().raw(source)));
        assert!(d.replace("intro", "stale", new).is_err());
        assert!(d
            .replace("intro", old, "<fuzukue:markdown id=\"ref\"/>\n")
            .is_err());
        assert!(d
            .replace(
                "intro",
                old,
                "<fuzukue:markdown id=\"intro\">\n[bad](#missing)\n</fuzukue:markdown>\n"
            )
            .is_err());
        let duplicate = Document::parse("<fuzukue:node id=\"x\"/>\n<fuzukue:node id=\"x\"/>\n");
        assert!(duplicate.by_id("x").is_none());
        assert!(duplicate.diagnostics.iter().any(|d| d.line == 2));
    }
}
