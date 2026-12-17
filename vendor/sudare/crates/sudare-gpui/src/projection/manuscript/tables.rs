use super::*;

// Read only the column grammar. Commands in decorators and dimensions are
// never executed, and letters inside them do not become extra columns.
fn columns(doc: &Snapshot, spec: SourceRange) -> Option<Vec<Column>> {
    let source = doc.source();
    let mut result = Vec::new();
    let mut skip = 0;
    let mut align = Alignment::Left;
    for (i, ch) in spec.slice(source)?.char_indices() {
        let at = spec.start + i;
        if at < skip || ch.is_whitespace() || ch == '|' {
            continue;
        }
        let mut width = 0;
        match ch {
            'l' => align = Alignment::Left,
            'c' => align = Alignment::Center,
            'r' => align = Alignment::Right,
            '>' | '<' | '@' | '!' | 'p' | 'm' | 'b' => {
                let mut args = Args::after(doc, at);
                let group = args.group(false)?.slice(source)?;
                skip = args.end();
                if skip > spec.end {
                    return None;
                }
                if ch == '>' {
                    if group.contains(r"\centering") {
                        align = Alignment::Center;
                    } else if group.contains(r"\raggedleft") {
                        align = Alignment::Right;
                    }
                }
                if !matches!(ch, 'p' | 'm' | 'b') {
                    continue;
                }
                for unit in [r"\textwidth", r"\linewidth", r"\columnwidth"] {
                    if let Some(n) = group.trim().strip_suffix(unit) {
                        let factor = if n.trim().is_empty() {
                            1.
                        } else {
                            n.trim().parse::<f32>().ok()?
                        };
                        width = (factor.clamp(0., 1.) * 1000.).round() as u16;
                    }
                }
            }
            _ => return None,
        }
        result.push(Column {
            alignment: align,
            width,
        });
        align = Alignment::Left;
    }
    (!result.is_empty()).then_some(result)
}

struct Cell {
    content: SourceRange,
    col: usize,
    rule: bool,
}

fn cells(doc: &Snapshot, count: usize) -> Option<(Vec<Cell>, bool)> {
    let source = doc.source();
    let mut result = Vec::new();
    let mut start = 0;
    let mut col = 0;
    let mut rule = false;
    // Split text nodes only. Escapes, comments, grouped arguments, formulas
    // (including matrices) and other environments all own their separators.
    for node in doc.nodes() {
        if node.span.start < start {
            continue;
        }
        let text = node.span.slice(source)?;
        if node.kind == NodeKind::Text {
            for (offset, _) in text.match_indices('&') {
                let end = node.span.start + offset;
                result.push(Cell {
                    content: trimmed(source, start, end),
                    col,
                    rule,
                });
                col += 1;
                if col >= count {
                    return None;
                }
                rule = false;
                start = end + 1;
            }
        } else if matches!(text, r"\toprule" | r"\midrule" | r"\bottomrule" | r"\hline")
            && col == 0
            && source[start..node.span.start].trim().is_empty()
        {
            rule = true;
            start = node.span.end;
        } else if matches!(text, r"\\" | r"\tabularnewline") {
            result.push(Cell {
                content: trimmed(source, start, node.span.start),
                col,
                rule,
            });
            let mut args = Args::after(doc, node.span.start);
            args.take(TokenKind::Star);
            args.optional();
            start = args.end();
            col = 0;
            rule = false;
        }
    }
    let content = trimmed(source, start, source.len());
    if col > 0 || content.start != content.end {
        result.push(Cell { content, col, rule });
        rule = false;
    }
    (!result.is_empty()).then_some((result, rule))
}

impl Builder {
    pub(super) fn tabular(
        &mut self,
        doc: &Snapshot,
        span: SourceRange,
        body: SourceRange,
        depth: usize,
    ) -> Option<()> {
        let mut args = Args::after(doc, body.start - 1);
        args.optional();
        let spec = columns(doc, args.group(false)?)?;
        let base = args.end();
        let source = doc.source();
        let inner = Snapshot::parse(source.get(base..body.end)?.to_owned());
        let (cells, bottom) = cells(&inner, spec.len())?;
        let mut previous = span.start;
        self.in_cell = true;
        for cell in cells {
            let content = SourceRange::new(base + cell.content.start, base + cell.content.end);
            self.generated(
                SourceRange::new(previous, content.start),
                String::new(),
                TextStyle::Prose,
                Block::Cell {
                    column: spec[cell.col],
                    first: cell.col == 0,
                    rule: cell.rule,
                },
            );
            self.environment_body(source, content, None, depth);
            previous = content.end;
        }
        self.in_cell = false;
        self.generated(
            SourceRange::new(previous, span.end),
            String::new(),
            TextStyle::Prose,
            Block::TableEnd { rule: bottom },
        );
        Some(())
    }

    pub(super) fn table(
        &mut self,
        doc: &Snapshot,
        span: SourceRange,
        body: SourceRange,
        depth: usize,
    ) -> Option<()> {
        let mut args = Args::after(doc, body.start - 1);
        args.optional();
        let base = args.end();
        let source = doc.source();
        let inner = Snapshot::parse(source.get(base..body.end)?.to_owned());
        let mut previous = span.start;
        let mut pending = base;
        let mut target = None;
        // Keep ordinary content in runs, including spaces and references
        // around the tabular. Consume only known float setup and caption syntax.
        let directives = inner.nodes().iter().filter_map(|node| {
            let start = base + node.span.start;
            let end = base + node.span.end;
            let text = &source[start..end];
            if text == r"\centering"
                || (node.kind == NodeKind::MacroDefinition
                    && text.starts_with(r"\renewcommand{\arraystretch}{"))
            {
                return Some((start, end, None));
            }
            let mut args = Args::after(doc, start);
            if &source[start..args.end()] != r"\caption" {
                return None;
            }
            args.group(true);
            let caption = args.group(false)?;
            (args.end() == end).then_some((start, end, Some(caption)))
        });
        for (start, end, caption) in directives.chain([(body.end, body.end, None)]) {
            let run = trimmed(source, pending, start);
            if run.start != run.end {
                if previous < run.start {
                    self.generated(
                        SourceRange::new(previous, run.start),
                        String::new(),
                        TextStyle::Prose,
                        Block::Inline,
                    );
                }
                self.environment_body(source, run, target.clone(), depth);
                previous = run.end;
            }
            if let Some(caption) = caption {
                self.tables += 1;
                target = Some(Target {
                    name: "Table".into(),
                    number: self.tables.to_string(),
                });
                self.generated(
                    SourceRange::new(previous, caption.start),
                    format!("Table {}. ", self.tables),
                    TextStyle::Theorem,
                    Block::Start,
                );
                self.environment_body(source, caption, target.clone(), depth);
                previous = caption.end;
            }
            pending = end;
        }
        self.generated(
            SourceRange::new(previous, span.end),
            String::new(),
            TextStyle::Prose,
            Block::End,
        );
        Some(())
    }
}
