mod manuscript;
pub(crate) use manuscript::manuscript;

use crate::input::Composition;
use sudare_core::{
    Affinity, HeadingLevel, MathKind, MathSpans, Node, NodeKind, Selection, Side, Snapshot,
    SourcePoint, SourceRange,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextStyle {
    Prose,
    Comment,
    Emphasis,
    Source,
    Theorem,
    Missing,
    Heading(HeadingLevel),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Alignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Column {
    pub alignment: Alignment,
    // Thousandths of the available line width, zero for a natural-width column.
    pub width: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Block {
    Inline,
    Heading(HeadingLevel),
    Start,
    End,
    Both,
    ListStart,
    Item,
    ListEnd,
    Cell { column: Column, first: bool, rule: bool },
    TableEnd { rule: bool },
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Part {
    pub span: SourceRange,
    pub text: String,
    pub kind: PartKind,
    pub block: Block,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum PartKind {
    // A single hit target, regardless of the length of its displayed text.
    Generated(TextStyle),
    Text(TextStyle),
    Math {
        spans: MathSpans,
        body: String,
        number: Option<String>,
        align: Option<usize>,
    },
}

pub(crate) fn contains(span: SourceRange, point: SourcePoint) -> bool {
    (span.start < point.byte && point.byte < span.end)
        || (point.byte == span.start && point.affinity == Affinity::After)
        || (point.byte == span.end && point.affinity == Affinity::Before)
}

pub(crate) fn active(span: SourceRange, selection: Selection) -> bool {
    contains(span, selection.head) || contains(span, selection.anchor)
}

pub(crate) fn parts(
    snapshot: &Snapshot,
    selection: Selection,
    mixed: bool,
    math_preview: bool,
    edit: Option<SourceRange>,
) -> Vec<Part> {
    project(snapshot, mixed, math_preview, |span| {
        active(span, selection) || edit.is_some_and(|edit| {
            if edit.start == edit.end {
                contains(span, SourcePoint::new(edit.start, selection.head.affinity))
            } else {
                edit.start < span.end && span.start < edit.end
            }
        })
    })
}

// In a host manuscript only the explicit edit target is opened. In particular,
// neither a selection endpoint nor an IME selection determines the projection.
pub(crate) fn project(
    snapshot: &Snapshot,
    mixed: bool,
    math_preview: bool,
    open: impl Fn(SourceRange) -> bool,
) -> Vec<Part> {
    let source = snapshot.source();
    let mut parts = Vec::new();
    if !mixed {
        push_text(
            &mut parts, source, SourceRange::new(0, source.len()), TextStyle::Source, false,
        );
        return parts;
    }

    for node in snapshot.nodes() {
        project_node(&mut parts, snapshot, node, math_preview, open(node.span));
    }
    parts
}

fn project_node(parts: &mut Vec<Part>, snapshot: &Snapshot, node: &Node, math_preview: bool, opened: bool) {
    let source = snapshot.source();
    match node.kind {
        NodeKind::Heading(level) if !opened => {
            let title = node.heading_title().unwrap_or(node.span);
            push_text(parts, source, title, TextStyle::Heading(level), true);
        }
        NodeKind::Heading(_) => {
            push_text(parts, source, node.span, TextStyle::Source, true);
        }
        NodeKind::Math(kind) => {
            let display = matches!(kind, MathKind::DisplayDollar | MathKind::Brackets);
            if math_preview && !opened
                && let Some(spans) = node.math_spans()
                && let Some(input) = snapshot.formula_input(node.span.start)
            {
                parts.push(Part {
                    span: node.span,
                    text: node.span.slice(source).unwrap().to_owned(),
                    kind: PartKind::Math {
                        spans,
                        body: input.into_latex().into_owned(),
                        number: None,
                        align: None,
                    },
                    block: if display { Block::Both } else { Block::Inline },
                });
                return;
            }
            push_text(parts, source, node.span, TextStyle::Source, display);
        }
        NodeKind::Text | NodeKind::Trivia => {
            push_text(parts, source, node.span, TextStyle::Prose, false);
        }
        _ => push_text(parts, source, node.span, TextStyle::Source, false),
    }
}

// Keep host coordinates when the preview hides the preamble and document delimiters.
pub(crate) fn clip(parts: &mut Vec<Part>, source: &str, visible: SourceRange) {
    parts.retain_mut(|part| {
        let start = part.span.start.max(visible.start);
        let end = part.span.end.min(visible.end);
        // The topmost heading can start exactly at the editable title.
        if part.span.end == visible.start && matches!(part.kind, PartKind::Generated(TextStyle::Heading(_)))
            && part.block == Block::Start
        {
            part.span.start = visible.start;
            return true;
        }
        if start >= end {
            return false;
        }
        let span = SourceRange::new(start, end);
        if span != part.span {
            part.text = span.slice(source).unwrap().to_owned();
            part.span = span;
            // Plain prose can share a run with the spaces masking the preamble
            // or document delimiters. Trimming it must not switch fonts.
            if !matches!(
                part.kind,
                PartKind::Text(TextStyle::Prose | TextStyle::Comment)
            ) {
                part.kind = PartKind::Text(TextStyle::Source);
            }
        }
        true
    });
}

// Keep the committed syntax projection while substituting the temporary input and
// switching its layout spans to temporary text coordinates.
pub(crate) fn splice(parts: &mut Vec<Part>, mark: &Composition, affinity: Affinity) {
    let range = mark.source_range;
    let replacement = mark.replacement();
    let owner = parts.iter().position(|part| {
        matches!(part.kind, PartKind::Text(_)) && if range.start == range.end {
            contains(part.span, SourcePoint::new(range.start, affinity))
        } else {
            part.span.start < range.end && range.start < part.span.end
        }
    });
    let shift = |byte| mark.visible_range.end + (byte - range.end);
    let mut index = 0;
    parts.retain_mut(|part| {
        let is_owner = owner == Some(index);
        index += 1;
        if is_owner {
            let start = range.start.saturating_sub(part.span.start);
            let end = range.end.min(part.span.end) - part.span.start;
            part.text.replace_range(start..end, replacement);
            part.span.start = part.span.start.min(range.start);
            part.span.end = part.span.start + part.text.len();
        } else if part.span.end <= range.start {
            return true;
        } else if part.span.start >= range.end {
            part.span = SourceRange::new(shift(part.span.start), shift(part.span.end));
            if let PartKind::Math { spans, .. } = &mut part.kind {
                spans.whole = part.span;
                spans.body = SourceRange::new(shift(spans.body.start), shift(spans.body.end));
            }
        } else if part.span.end > range.end {
            part.text.drain(..range.end - part.span.start);
            part.span = SourceRange::new(mark.visible_range.end, shift(part.span.end));
        } else {
            return false;
        }
        true
    });
    if owner.is_none() {
        let index = parts.partition_point(|part| part.span.end <= range.start);
        parts.insert(index, Part {
            span: mark.visible_range,
            text: replacement.to_owned(),
            kind: PartKind::Text(TextStyle::Prose),
            block: Block::Inline,
        });
    }
}

fn push_text(
    parts: &mut Vec<Part>,
    source: &str,
    span: SourceRange,
    style: TextStyle,
    block: bool,
) {
    let text = span.slice(source).unwrap();
    if !block {
        if let Some(previous) = parts.last_mut() {
            if previous.block == Block::Inline
                && previous.span.end == span.start
                && matches!(previous.kind, PartKind::Text(previous_style) if previous_style == style)
            {
                previous.text.push_str(text);
                previous.span.end = span.end;
                return;
            }
        }
    }
    parts.push(Part { span, text: text.to_owned(), kind: PartKind::Text(style), block: if block { Block::Both } else { Block::Inline } });
}

pub(crate) fn open_formula_body(
    snapshot: &Snapshot,
    selection: Selection,
    pending: Option<(&Composition, &str)>,
) -> Option<String> {
    let original = snapshot.nodes().iter().find(|node| {
        node.math_spans().is_some() && contains(node.span, selection.head)
    })?;
    let edited;
    let (snapshot, node) = if let Some((mark, text)) = pending {
        let body = original.math_spans()?.body;
        let range = mark.source_range;
        if range.start < body.start || range.end > body.end {
            return None;
        }
        edited = Snapshot::parse(text.to_owned());
        let node = edited.nodes().iter().find(|node| node.span.start == original.span.start)?;
        (&edited, node)
    } else {
        (snapshot, original)
    };
    let body = snapshot.formula_input(node.span.start)?.into_latex();
    (!body.trim().is_empty() && ratex_parser::parse(&body).is_ok()).then(|| body.into_owned())
}

pub(crate) fn math_step(
    node: &Node,
    selection: Selection,
    forward: bool,
    extend: bool,
) -> Option<SourcePoint> {
    if !node.math_has_supported_syntax() || active(node.span, selection) {
        return None;
    }
    let spans = node.math_spans()?;
    let (entry, exit) = if forward { (Side::Start, Side::End) } else { (Side::End, Side::Start) };
    (selection.head.byte == spans.outside(entry).byte).then(|| {
        if extend { spans.outside(exit) } else { spans.inside(entry) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caret(byte: usize, affinity: Affinity) -> Selection {
        let point = SourcePoint::new(byte, affinity);
        Selection { head: point, anchor: point }
    }

    #[test]
    fn heading_and_formula_open_with_their_original_spelling() {
        let source = "\\subsection*[Short]{A heading}\r\nText \\(\\frac{1}{2}\\) after";
        let snapshot = Snapshot::parse(source.into());
        let closed = parts(&snapshot, caret(source.len(), Affinity::After), true, true, None);
        assert_eq!(closed[0].text, "A heading");
        let formula = closed.iter().find(|part| matches!(part.kind, PartKind::Math { .. })).unwrap();
        assert_eq!(formula.text, "\\(\\frac{1}{2}\\)");
        let opened = parts(&snapshot, caret(3, Affinity::After), true, true, None);
        assert_eq!(opened[0].text, "\\subsection*[Short]{A heading}");

        let opened = parts(&snapshot, caret(formula.span.start + 2, Affinity::After), true, true, None);
        assert!(opened.iter().any(|part| {
            matches!(part.kind, PartKind::Text(TextStyle::Source)) && part.text == formula.text
        }));
        let literal = parts(&snapshot, caret(0, Affinity::Before), false, true, None);
        assert_eq!(literal[0].text, source);
    }

    #[test]
    fn arrows_enter_the_body_and_shift_arrows_select_the_whole_formula() {
        let snapshot = Snapshot::parse("a \\[x\\] b".into());
        let node = snapshot.nodes().iter().find(|node| node.math_spans().is_some()).unwrap();
        let spans = node.math_spans().unwrap();
        for (forward, entry, exit) in [(true, Side::Start, Side::End), (false, Side::End, Side::Start)] {
            let outside = spans.outside(entry);
            let selection = caret(outside.byte, outside.affinity);
            assert_eq!(math_step(node, selection, forward, false), Some(spans.inside(entry)));
            assert_eq!(math_step(node, selection, forward, true), Some(spans.outside(exit)));
        }
    }

    #[test]
    fn formula_preview_uses_scoped_definitions_without_sending_them_to_ratex() {
        let source = concat!(
            r"\newcommand{\foo}{a}",
            r"$\alpha\renewcommand{\foo}{b}x+\foo+{\renewcommand{\foo}{c}\foo}+\foo$",
            r" $\foo$",
        );
        let snapshot = Snapshot::parse(source.into());
        let parts = parts(&snapshot, caret(0, Affinity::Before), true, true, None);
        let bodies: Vec<_> = parts.iter().filter_map(|part| match &part.kind {
            PartKind::Math { body, .. } => Some(body.as_str()),
            _ => None,
        }).collect();
        assert_eq!(bodies, [r"\alpha x+b+{c}+b", "a"]);
        assert!(bodies.iter().all(|body| ratex_parser::parse(body).is_ok()));
    }

    #[test]
    fn replacement_letters_keep_the_preceding_control_word_separate() {
        let source = r"\newcommand{\myletter}{x}$\alpha\myletter$";
        let snapshot = Snapshot::parse(source.into());
        let closed = parts(&snapshot, caret(0, Affinity::Before), true, true, None);
        assert!(closed.iter().any(|part| {
            matches!(&part.kind, PartKind::Math { body, .. } if body == r"\alpha x")
        }));
        let at = source.rfind("alpha").unwrap();
        assert_eq!(
            open_formula_body(&snapshot, caret(at, Affinity::After), None).as_deref(),
            Some(r"\alpha x"),
        );
    }

    #[test]
    fn large_substituted_text_falls_back_to_formula_source() {
        let template = "#1".repeat(512);
        let argument = "x".repeat(4096);
        let source = format!(r"\newcommand{{\repeatletter}}[1]{{{template}}}$\repeatletter{{{argument}}}$ $\repeatletter{{y}}$");
        let snapshot = Snapshot::parse(source.clone());
        assert_eq!(snapshot.expansions().len(), 2);
        let closed = parts(&snapshot, caret(0, Affinity::Before), true, true, None);
        let bodies: Vec<_> = closed.iter().filter_map(|part| match &part.kind {
            PartKind::Math { body, .. } => Some(body.as_str()),
            _ => None,
        }).collect();
        assert_eq!(bodies.iter().map(|body| body.len()).collect::<Vec<_>>(), [512]);
        assert_eq!(bodies[0], "y".repeat(512));
        let at = source.find('$').unwrap() + 1;
        assert!(closed.iter().any(|part| {
            matches!(part.kind, PartKind::Text(TextStyle::Source))
                && part.text.contains(&argument)
        }));
        assert!(open_formula_body(&snapshot, caret(at, Affinity::After), None).is_none());
    }

    #[test]
    fn macros_feed_preview_but_unsupported_math_stays_source() {
        let source = "\\newcommand{\\sq}[1]{#1^2}\n$\\sq{x}$ $\\unknown{x}$";
        let snapshot = Snapshot::parse(source.into());
        let parts = parts(&snapshot, caret(0, Affinity::Before), true, true, None);
        assert!(parts.iter().any(|part| {
            matches!(&part.kind, PartKind::Math { body, .. } if body == "x^2")
                && part.text == "$\\sq{x}$"
        }));
        assert!(parts.iter().any(|part| {
            matches!(part.kind, PartKind::Text(TextStyle::Source))
                && part.text.contains("$\\unknown{x}$")
        }));
    }
}
