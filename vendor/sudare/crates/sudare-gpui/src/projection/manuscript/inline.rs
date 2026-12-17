use super::*;

// Inspect only the outer nodes of a known text argument. In particular, never
// search command arguments, definitions, verbatim or comments for delimiters.
fn inline_math(node: &Node, base: usize) -> Option<MathSpans> {
    if !matches!(
        node.kind,
        NodeKind::Math(MathKind::InlineDollar | MathKind::Parentheses)
    ) || !renderer_candidate(node)
    {
        return None;
    }
    Some(shifted_math(node.math_spans()?, base))
}

fn argument_math(source: &str, body: SourceRange, out: &mut Vec<MathSpans>) {
    let inner = Snapshot::parse(body.slice(source).unwrap().to_owned());
    out.extend(
        inner
            .nodes()
            .iter()
            .filter_map(|n| inline_math(n, body.start)),
    );
}

impl Builder {
    // Preserve all bytes between formulas. Expansion happens later against
    // the manuscript's definitions at the lifted offsets.
    fn with_inline_math(
        &mut self,
        source: &str,
        span: SourceRange,
        style: TextStyle,
        formulas: Vec<MathSpans>,
    ) {
        let mut at = span.start;
        for spans in formulas {
            if at < spans.whole.start {
                push_text(
                    &mut self.parts,
                    source,
                    SourceRange::new(at, spans.whole.start),
                    style,
                    false,
                );
            }
            let block = match style {
                TextStyle::Heading(level) => Block::Heading(level),
                _ => Block::Inline,
            };
            self.math(source, spans, block, None, false);
            at = spans.whole.end;
        }
        if at < span.end {
            push_text(
                &mut self.parts,
                source,
                SourceRange::new(at, span.end),
                style,
                false,
            );
        }
    }

    pub(super) fn emphasis(&mut self, doc: &Snapshot, node: &Node) -> Option<()> {
        let source = doc.source();
        let args = Args::after(doc, node.span.start);
        if &source[node.span.start..args.end()] != r"\emph" {
            return None;
        }
        let group = node.children.first()?;
        // Keep ordinary emphasized prose consistent with terms that include
        // a formula. Leave empty or unsupported arguments in source form.
        let mut supported = !group.children.is_empty();
        let mut formulas = Vec::new();
        for child in &group.children {
            if let Some(spans) = inline_math(child, 0) {
                formulas.push(spans);
            } else if !matches!(child.kind, NodeKind::Text | NodeKind::Trivia) {
                supported = false;
            }
        }
        if !supported {
            self.with_inline_math(source, node.span, TextStyle::Source, formulas);
            return Some(());
        }
        let text = SourceRange::new(group.span.start + 1, group.span.end - 1);
        self.styled_argument(source, node.span, text, TextStyle::Emphasis, formulas);
        Some(())
    }

    fn styled_argument(
        &mut self,
        source: &str,
        span: SourceRange,
        text: SourceRange,
        style: TextStyle,
        formulas: Vec<MathSpans>,
    ) {
        self.generated(
            SourceRange::new(span.start, text.start),
            String::new(),
            style,
            Block::Inline,
        );
        self.with_inline_math(source, text, style, formulas);
        self.generated(
            SourceRange::new(text.end, span.end),
            String::new(),
            style,
            Block::Inline,
        );
    }

    pub(super) fn heading_alternative(
        &mut self,
        source: &str,
        span: SourceRange,
        mut args: Args<'_>,
        style: TextStyle,
    ) -> Option<usize> {
        let text = args.group(false)?;
        args.group(false)?;
        if args.end() != span.end {
            return None;
        }
        // The second argument is the PDF bookmark. Keep its source attached
        // to the closing delimiter, with no math candidates or label effects.
        let mut formulas = Vec::new();
        if self.math_preview {
            argument_math(source, text, &mut formulas);
        }
        self.styled_argument(source, span, text, style, formulas);
        Some(span.end)
    }

    pub(super) fn citation_notes(
        &mut self,
        source: &str,
        span: SourceRange,
        mut args: Args<'_>,
        style: TextStyle,
    ) -> Option<usize> {
        let first = args.group(true)?;
        let second = args.group(true);
        args.required()?;
        if args.end() != span.end {
            return None;
        }
        let mut formulas = Vec::new();
        argument_math(source, first, &mut formulas);
        if let Some(second) = second {
            argument_math(source, second, &mut formulas);
        }
        if formulas.is_empty() {
            return None;
        }
        // Options have no generated citation. Leave the command, punctuation
        // and key list exactly as the existing source fallback displays them.
        let style = if style == TextStyle::Prose {
            TextStyle::Source
        } else {
            style
        };
        self.with_inline_math(source, span, style, formulas);
        Some(span.end)
    }

    pub(super) fn source_environment(
        &mut self,
        source: &str,
        span: SourceRange,
        body: SourceRange,
        name: &str,
    ) {
        let mut formulas = Vec::new();
        match name {
            "thebibliography" => bibliography(source, body, &mut formulas),
            "tikzpicture" => tikz_labels(source, body, &mut formulas),
            _ => {
                let figure = Snapshot::parse(body.slice(source).unwrap().to_owned());
                for node in figure.nodes() {
                    if node.kind == NodeKind::Opaque(OpaqueReason::UnknownEnvironment)
                        && let Some(("tikzpicture", picture)) =
                            environment_bounds(&figure, node.span)
                    {
                        tikz_labels(source, shifted(picture, body.start), &mut formulas);
                    }
                }
            }
        }
        self.with_inline_math(source, span, TextStyle::Source, formulas);
    }
}

fn bibliography(source: &str, body: SourceRange, out: &mut Vec<MathSpans>) {
    let inner = Snapshot::parse(body.slice(source).unwrap().to_owned());
    let mut entry = false;
    for node in inner.nodes() {
        if node.kind == NodeKind::Opaque(OpaqueReason::UnknownCommand) {
            let mut args = Args::after(&inner, node.span.start);
            if &inner.source()[node.span.start..args.end()] == r"\bibitem" {
                args.group(true);
                entry = args.required().is_some() && args.end() == node.span.end;
            }
        }
        if entry && let Some(spans) = inline_math(node, body.start) {
            out.push(spans);
        }
    }
}

// This is still a source view of the drawing. Label math stays between its
// own braces on the original path, with coordinates and styles intact.
fn tikz_labels(source: &str, body: SourceRange, out: &mut Vec<MathSpans>) {
    let picture = Snapshot::parse(body.slice(source).unwrap().to_owned());
    let mut skip = 0;
    let mut brackets = 0usize;
    for node in picture.nodes() {
        if node.span.start < skip {
            continue;
        }
        match node.span.slice(picture.source()) {
            Some("[") => brackets += 1,
            Some("]") => brackets = brackets.saturating_sub(1),
            _ => {}
        }
        if brackets != 0
            || !matches!(
                node.kind,
                NodeKind::Text | NodeKind::Opaque(OpaqueReason::UnknownCommand)
            )
        {
            continue;
        }
        let mut args = Args::after(&picture, node.span.start);
        if !matches!(
            &picture.source()[node.span.start..args.end()],
            "node" | r"\node"
        ) {
            continue;
        }
        args.group(true);
        if let Some(label) = args.group(false) {
            argument_math(source, shifted(label, body.start), out);
            skip = args.end();
        }
    }
}
