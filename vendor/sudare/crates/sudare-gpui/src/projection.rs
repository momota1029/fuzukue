mod numbering;
mod manuscript;
pub(crate) use manuscript::manuscript;

use crate::input::Composition;
use numbering::{Numbers, environment};
use sudare_core::CommandId;
use sudare_core::{
    Affinity, HeadingLevel, MathKind, MathSpans, Node, NodeKind, Selection, Side, Snapshot, SourcePoint,
    SourceRange,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextStyle {
    Prose,
    Bold,
    Italic,
    Source,
    Theorem,
    Missing,
    Heading(HeadingLevel),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Block {
    Inline,
    Start,
    End,
    Both,
}

#[derive(Clone)]
pub(crate) struct Part {
    pub span: SourceRange,
    pub text: String,
    pub kind: PartKind,
    pub block: Block,
}

#[derive(Clone)]
pub(crate) enum PartKind {
    // A single hit target, regardless of the length of its displayed text.
    Generated(TextStyle),
    Text(TextStyle),
    Replacement { value: String, style: TextStyle },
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

    let mut projection = Projector {
        snapshot,
        numbers: Numbers::new(snapshot),
        parts,
        math_preview,
        open: &open,
        skip: 0,
    };
    projection.nodes(snapshot.nodes(), TextStyle::Prose, None);
    projection.parts
}

struct Projector<'s> {
    snapshot: &'s Snapshot,
    numbers: Numbers<'s>,
    parts: Vec<Part>,
    math_preview: bool,
    open: &'s dyn Fn(SourceRange) -> bool,
    skip: usize,
}

impl Projector<'_> {
    fn text(&mut self, span: SourceRange, style: TextStyle) {
        push_text(&mut self.parts, self.snapshot.source(), span, style, false);
    }

    // The source spelling remains available to clipping, IME, selection and undo.
    // Layout treats the resulting glyphs as one unit covering this whole range.
    fn replace(&mut self, span: SourceRange, value: &str, style: TextStyle) {
        if span.start == span.end {
            return;
        }
        if (self.open)(span) {
            self.text(span, TextStyle::Source);
            return;
        }
        self.parts.push(Part {
            span,
            text: span.slice(self.snapshot.source()).unwrap().to_owned(),
            kind: PartKind::Replacement { value: value.to_owned(), style },
            block: Block::Inline,
        });
    }

    fn group(&mut self, span: SourceRange, group: &Node, before: &str, after: &str, style: TextStyle) {
        if group.kind != NodeKind::Group {
            self.text(span, TextStyle::Source);
            return;
        }
        self.replace(SourceRange::new(span.start, group.span.start + 1), before, style);
        self.nodes(&group.children, style, None);
        self.replace(SourceRange::new(group.span.end - 1, span.end), after, style);
    }

    fn prose_environment(&mut self, node: &Node, style: TextStyle) -> Option<()> {
        let [begin, body @ .., end] = node.children.as_slice() else { return None };
        let name = environment(begin.span.slice(self.snapshot.source())?)?;
        let option = begin.children.first();
        match name {
            "abstract" => self.replace(begin.span, "Abstract ", TextStyle::Bold),
            "thebibliography" => self.replace(begin.span, "References ", TextStyle::Bold),
            "enumerate" | "description" | "itemize" => {
                // Ignore spacing only. Unknown list options could change labels.
                if let Some(group) = option {
                    let options = numbering::argument(self.snapshot.source(), group)?;
                    for entry in options.split(',') {
                        let (key, value) = entry.split_once('=')?;
                        if !matches!(key.trim(), "leftmargin" | "labelsep")
                            || !value
                                .trim()
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c))
                        {
                            return None;
                        }
                    }
                }
                self.replace(begin.span, "", style);
            }
            "proof" => {
                if let Some(title) = option {
                    self.group(begin.span, title, "", ". ", TextStyle::Bold);
                } else {
                    self.replace(begin.span, "Proof. ", TextStyle::Bold);
                }
            }
            _ => {
                let label = self.numbers.text.get(&begin.span.start)?;
                if let Some(title) = option {
                    self.group(begin.span, title, &format!("{label} ("), "). ", TextStyle::Bold);
                } else {
                    self.replace(begin.span, &format!("{label}. "), TextStyle::Bold);
                }
            }
        }
        self.nodes(body, style, Some(name));
        self.replace(end.span, if name == "proof" { " □" } else { "" }, style);
        Some(())
    }

    fn formula(&self, node: &Node, kind: MathKind) -> Option<PartKind> {
        if !self.math_preview || (self.open)(node.span) {
            return None;
        }
        let spans = node.math_spans()?;
        let input = self.snapshot.formula_input(node.span.start)?;
        let body = if matches!(kind, MathKind::Environment { .. }) {
            self.numbers.display(self.snapshot.source(), node, input)?
        } else {
            input.into_latex().into_owned()
        };
        Some(PartKind::Math { spans, body, number: None, align: None })
    }

    fn nodes(&mut self, nodes: &[Node], style: TextStyle, parent: Option<&str>) {
        let source = self.snapshot.source();
        for node in nodes {
            let span = node.span;
            let text = span.slice(source).unwrap();
            match node.kind {
                NodeKind::Heading(level) if !(self.open)(span) => {
                    let title = node.children.last().unwrap();
                    let style = TextStyle::Heading(level);
                    let number = self.numbers.text.get(&span.start).cloned().unwrap_or_default();
                    if number.is_empty()
                        && title
                            .children
                            .iter()
                            .all(|child| matches!(child.kind, NodeKind::Text | NodeKind::Trivia))
                        && !text.contains('~')
                    {
                        push_text(
                            &mut self.parts,
                            source,
                            node.heading_title().unwrap_or(span),
                            style,
                            true,
                        );
                    } else {
                        let first = self.parts.len();
                        self.group(span, title, &number, "", style);
                        // A heading can include a reference or an inline formula.
                        // Break the line only outside the complete heading.
                        if let [start, .., end] = &mut self.parts[first..] {
                            start.block = Block::Start;
                            end.block = Block::End;
                        }
                    }
                }
                NodeKind::Heading(_) => {
                    push_text(&mut self.parts, source, span, TextStyle::Source, true)
                }
                NodeKind::Math(kind) => {
                    let display = !matches!(kind, MathKind::InlineDollar | MathKind::Parentheses);
                    if let Some(kind) = self.formula(node, kind) {
                        self.parts.push(Part {
                            span,
                            text: text.to_owned(),
                            kind,
                            block: if display { Block::Both } else { Block::Inline },
                        });
                    } else {
                        push_text(&mut self.parts, source, span, TextStyle::Source, display);
                    }
                }
                NodeKind::Environment => {
                    if self.prose_environment(node, style).is_none() {
                        self.text(span, TextStyle::Source);
                    }
                }
                NodeKind::Command(CommandId::Reference) => {
                    if let Some(value) = self.numbers.reference(source, node) {
                        self.replace(span, &value, style);
                    } else {
                        self.text(span, TextStyle::Source);
                    }
                }
                NodeKind::Command(CommandId::Item)
                    if matches!(parent, Some("description" | "enumerate" | "itemize")) =>
                {
                    if let Some(option) = node.children.first() {
                        self.group(span, option, "", " ", TextStyle::Bold);
                    } else if parent == Some("itemize") {
                        self.replace(span, "• ", style);
                    } else if parent == Some("enumerate")
                        && let Some(value) = self.numbers.text.get(&span.start)
                    {
                        self.replace(span, &format!("{value} "), style);
                    } else {
                        self.text(span, TextStyle::Source);
                    }
                }
                NodeKind::Command(CommandId::TextFormatting) => {
                    let content = &node.children[0];
                    let face = if text.starts_with("\\emph") || text.starts_with("\\textit") {
                        TextStyle::Italic
                    } else if text.starts_with("\\textbf") {
                        TextStyle::Bold
                    } else {
                        style
                    };
                    if text.starts_with("\\url") && content.kind == NodeKind::Group {
                        self.replace(SourceRange::new(span.start, content.span.start + 1), "", face);
                        self.text(SourceRange::new(content.span.start + 1, content.span.end - 1), face);
                        self.replace(SourceRange::new(content.span.end - 1, span.end), "", face);
                    } else {
                        self.group(span, content, "", "", face);
                    }
                }
                NodeKind::Command(CommandId::TextSymbol) => {
                    self.replace(span, if text == r"\\" { " " } else { &text[1..] }, style);
                }
                NodeKind::Trivia if text.starts_with('%') => self.replace(span, "", style),
                NodeKind::Text | NodeKind::Trivia => {
                    let mut start = self.skip.max(span.start);
                    for (i, _) in text.match_indices('~') {
                        let at = span.start + i;
                        if at > start {
                            self.text(SourceRange::new(start, at), style);
                        }
                        self.replace(SourceRange::new(at, at + 1), "\u{a0}", style);
                        start = at + 1;
                    }
                    if start < span.end {
                        self.text(SourceRange::new(start, span.end), style);
                    }
                }
                NodeKind::Opaque(sudare_core::OpaqueReason::UnknownCommand)
                    if matches!(text, "\\'" | "\\\"" | "\\\x60")
                        && source.as_bytes().get(span.end).is_some_and(u8::is_ascii_alphabetic) =>
                {
                    let mark = match text {
                        "\\'" => '\u{301}',
                        "\\\"" => '\u{308}',
                        _ => '\u{300}',
                    };
                    let base = source.as_bytes()[span.end] as char;
                    self.skip = span.end + 1;
                    self.replace(SourceRange::new(span.start, self.skip), &format!("{base}{mark}"), style);
                }
                _ => self.text(span, TextStyle::Source),
            }
        }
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
            part.kind = PartKind::Text(TextStyle::Source);
        }
        true
    });
}

// Keep the committed syntax projection while substituting the temporary input and
// switching its layout spans to temporary text coordinates.
pub(crate) fn splice(parts: &mut Vec<Part>, mark: &Composition, affinity: Affinity) {
    let range = mark.source_range;
    let replacement = mark.replacement();
    for part in parts.iter_mut() {
        if matches!(part.kind, PartKind::Replacement { .. })
            && (part.span.start < range.end && range.start < part.span.end)
        {
            part.kind = PartKind::Text(TextStyle::Source);
        }
    }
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
    let at = selection.head.byte.checked_sub(usize::from(selection.head.affinity == Affinity::Before))?;
    let original = snapshot.math_at(at)?;
    let edited;
    let (snapshot, node) = if let Some((mark, text)) = pending {
        let body = original.math_spans()?.body;
        let range = mark.source_range;
        if range.start < body.start || range.end > body.end {
            return None;
        }
        edited = Snapshot::parse(text.to_owned());
        let node = edited.math_at(original.span.start).filter(|n| n.span.start == original.span.start)?;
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

    fn preview(source: &str) -> Vec<Part> {
        let snapshot = Snapshot::parse(source.to_owned());
        assert!(snapshot.diagnostics().is_empty(), "{:?}", snapshot.diagnostics());
        let parts = project(&snapshot, true, true, |_| false);
        for part in &parts {
            assert_eq!(part.span.slice(source), Some(part.text.as_str()));
            if let PartKind::Math { body, .. } = &part.kind {
                let nodes = ratex_parser::parse(body).unwrap();
                let layout = ratex_layout::layout(&nodes, &Default::default());
                ratex_layout::validate_layout(&layout).unwrap();
                assert!(!ratex_layout::to_display_list(&layout).items.is_empty());
            }
        }
        parts
    }

    fn replacement<'a>(parts: &'a [Part], source: &str) -> &'a str {
        parts
            .iter()
            .find_map(|part| match &part.kind {
                PartKind::Replacement { value, .. } if part.text == source => Some(value.as_str()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing replacement {source}"))
    }

    #[test]
    fn declared_counters_forward_references_and_bibliography_share_source_coordinates() {
        let source = concat!(
            r"\newtheorem{theorem}{Result}[section]\newaliascnt{lemma}{theorem}",
            r"\newtheorem{lemma}[lemma]{Lemma}\section*{Title}",
            r"\section{One}\label{one}\autoref{b}~\cref{a} \cite[Ch.~2]{entry}",
            r"\begin{theorem}\label{a}A\end{theorem}",
            r"\begin{lemma}[For $z$]\label{b}B\end{lemma}",
            r"\begin{proof}[See \ref{b}]$z+1$\end{proof}",
            r"\section{Two}\begin{lemma}\label{c}C\end{lemma}\ref{c}",
            r"\begin{thebibliography}{9}\bibitem{entry}\emph{Book}\end{thebibliography}",
        );
        let parts = preview(source);
        assert_eq!(replacement(&parts, r"\autoref{b}"), "Lemma 1.2");
        assert_eq!(replacement(&parts, r"\cref{a}"), "Result 1.1");
        assert_eq!(replacement(&parts, r"\ref{b}"), "1.2");
        assert_eq!(replacement(&parts, r"\ref{c}"), "2.1");
        assert_eq!(replacement(&parts, r"\label{one}"), "");
        assert_eq!(replacement(&parts, r"\cite[Ch.~2]{entry}"), "[1, Ch.\u{a0}2]");
        assert_eq!(replacement(&parts, r"\bibitem{entry}"), "[1]");
        assert_eq!(parts.iter().filter(|p| matches!(p.kind, PartKind::Math { .. })).count(), 2);
        assert_eq!(
            parts.iter().find(|p| p.text == r"$z+1$").unwrap().span.start,
            source.find("$z+").unwrap()
        );
    }

    #[test]
    fn half_open_intervals_do_not_hide_the_following_heading_and_math() {
        let source = concat!(
            r"\begin{proof}前 $s\in[n\tau,(n+1)\tau)$ and $p$.\end{proof}",
            r"\section{A}\label{part}",
            r"\subsection{See \texorpdfstring{\cref{part}}{link}}",
            r"\begin{equation}\label{range} v\in(c,d]\quad\hbox{at rest}\end{equation}",
            r"後 \eqref{range} $q$",
        );
        let parts = preview(source);
        assert!(parts.iter().all(|p| !matches!(p.kind, PartKind::Text(TextStyle::Source))));
        assert_eq!(replacement(&parts, r"\cref{part}"), "Section 1");
        assert_eq!(replacement(&parts, r"\eqref{range}"), "(1)");
        let math: Vec<_> = parts
            .iter()
            .filter_map(|part| match &part.kind {
                PartKind::Math { body, spans, .. } => Some((body.as_str(), spans.whole)),
                _ => None,
            })
            .collect();
        assert_eq!(math.len(), 4);
        assert!(math[2].0.contains(r"\hbox{at rest}"));
        assert_eq!(math[3].1.start, source.rfind("$q$").unwrap());
        assert_eq!(math[3].1.slice(source), Some("$q$"));
    }

    #[test]
    fn opaque_interval_falls_back_locally_without_hiding_later_equations() {
        let source =
            concat!(r"\begin{proof}$j\unknown[a,b)$\end{proof}", r"\section{Next}\[u\in(c,d]\] $v$",);
        let parts = preview(source);
        let raw: String = parts
            .iter()
            .filter(|p| matches!(p.kind, PartKind::Text(TextStyle::Source)))
            .map(|p| p.text.as_str())
            .collect();
        assert_eq!(raw, r"$j\unknown[a,b)$");
        assert_eq!(parts.iter().filter(|p| matches!(p.kind, PartKind::Math { .. })).count(), 2);
        assert!(
            parts
                .iter()
                .any(|p| matches!(p.kind, PartKind::Text(TextStyle::Heading(_))) && p.text == "Next")
        );
    }

    #[test]
    fn equivalent_aliases_symbols_and_unbraced_atoms_reach_ratex() {
        let source = concat!(
            r"\newcommand{\Z}{\mathbb Z}\newcommand{\R}{\mathbb{R}}",
            r"\newcommand{\sizeOf}[1]{\lVert#1\rVert}",
            r"\newcommand{\peak}{\mathop{\mathrm{peak}}}",
            r"$\Z\subset\R$ $\sizeOf{\bar v}\leq\peak\{\ell,\tau\}$ ",
            r"$\frac12\mathbf u+\mathcal G+\mathsf B$ ",
            r"$\left\langle\widehat u,\widetilde v\right\rangle\neq\|u\|$",
        );
        let parts = preview(source);
        let bodies: Vec<_> = parts
            .iter()
            .filter_map(|p| match &p.kind {
                PartKind::Math { body, .. } => Some(body.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(bodies.len(), 4);
        assert_eq!(bodies[0].matches(r"\mathbb").count(), 2);
        assert!(bodies[1].contains(r"\lVert") && bodies[1].contains(r"\mathop"));
        assert_eq!(bodies[2], r"\frac12\mathbf u+\mathcal G+\mathsf B");
        let different = Snapshot::parse(r"\newcommand{\Z}{\mathbb X}".into());
        assert_eq!(different.diagnostics()[0].kind, sudare_core::DiagnosticKind::InvalidMacroDefinition);
    }

    #[test]
    fn only_outer_display_rows_advance_equation_numbers() {
        let source = concat!(
            r"\numberwithin{equation}{section}\newcommand{\pair}[1]{\langle #1\rangle}",
            r"\section{Test}\eqref{e}\ref{f}\autoref{g}\ref{h}",
            r"\begin{equation}\tag{Q}\label{e}\pair{x}\end{equation}",
            r"\begin{equation}\label{f}\begin{split}x&=y\\&=z\end{split}\end{equation}",
            r"\begin{align}a&=b\notag\\c&=\pair{t}\label{g}\end{align}",
            r"\begin{gather}d=e\\f=g\label{h}\end{gather}",
            r"\begin{align*}x&=1\\y&=2\end{align*}",
            r"\section{More}\begin{equation}\begin{cases}0&x<0\\1&x\geq0\end{cases}\end{equation}",
        );
        let parts = preview(source);
        assert_eq!(replacement(&parts, r"\eqref{e}"), "(Q)");
        assert_eq!(replacement(&parts, r"\ref{f}"), "1.1");
        assert_eq!(replacement(&parts, r"\autoref{g}"), "Equation 1.2");
        assert_eq!(replacement(&parts, r"\ref{h}"), "1.4");
        let bodies: Vec<_> = parts
            .iter()
            .filter_map(|part| match &part.kind {
                PartKind::Math { body, spans, .. } => {
                    assert_eq!(part.block, Block::Both);
                    assert_eq!(spans.whole, part.span);
                    assert!(!body.contains(r"\label"));
                    Some(body.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(bodies.len(), 6);
        assert!(bodies[0].contains(r"\tag{Q}"));
        assert!(bodies[1].contains(r"\begin{split}"));
        assert!(bodies[2].contains(r"\langle"));
        assert_eq!(bodies[2].matches(r"\tag").count(), 1);
        assert!(bodies[2].contains(r"\tag{1.2}"));
        assert!(bodies[3].contains(r"\tag{1.3}\\"));
        assert!(!bodies[4].contains(r"\tag"));
        assert!(bodies[5].contains(r"\tag{2.1}"));
    }

    #[test]
    fn gathered_rows_and_stars_do_not_inflate_the_counter() {
        let parts = preview(concat!(
            r"\begin{equation}\begin{gathered}a\\b\end{gathered}\end{equation}",
            r"\begin{gather*}c\\d\end{gather*}",
            r"\begin{equation}\label{last}e\end{equation}\eqref{last}",
        ));
        assert_eq!(replacement(&parts, r"\eqref{last}"), "(2)");
        let mut tags = Vec::new();
        for part in parts {
            if let PartKind::Math { body, .. } = part.kind {
                let ast = ratex_parser::parse(&body).unwrap();
                let [ratex_parser::ParseNode::Array { tags: rows, .. }] = ast.as_slice() else {
                    panic!("expected an array");
                };
                tags.push(rows.as_ref().map_or(0, Vec::len));
            }
        }
        assert_eq!(tags, [1, 0, 1]);
    }

    #[test]
    fn unknown_or_ambiguous_inputs_remain_visible_and_source_mode_is_exact() {
        let source = concat!(
            r"\section{First}\label{x}\section{Second}\label{x}",
            r"\ref{x} \cite{missing} \autoref{unknown} \unknown{keep}",
            r"\begin{strange}$p$\end{strange}",
            r"\begin{equation}\missing{y}\end{equation}",
        );
        let parts = preview(source);
        let raw: String = parts
            .iter()
            .filter(|p| matches!(p.kind, PartKind::Text(TextStyle::Source)))
            .map(|p| p.text.as_str())
            .collect();
        for needle in [
            r"\label{x}",
            r"\ref{x}",
            r"\cite{missing}",
            r"\autoref{unknown}",
            r"\unknown{keep}",
            r"\begin{strange}$p$\end{strange}",
            r"\begin{equation}\missing{y}\end{equation}",
        ] {
            assert!(raw.contains(needle), "{raw}");
        }
        let snapshot = Snapshot::parse(source.to_owned());
        let original = project(&snapshot, false, true, |_| false);
        assert_eq!(original.len(), 1);
        assert_eq!(original[0].text, source);
    }

    #[test]
    fn explicit_list_labels_and_nested_math_are_projected_inside_proofs() {
        let source = concat!(
            r"\begin{proof}\begin{description}[leftmargin=2em]\item[First]あ",
            r"$\mathbf v\in [0,1)$\end{description}\begin{enumerate}",
            r"\item[\textup{(i)}]\[\frac12+\mathcal H\]",
            r"\item $\bar u+\mathsf A$\end{enumerate}\end{proof}",
        );
        let parts = preview(source);
        assert!(!parts.iter().any(|part| matches!(part.kind, PartKind::Text(TextStyle::Source))));
        assert_eq!(parts.iter().filter(|p| matches!(p.kind, PartKind::Math { .. })).count(), 3);
        assert!(parts.iter().any(|p| p.text == "(i)"));
        assert_eq!(replacement(&parts, r"\end{proof}"), " □");
    }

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
