//! Number a host manuscript once per revision. Only the projection changes.
//! All hits, selections, clipboard ranges and edits use the original TeX.
mod equations;
mod inline;
mod lists;
mod tables;
#[cfg(test)]
mod tests;

use super::*;
use std::collections::HashMap;
use sudare_core::{CommandId, OpaqueReason, Token, TokenKind};

#[derive(Clone)]
struct Target {
    name: String,
    number: String,
}

struct Theorem {
    title: String,
    counter: Option<String>,
}

#[derive(Default)]
struct Counters {
    chapters: bool,
    chapter: usize,
    section: usize,
    subsection: usize,
    // A shared \newtheorem uses the same entry as its parent theorem.
    values: HashMap<String, (usize, Option<HeadingLevel>)>,
    theorems: HashMap<String, Theorem>,
}

impl Counters {
    fn heading(&mut self, level: HeadingLevel) -> Option<Target> {
        use HeadingLevel::*;
        let name = match level {
            Chapter if self.chapters => {
                self.chapter += 1;
                self.section = 0;
                self.subsection = 0;
                "Chapter"
            }
            Section => {
                self.section += 1;
                self.subsection = 0;
                "Section"
            }
            Subsection => {
                self.subsection += 1;
                "Subsection"
            }
            _ => return None,
        };
        for (value, within) in self.values.values_mut() {
            if matches!(
                (level, *within),
                (Chapter, Some(_))
                    | (Section, Some(Section | Subsection))
                    | (Subsection, Some(Subsection))
            ) {
                *value = 0;
            }
        }
        Some(Target {
            name: name.into(),
            number: self.prefix(level),
        })
    }

    fn prefix(&self, level: HeadingLevel) -> String {
        let section = if self.chapters {
            format!("{}.{}", self.chapter, self.section)
        } else {
            self.section.to_string()
        };
        match level {
            HeadingLevel::Chapter => self.chapter.to_string(),
            HeadingLevel::Subsection => format!("{section}.{}", self.subsection),
            _ => section,
        }
    }

    fn step(&mut self, counter: &str) -> Option<String> {
        let (value, within) = self.values.get_mut(counter)?;
        *value += 1;
        let value = value.to_string();
        Some(match *within {
            Some(level) if level != HeadingLevel::Chapter || self.chapter != 0 => {
                format!("{}.{value}", self.prefix(level))
            }
            _ => value,
        })
    }

    fn declare(&mut self, mut args: Args<'_>) -> Option<usize> {
        let starred = args.take(TokenKind::Star);
        let name = args.required()?;
        let shared = args.optional();
        let title = args.required()?;
        let within = args.optional();
        if (starred && (shared.is_some() || within.is_some()))
            || (shared.is_some() && within.is_some())
        {
            return None;
        }
        let counter = if starred {
            None
        } else if let Some(other) = shared {
            Some(if self.values.contains_key(other) {
                other.to_owned()
            } else {
                self.theorems.get(other)?.counter.clone()?
            })
        } else {
            let parent = match within {
                None => None,
                Some("chapter") if self.chapters => Some(HeadingLevel::Chapter),
                Some("section") => Some(HeadingLevel::Section),
                Some("subsection") => Some(HeadingLevel::Subsection),
                _ => return None,
            };
            self.values.insert(name.into(), (0, parent));
            Some(name.to_owned())
        };
        self.theorems.insert(
            name.into(),
            Theorem {
                title: title.into(),
                counter,
            },
        );
        Some(args.end())
    }
}

// Literal arguments only. Read SudaRe's existing tokens so comments, escaped
// control symbols, verbatim and malformed tails cannot introduce commands.
#[derive(Clone, Copy)]
struct Args<'a> {
    source: &'a str,
    tokens: &'a [Token],
    at: usize,
}

impl<'a> Args<'a> {
    fn after(doc: &'a Snapshot, byte: usize) -> Self {
        let tokens = doc.tokens();
        Self {
            source: doc.source(),
            tokens,
            at: tokens.partition_point(|t| t.span.start <= byte),
        }
    }

    fn end(self) -> usize {
        self.tokens[self.at - 1].span.end
    }

    fn take(&mut self, kind: TokenKind) -> bool {
        let mut i = self.at;
        while let Some(token) = self.tokens.get(i) {
            if token.kind == kind {
                self.at = i + 1;
                return true;
            }
            if !matches!(
                token.kind,
                TokenKind::Space | TokenKind::Newline | TokenKind::Comment
            ) {
                break;
            }
            i += 1;
        }
        false
    }

    fn literal(&mut self, open: TokenKind, close: TokenKind) -> Option<&'a str> {
        let mut args = *self;
        if !args.take(open) {
            return None;
        }
        let start = args.end();
        for t in &args.tokens[args.at..] {
            args.at += 1;
            if t.kind == close {
                let arg = self.source[start..t.span.start].trim();
                if arg.is_empty() {
                    return None;
                }
                *self = args;
                return Some(arg);
            }
            if !matches!(t.kind, TokenKind::Text | TokenKind::Star | TokenKind::Space) {
                return None;
            }
        }
        None
    }

    fn required(&mut self) -> Option<&'a str> {
        self.literal(TokenKind::OpenBrace, TokenKind::CloseBrace)
    }

    fn optional(&mut self) -> Option<&'a str> {
        self.literal(TokenKind::OpenBracket, TokenKind::CloseBracket)
    }

    // Unlike a label key, an option or column specification can contain
    // commands and nested groups. Brackets inside braces are literal here.
    fn group(&mut self, optional: bool) -> Option<SourceRange> {
        use TokenKind::*;
        let mut args = *self;
        if !args.take(if optional { OpenBracket } else { OpenBrace }) {
            return None;
        }
        let start = args.end();
        let mut braces = 0usize;
        let mut brackets = 0usize;
        for t in &args.tokens[args.at..] {
            args.at += 1;
            if braces == 0
                && ((!optional && t.kind == CloseBrace)
                    || (optional && brackets == 0 && t.kind == CloseBracket))
            {
                *self = args;
                return Some(SourceRange::new(start, t.span.start));
            }
            match t.kind {
                OpenBrace => braces += 1,
                CloseBrace => braces = braces.checked_sub(1)?,
                OpenBracket if optional && braces == 0 => brackets += 1,
                CloseBracket if optional && braces == 0 => brackets -= 1,
                _ => {}
            }
        }
        None
    }
}

#[derive(Default)]
struct Builder {
    counters: Counters,
    labels: HashMap<String, Target>,
    parts: Vec<Part>,
    math_preview: bool,
    // Only these parts depend on labels further down the document.
    references: Vec<usize>,
    formulas: Vec<(usize, bool)>,
    enumerations: usize,
    bullets: usize,
    tables: usize,
    in_cell: bool,
}

pub(crate) fn manuscript(doc: &Snapshot, chapters: bool, math_preview: bool) -> Vec<Part> {
    let mut b = Builder {
        math_preview,
        ..Builder::default()
    };
    b.counters.chapters = chapters;
    b.counters.values.insert(
        "equation".into(),
        (0, chapters.then_some(HeadingLevel::Chapter)),
    );
    b.visit(doc, None, 0);

    // Resolve after the last label, including references in formula bodies.
    for index in b.references {
        let part = &mut b.parts[index];
        let command = part.span.slice(doc.source()).unwrap();
        if let Some(value) = reference(&b.labels, command, &part.text) {
            part.text = value;
        } else {
            part.kind = PartKind::Generated(TextStyle::Missing);
            part.text = "??".into();
        }
    }
    let mut macros = doc.math_expander();
    for (index, aligned) in b.formulas {
        if let PartKind::Math {
            body,
            spans,
            align,
            number,
        } = &mut b.parts[index].kind
        {
            if let Some(input) = equations::formula_body(
                doc,
                spans.body,
                &b.labels,
                aligned,
                number.as_deref(),
                &mut macros,
            ) {
                (*body, *align) = input;
            } else {
                b.parts[index].kind = PartKind::Text(TextStyle::Source);
            }
        }
    }
    b.parts
}

fn reference(labels: &HashMap<String, Target>, command: &str, key: &str) -> Option<String> {
    if command.starts_with(r"\cite") {
        // Preserve the bibliography keys. Their order in a .bib file is not
        // the order in a compiled bibliography.
        return Some(format!(
            "[{}]",
            key.split(',').map(str::trim).collect::<Vec<_>>().join(", ")
        ));
    }
    let target = labels.get(key)?;
    Some(if command.starts_with(r"\eqref") {
        format!("({})", target.number)
    } else if command.starts_with(r"\autoref") {
        format!("{} {}", target.name, target.number)
    } else {
        target.number.clone()
    })
}

impl Builder {
    fn generated(&mut self, span: SourceRange, text: String, style: TextStyle, block: Block) {
        self.parts.push(Part {
            span,
            text,
            kind: PartKind::Generated(style),
            block,
        });
    }

    fn command(
        &mut self,
        doc: &Snapshot,
        node: &Node,
        current: Option<&Target>,
        style: TextStyle,
    ) -> Option<usize> {
        let mut args = Args::after(doc, node.span.start);
        let command = &doc.source()[node.span.start..args.end()];
        if command == r"\newtheorem" {
            return self.counters.declare(args);
        }
        if command == r"\texorpdfstring" && matches!(style, TextStyle::Heading(_)) {
            return self.heading_alternative(doc.source(), node.span, args, style);
        }
        if !matches!(
            command,
            r"\label" | r"\ref" | r"\eqref" | r"\autoref" | r"\cite"
        ) {
            return None;
        }
        let Some(key) = args.required() else {
            if self.math_preview && command == r"\cite" {
                return self.citation_notes(doc.source(), node.span, args, style);
            }
            return None;
        };
        if args.end() != node.span.end {
            return None;
        }
        let text = if command == r"\label" {
            if let Some(target) = current {
                self.labels.insert(key.into(), target.clone());
            }
            String::new()
        } else {
            self.references.push(self.parts.len());
            key.to_owned()
        };
        self.generated(node.span, text, style, Block::Inline);
        Some(node.span.end)
    }

    fn visit(&mut self, doc: &Snapshot, mut current: Option<Target>, depth: usize) {
        let source = doc.source();
        // Each trivia node is one lexer token. Walk the tokens in source
        // order so looking up spaces and line breaks stays linear.
        let mut tokens = doc.tokens().iter();
        let mut skip = 0;
        for node in doc.nodes() {
            if node.span.start < skip {
                continue;
            }
            match node.kind {
                // Comments are ordinary editable text, including the percent
                // sign. Leave surrounding spaces and line breaks in prose.
                NodeKind::Trivia
                    if tokens
                        .find(|token| token.span.start >= node.span.start)
                        .is_some_and(|token| token.kind == TokenKind::Comment) =>
                {
                    push_text(
                        &mut self.parts,
                        source,
                        node.span,
                        TextStyle::Comment,
                        false,
                    );
                    continue;
                }
                NodeKind::Heading(level) if node.heading_title().is_some() => {
                    let title = node.heading_title().unwrap();
                    let mut args = Args::after(doc, node.span.start);
                    current = if args.take(TokenKind::Star) {
                        None
                    } else {
                        self.counters.heading(level)
                    };
                    let style = TextStyle::Heading(level);
                    let prefix = current
                        .as_ref()
                        .map_or_else(String::new, |t| format!("{}  ", t.number));
                    self.generated(
                        SourceRange::new(node.span.start, title.start),
                        prefix,
                        style,
                        Block::Start,
                    );
                    for child in &node.children.last().unwrap().children {
                        if child.span.slice(source) == Some(r"\\") {
                            // The title is a source-backed starred heading. End
                            // the line once, even when a source newline follows.
                            self.generated(child.span, String::new(), style, Block::End);
                            continue;
                        }
                        if self.math_preview
                            && let Some(spans) = child.math_spans()
                            && renderer_candidate(child)
                        {
                            self.math(source, spans, Block::Heading(level), None, false);
                            continue;
                        }
                        if child.kind == NodeKind::Opaque(OpaqueReason::UnknownCommand)
                            && self.command(doc, child, current.as_ref(), style).is_some()
                        {
                            continue;
                        }
                        push_text(&mut self.parts, source, child.span, style, false);
                    }
                    self.generated(
                        SourceRange::new(title.end, node.span.end),
                        String::new(),
                        style,
                        Block::End,
                    );
                    continue;
                }
                NodeKind::Command(CommandId::TextFormatting) if self.math_preview => {
                    if self.emphasis(doc, node).is_some() {
                        continue;
                    }
                }
                NodeKind::Opaque(OpaqueReason::UnknownCommand) => {
                    if let Some(end) = self.command(doc, node, current.as_ref(), TextStyle::Prose) {
                        skip = end;
                        continue;
                    }
                }
                NodeKind::Opaque(OpaqueReason::UnknownEnvironment) if depth < 16 => {
                    if self.environment(doc, node.span, depth).is_some() {
                        continue;
                    }
                }
                NodeKind::Math(kind)
                    if self.math_preview
                        && !node.math_has_supported_syntax()
                        && renderer_candidate(node) =>
                {
                    // The structural editor recognizes fewer commands and
                    // argument forms than RaTeX. Use the equation renderer for
                    // closed math too, retaining the original span for reveal.
                    let display = matches!(kind, MathKind::Brackets | MathKind::DisplayDollar);
                    let block = if display { Block::Both } else { Block::Inline };
                    self.math(source, node.math_spans().unwrap(), block, None, false);
                    continue;
                }
                _ => {}
            }
            project_node(&mut self.parts, doc, node, self.math_preview, false);
        }
    }

    fn environment(&mut self, doc: &Snapshot, span: SourceRange, depth: usize) -> Option<()> {
        let source = doc.source();
        let (name, body) = environment_bounds(doc, span)?;
        match name {
            "thebibliography" | "figure" | "figure*" | "tikzpicture" if self.math_preview => {
                self.source_environment(source, span, body, name);
                return Some(());
            }
            "enumerate" | "itemize" => return self.list(doc, span, body, name, depth),
            "table" | "table*" => return self.table(doc, span, body, depth),
            "tabular" if !self.in_cell => return self.tabular(doc, span, body, depth),
            _ => {}
        }
        if matches!(name, "equation" | "equation*" | "align" | "align*") {
            self.equations(doc, span, body, name);
            return Some(());
        }
        if name == "abstract" {
            let style = TextStyle::Heading(HeadingLevel::Subsection);
            self.generated(
                SourceRange::new(span.start, body.start),
                "Abstract".into(),
                style,
                Block::Both,
            );
            self.environment_body(source, body, None, depth);
            self.generated(
                SourceRange::new(body.end, span.end),
                String::new(),
                style,
                Block::End,
            );
            return Some(());
        }

        let (mut heading, counter) = match self.counters.theorems.get(name) {
            Some(theorem) => (theorem.title.clone(), theorem.counter.clone()),
            // Proofs routinely contain both numbered displays and references.
            None if name == "proof" => ("Proof".into(), None),
            None => return None,
        };
        let target = counter
            .and_then(|id| self.counters.step(&id))
            .map(|number| Target {
                name: heading.clone(),
                number,
            });
        if let Some(t) = &target {
            heading.push_str(&format!(" {}", t.number));
        }
        let mut args = Args::after(doc, body.start - 1);
        if let Some(note) = args.optional() {
            heading.push_str(&format!(" ({note})"));
        }
        heading.push_str(". ");
        let start = args.end();
        self.generated(
            SourceRange::new(span.start, start),
            heading,
            TextStyle::Theorem,
            Block::Start,
        );
        self.environment_body(source, SourceRange::new(start, body.end), target, depth);
        self.generated(
            SourceRange::new(body.end, span.end),
            String::new(),
            TextStyle::Theorem,
            Block::End,
        );
        Some(())
    }

    // The lossless parser treats unknown environments as opaque. Parse the
    // supported body and lift every local range back to manuscript bytes.
    fn environment_body(&mut self, source: &str, body: SourceRange, target: Option<Target>, depth: usize) {
        let base = self.parts.len();
        self.visit(
            &Snapshot::parse(source[body.start..body.end].to_owned()),
            target,
            depth + 1,
        );
        for part in &mut self.parts[base..] {
            part.shift(body.start);
        }
    }

    fn math(
        &mut self,
        source: &str,
        spans: MathSpans,
        block: Block,
        number: Option<String>,
        align: bool,
    ) {
        self.formulas.push((self.parts.len(), align));
        self.parts.push(Part {
            span: spans.whole,
            text: spans.whole.slice(source).unwrap().to_owned(),
            kind: PartKind::Math {
                spans,
                body: String::new(),
                number,
                align: None,
            },
            block,
        });
    }
}

fn environment_bounds(doc: &Snapshot, span: SourceRange) -> Option<(&str, SourceRange)> {
    let source = doc.source();
    let mut args = Args::after(doc, span.start);
    if &source[span.start..args.end()] != r"\begin" {
        return None;
    }
    let name = args.required()?;
    // A mismatched nested end can leave a malformed node whose last
    // command happens to close the outer environment.
    if span.end == source.len() && doc.diagnostics().iter().any(|d| {
        d.span == span && d.kind == sudare_core::DiagnosticKind::UnclosedEnvironment
    }) {
        return None;
    }
    let close = tokens(doc, span)
        .iter()
        .rev()
        .find(|t| t.span.slice(source) == Some(r"\end"))?;
    let mut end = Args::after(doc, close.span.start);
    if end.required()? != name || end.end() != span.end || close.span.start < args.end() {
        return None;
    }
    Some((name, SourceRange::new(args.end(), close.span.start)))
}

// Let RaTeX decide command coverage and single-token arguments. Keep
// definitions, failed expansions and parser resource limits under core control.
fn renderer_candidate(node: &Node) -> bool {
    match node.kind {
        NodeKind::MacroDefinition => false,
        NodeKind::Opaque(reason) => matches!(
            reason,
            OpaqueReason::UnknownCommand
                | OpaqueReason::UnknownEnvironment
                | OpaqueReason::Malformed
        ),
        _ => node.children.iter().all(renderer_candidate),
    }
}

fn shifted(span: SourceRange, by: usize) -> SourceRange {
    SourceRange::new(span.start + by, span.end + by)
}

fn shifted_math(spans: MathSpans, by: usize) -> MathSpans {
    MathSpans { whole: shifted(spans.whole, by), body: shifted(spans.body, by) }
}

impl Part {
    fn shift(&mut self, by: usize) {
        self.span = shifted(self.span, by);
        if let PartKind::Math { spans, .. } = &mut self.kind {
            *spans = shifted_math(*spans, by);
        }
    }
}

fn trimmed(source: &str, start: usize, end: usize) -> SourceRange {
    let text = source[start..end].trim_start();
    let start = end - text.len();
    SourceRange::new(start, start + text.trim_end().len())
}

fn tokens(doc: &Snapshot, span: SourceRange) -> &[Token] {
    let tokens = doc.tokens();
    let start = tokens.partition_point(|t| t.span.end <= span.start);
    let end = tokens.partition_point(|t| t.span.start < span.end);
    &tokens[start..end]
}
