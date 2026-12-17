use super::*;

// Row separators inside a group or a nested matrix belong to that formula.
fn math_tokens(doc: &Snapshot, body: SourceRange) -> impl Iterator<Item = (Token, &str, bool)> {
    let mut depth = 0usize;
    tokens(doc, body).iter().map(move |&t| {
        let text = t.span.slice(doc.source()).unwrap();
        let outer = depth == 0;
        match text {
            "{" | r"\begin" => depth += 1,
            "}" | r"\end" => depth = depth.saturating_sub(1),
            _ => {}
        }
        (t, text, outer)
    })
}

impl Builder {
    pub(super) fn equations(
        &mut self,
        doc: &Snapshot,
        whole: SourceRange,
        body: SourceRange,
        name: &str,
    ) {
        let align = name.starts_with("align");
        let mut rows = Vec::new();
        let mut start = body.start;
        let mut labels = Vec::new();
        let mut tag = None;
        let mut suppress = false;
        let mut content = false;
        let mut skip = start;
        for (t, text, outer) in math_tokens(doc, body) {
            if t.span.start < skip
                || matches!(
                    t.kind,
                    TokenKind::Comment | TokenKind::Space | TokenKind::Newline
                )
            {
                continue;
            }
            match text {
                r"\\" if outer && align => {
                    let mut args = Args::after(doc, t.span.start);
                    args.take(TokenKind::Star);
                    args.optional();
                    rows.push((
                        SourceRange::new(start, t.span.start),
                        suppress,
                        tag.take(),
                        std::mem::take(&mut labels),
                    ));
                    start = args.end();
                    content = false;
                    suppress = false;
                }
                r"\label" => {
                    let mut args = Args::after(doc, t.span.start);
                    if let Some(key) = args.required() {
                        labels.push(key);
                        skip = args.end();
                    }
                }
                r"\notag" | r"\nonumber" if outer => suppress = true,
                r"\tag" if outer => {
                    tag = Args::after(doc, t.span.start).required();
                }
                _ => content = true,
            }
            skip = skip.max(start);
        }
        if content || rows.is_empty() {
            rows.push((SourceRange::new(start, body.end), suppress, tag, labels));
        }
        // Partition the entire source, including delimiters and row separators.
        // Selecting across all rows therefore copies the original environment.
        for (i, (body, suppress, tag, labels)) in rows.iter().enumerate() {
            let start = if i == 0 { whole.start } else { body.start };
            let end = rows.get(i + 1).map_or(whole.end, |next| next.0.start);
            let spans = MathSpans {
                body: *body,
                whole: SourceRange::new(start, end),
            };
            let number = if let Some(tag) = tag {
                Some((*tag).to_owned())
            } else if !name.ends_with('*') && !suppress {
                self.counters.step("equation")
            } else {
                None
            };
            if let Some(n) = &number {
                for key in labels {
                    self.labels.insert(
                        (*key).into(),
                        Target {
                            name: "Equation".into(),
                            number: n.clone(),
                        },
                    );
                }
            }
            if self.math_preview {
                self.math(doc.source(), spans, Block::Both, number, align);
            } else {
                push_text(
                    &mut self.parts,
                    doc.source(),
                    spans.whole,
                    TextStyle::Source,
                    true,
                );
            }
        }
    }
}

// Remove metadata only from the renderer input. Keep nested alignment markers.
pub(super) fn formula_body(
    doc: &Snapshot,
    span: SourceRange,
    labels: &HashMap<String, Target>,
    aligned: bool,
    number: Option<&str>,
    macros: &mut sudare_core::MathExpander<'_>,
) -> Option<(String, Option<usize>)> {
    let mut result = String::new();
    let mut skip = span.start;
    let mut align = None;
    for (t, text, outer) in math_tokens(doc, span) {
        if t.span.start < skip {
            continue;
        }
        if result.len() > sudare_core::MAX_FORMULA_BYTES {
            return None;
        }
        match text {
            r"\label" | r"\ref" | r"\eqref" | r"\autoref" => {
                let mut args = Args::after(doc, t.span.start);
                if let Some(key) = args.required() {
                    skip = args.end();
                    if text != r"\label" {
                        if let Some(value) = reference(labels, text, key) {
                            result.push_str(&format!(r"\text{{{value}}}"));
                        } else {
                            result.push_str(r"\mathbf{??}");
                        }
                    } else {
                        result.push(' ');
                    }
                    continue;
                }
            }
            r"\notag" | r"\nonumber" if outer => {
                result.push(' ');
                continue;
            }
            r"\tag" if outer && number.is_some() => {
                let mut args = Args::after(doc, t.span.start);
                if args.required() == number {
                    skip = args.end();
                    result.push(' ');
                    continue;
                }
            }
            _ if t.kind == TokenKind::Comment => continue,
            _ if t.kind == TokenKind::ControlWord => {
                if let Some((call, replacement)) = macros.expand_at(t.span, span.end).ok()? {
                    // Keep adjacent control words separate. Alignment offsets
                    // below must refer to the expanded renderer input.
                    result.push(' ');
                    result.push_str(&replacement);
                    skip = call.end;
                    continue;
                }
            }
            _ if aligned && outer && t.kind == TokenKind::Text && text.contains('&') => {
                if let Some(i) = text.find('&') {
                    align.get_or_insert(result.len() + i);
                }
                // An empty ordinary atom preserves relation spacing even on
                // continuation rows beginning with an alignment marker.
                result.push_str(&text.replace('&', "{}"));
                continue;
            }
            _ => {}
        }
        result.push_str(text);
    }
    (result.len() <= sudare_core::MAX_FORMULA_BYTES).then_some((result, align))
}
