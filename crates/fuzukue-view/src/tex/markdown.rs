//! Serialization for GPUI and the corresponding TeX source map.

use super::{marker, plain_runs, table, Block, Flow, Inline, ManuscriptText, Range, Run, Style};

/// Prefix of the inline code span used for a hanging list label in the paper view.
pub const ITEM_LABEL_PREFIX: &str = "fuzukue-item:";

#[derive(Debug, Default, PartialEq, Eq)]
pub struct TexMarkdown {
    pub markdown: String,
    spans: Vec<SourceSpan>,
}

#[derive(Debug, PartialEq, Eq)]
struct SourceSpan {
    markdown: Range<usize>,
    tex: Range<usize>,
    exact: bool,
    math_body: Option<(Range<usize>, Range<usize>)>,
}

impl TexMarkdown {
    pub fn unmapped(markdown: String) -> Self {
        Self { markdown, ..Self::default() }
    }

    /// Show the original source with an exact selection mapping in a code block.
    pub fn raw_source(tex: &str) -> Self {
        let fence = fence(tex, '`', 3);
        let mut display = Self::unmapped(format!("{fence}tex\n"));
        display.push_mapped(tex, 0..tex.len(), true);
        display.markdown.push_str(&format!("\n{fence}"));
        display
    }

    pub(crate) fn push_mapped(&mut self, text: &str, source: Range<usize>, exact: bool) {
        if text.is_empty() {
            return;
        }
        let start = self.markdown.len();
        self.markdown.push_str(text);
        self.spans.push(SourceSpan {
            markdown: start..self.markdown.len(),
            tex: source,
            exact,
            math_body: None,
        });
    }

    /// Combine card sections while keeping ranges relative to the full card body.
    pub fn append(&mut self, other: Self, tex_offset: usize) {
        if other.markdown.is_empty() {
            return;
        }
        if !self.markdown.is_empty() {
            self.markdown.push_str("\n\n");
        }
        let offset = self.markdown.len();
        self.markdown.push_str(&other.markdown);
        self.spans
            .extend(other.spans.into_iter().map(|span| SourceSpan {
                markdown: (span.markdown.start + offset)..(span.markdown.end + offset),
                tex: (span.tex.start + tex_offset)..(span.tex.end + tex_offset),
                exact: span.exact,
                math_body: span.math_body.map(|(markdown, tex)| {
                    ((markdown.start + offset)..(markdown.end + offset),
                     (tex.start + tex_offset)..(tex.end + tex_offset))
                }),
            }));
    }

    /// Convert a selection in the GPUI Markdown source to a range in the card.
    pub fn tex_range(&self, markdown: Range<usize>) -> Option<Range<usize>> {
        if let Some(range) = self.spans.iter().find_map(|span| {
            let (body, tex) = span.math_body.as_ref()?;
            (body.start <= markdown.start && markdown.end <= body.end && !markdown.is_empty())
                .then(|| tex.start + markdown.start - body.start..tex.start + markdown.end - body.start)
        }) {
            return Some(range);
        }
        self.project(markdown, |span| (&span.markdown, &span.tex))
    }

    /// Render a source quote contained in one literal formula as Markdown math.
    pub fn math_quote(&self, tex: Range<usize>) -> Option<String> {
        self.spans.iter().find_map(|span| {
            let (body, source) = span.math_body.as_ref()?;
            if span.tex == tex {
                return Some(self.markdown.get(span.markdown.clone())?.to_owned());
            }
            if !tex.is_empty() && source.start <= tex.start && tex.end <= source.end {
                let start = body.start + (tex.start - source.start);
                let end = start + tex.len();
                return Some(math_markdown(self.markdown.get(start..end)?, false));
            }
            None
        })
    }

    /// Find where a saved card source range appears in the current GPUI Markdown source.
    pub fn markdown_range(&self, tex: Range<usize>) -> Option<Range<usize>> {
        self.project(tex, |span| (&span.tex, &span.markdown))
    }

    fn project(
        &self,
        range: Range<usize>,
        select: impl Fn(&SourceSpan) -> (&Range<usize>, &Range<usize>),
    ) -> Option<Range<usize>> {
        self.spans
            .iter()
            .filter_map(|span| {
                let (from, to) = select(span);
                let start = from.start.max(range.start);
                let end = from.end.min(range.end);
                (start < end).then(|| {
                    if span.exact {
                        to.start + (start - from.start)..to.start + (end - from.start)
                    } else {
                        to.clone()
                    }
                })
            })
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
    }
}

struct Markdown<'a> {
    tex: &'a str,
    output: TexMarkdown,
    prefix: String,
    manuscript: bool,
    unreadable: bool,
    in_table: bool,
    graphics: Option<Vec<String>>,
    references_heading: &'a str,
    references_empty: &'a str,
}

impl Markdown<'_> {
    fn write(&mut self, text: &str) {
        for line in text.split_inclusive('\n') {
            if self.output.markdown.is_empty() || self.output.markdown.ends_with('\n') {
                self.output.markdown.push_str(&self.prefix);
            }
            self.output.markdown.push_str(line);
        }
    }

    fn mapped(&mut self, value: &str, source: Range<usize>, exact: bool) {
        if value.is_empty() {
            return;
        }
        let start = self.output.markdown.len();
        let has_prefix = self.output.markdown.is_empty() || self.output.markdown.ends_with('\n');
        self.write(value);
        if source.is_empty() {
            return;
        }
        let start = start + if has_prefix { self.prefix.len() } else { 0 };
        self.output.spans.push(SourceSpan {
            markdown: start..self.output.markdown.len(),
            tex: source,
            exact: exact && (self.prefix.is_empty() || !value.contains('\n')),
            math_body: None,
        });
    }

    fn math(&mut self, latex: &str, source: Range<usize>, display: bool) {
        let markdown = math_markdown(latex, display);
        let raw_body_offset = self.tex.get(source.clone()).and_then(|raw| {
            [("$$", "$$"), (r"\[", r"\]"), (r"\(", r"\)"), ("$", "$")]
                .into_iter()
                .find_map(|(open, close)| {
                    let body = raw.strip_prefix(open)?.strip_suffix(close)?;
                    let trimmed = body.trim_start();
                    (trimmed.trim_end() == latex).then(|| open.len() + body.len() - trimmed.len())
                })
        });
        let before = self.output.spans.len();
        self.mapped(&markdown, source, false);
        if let Some(span) = self.output.spans.get_mut(before) {
            if let Some(raw_body_offset) = raw_body_offset {
                let offset = (markdown.len() - latex.len()) / 2;
                let start = span.markdown.start + offset;
                let end = start + latex.len();
                if self.output.markdown.get(start..end) == Some(latex) {
                    let tex = span.tex.start + raw_body_offset;
                    span.math_body = Some((start..end, tex..tex + latex.len()));
                }
            }
        }
    }

    fn literal(&mut self, value: &str, source: Range<usize>) {
        let exact = self.tex.get(source.clone()) == Some(value);
        let mut start = 0;
        for (index, c) in value
            .char_indices()
            .filter(|(_, c)| c.is_ascii_punctuation())
        {
            self.literal_chunk(value, start..index, &source, exact, false);
            let end = index + c.len_utf8();
            self.literal_chunk(value, index..end, &source, exact, true);
            start = end;
        }
        self.literal_chunk(value, start..value.len(), &source, exact, false);
    }

    fn literal_chunk(
        &mut self,
        value: &str,
        chunk: Range<usize>,
        source: &Range<usize>,
        exact: bool,
        escape: bool,
    ) {
        if chunk.is_empty() {
            return;
        }
        let range = if exact {
            source.start + chunk.start..source.start + chunk.end
        } else {
            source.clone()
        };
        if escape {
            self.mapped(&format!("\\{}", &value[chunk]), range, false);
        } else {
            self.mapped(&value[chunk], range, exact);
        }
    }

    fn runs(&mut self, runs: &[Run]) {
        for run in runs {
            let source = run.source.clone();
            match &run.value {
                Inline::Text(value) => self.literal(value, source),
                Inline::Link(label, url) => {
                    self.write("[");
                    self.literal(label, source);
                    self.write("](<");
                    self.write(url);
                    self.write(">)");
                }
                Inline::Math(math) if !math.is_empty() => {
                    let math = if self.in_table {
                        std::borrow::Cow::Owned(table_math(math))
                    } else {
                        std::borrow::Cow::Borrowed(math.as_str())
                    };
                    self.math(&math, source, false);
                }
                Inline::Math(_) => {}
                Inline::Graphic(path) if self.graphics.is_some() && !self.in_table => {
                    let graphics = self.graphics.as_mut().unwrap();
                    let index = graphics.len();
                    graphics.push(path.clone());
                    let name = path.rsplit('/').next().unwrap_or_default().replace(['[', ']', '\n', '\r', '\\'], " ");
                    self.mapped(&format!("![{name}](fuzukue-tex-figure:{index})"), source, false);
                }
                Inline::Graphic(path) | Inline::Code(path) => {
                    let code = if matches!(run.value, Inline::Graphic(_)) {
                        path.rsplit('/').next().unwrap_or_default()
                    } else {
                        path
                    };
                    if self.manuscript && code.starts_with('\\') && self.tex.get(source.clone()) == Some(code) {
                        self.unreadable = true;
                    }
                    let fence = fence(code, '`', 1);
                    let pad = if !code.is_empty() && code.trim_matches(' ').is_empty() {
                        ""
                    } else {
                        " "
                    };
                    let code = if self.in_table {
                        std::borrow::Cow::Owned(code.replace('|', r"\|").replace('\n', " "))
                    } else {
                        std::borrow::Cow::Borrowed(code)
                    };
                    self.mapped(&format!("{fence}{pad}{code}{pad}{fence}"), source, false);
                }
                Inline::MarkdownCode(code) if self.in_table => {
                    let fence = fence(code, '\x60', 1);
                    let code = code.replace('|', r"\|").replace('\n', " ");
                    self.mapped(&format!("{fence} {code} {fence}"), source, false);
                }
                Inline::MarkdownCode(_) => self.mapped(&self.tex[source.clone()], source, true),
                Inline::Styled(style, children) => {
                    let (open, close) = match style {
                        Style::Italic => ("<em>", "</em>"),
                        Style::Bold => ("<strong>", "</strong>"),
                        Style::Footnote => ("〔注 ", "〕"),
                    };
                    if !children.is_empty() {
                        self.write(open);
                        self.runs(children);
                        self.write(close);
                    }
                }
                Inline::Break => self.mapped(if self.in_table { " " } else { "\\\n" }, source, false),
            }
        }
    }

    fn blocks(&mut self, blocks: &[Block]) {
        for (index, block) in blocks.iter().enumerate() {
            if index != 0 {
                self.write("\n\n");
            }
            self.block(block);
        }
    }

    fn block(&mut self, block: &Block) {
        let source = block.source.clone();
        match &block.value {
            Flow::Paragraph(runs) => self.runs(runs),
            Flow::Heading { level, title } => {
                self.write(&format!("{} ", "#".repeat(*level)));
                self.runs(title);
            }
            Flow::Math(math) if !math.is_empty() => {
                self.math(math, source, true);
            }
            Flow::Math(_) => {}
            Flow::Table(table) => self.table(table),
            Flow::Caption { label, text } => self.caption(*label, text),
            Flow::Title { title, author } => {
                if !title.is_empty() {
                    self.write("# ");
                    self.runs(title);
                    if !author.is_empty() {
                        self.write("\n\n");
                    }
                }
                self.runs(author);
            }
            Flow::Bibliography(items) => self.bibliography(items),
            Flow::Code { info, text } => {
                let delimiter = if info.contains('`') { '~' } else { '`' };
                let fence = fence(text, delimiter, 3);
                let space = if info.starts_with(delimiter) { " " } else { "" };
                let value = format!("{fence}{space}{info}\n{text}\n{fence}");
                let exact = self.tex.get(source.clone()) == Some(&value);
                self.mapped(&value, source, exact);
            }
            Flow::Center(body) if self.prefix.is_empty() && !body.is_empty() => {
                self.blockquote(Some("fuzukue-center"), |out| out.blocks(body));
            }
            Flow::Center(body) => self.blocks(body),
            Flow::Quote(body) => self.blockquote(Some("fuzukue-quote"), |out| out.blocks(body)),
            Flow::Abstract(body) => {
                self.write("**Abstract**");
                if !body.is_empty() {
                    self.write("\n\n");
                    self.blocks(body);
                }
            }
            Flow::Theorem { heading, body } if self.manuscript => {
                self.run_in(heading, body);
            }
            Flow::Theorem { heading, body } => {
                self.blockquote(Some("fuzukue-theorem"), |out| {
                    out.write("<strong>");
                    out.runs(heading);
                    out.write("</strong>");
                    if !body.is_empty() {
                        out.write("\n\n");
                        out.blocks(body);
                    }
                });
            }
            Flow::Environment { name, .. } if self.manuscript && !matches!(
                name.trim_end_matches('*'),
                "document" | "figure" | "table" | "subfigure" | "subtable" | "minipage"
                | "wrapfigure" | "wraptable" | "frame" | "proof" | "flushleft" | "flushright"
                | "titlepage" | "sloppypar" | "samepage" | "singlespace" | "doublespace"
                | "columns" | "column" | "tcolorbox" | "beamercolorbox" | "ack" | "acknowledgment"
                | "acknowledgements"
            ) => self.raw_tex(source),
            Flow::Environment { body, .. } if self.manuscript => self.blocks(body),
            Flow::Environment { name, body } => {
                self.runs(&[marker(name, source)]);
                if !body.is_empty() {
                    self.write("\n\n");
                    self.blocks(body);
                }
            }
            Flow::List { bibliography: true, items, .. } if self.manuscript => self.bibliography(items),
            Flow::List { start, items, bibliography } => {
                if *bibliography {
                    self.write("**References**\n\n");
                }
                for (index, item) in items.iter().enumerate() {
                    if index != 0 {
                        self.write("\n\n");
                    }
                    if let (None, Some(label)) = (start, &item.label) {
                        self.labeled_item(label, &item.body);
                    } else {
                        let marker = start
                            .map_or_else(|| "- ".into(), |start| format!("{}. ", start + index));
                        self.write(&marker);
                        let old = self.prefix.len();
                        self.prefix.push_str(&" ".repeat(marker.len()));
                        self.blocks(&item.body);
                        self.prefix.truncate(old);
                    }
                }
            }
        }
    }

    fn run_in(&mut self, heading: &[Run], body: &[Block]) {
        if heading.is_empty() {
            self.blocks(body);
            return;
        }
        self.write("**");
        self.runs(heading);
        if !plain_runs(heading).trim_end().ends_with(['.', ':', '?', '!']) {
            self.write(".");
        }
        self.write("**");
        match body.split_first() {
            Some((Block { value: Flow::Paragraph(runs), .. }, rest)) => {
                self.write(" ");
                self.runs(runs);
                if !rest.is_empty() {
                    self.write("\n\n");
                    self.blocks(rest);
                }
            }
            Some(_) => {
                self.write("\n\n");
                self.blocks(body);
            }
            None => {}
        }
    }

    fn caption(&mut self, label: Option<&str>, text: &[Run]) {
        self.blockquote(Some("fuzukue-caption"), |out| {
            if let Some(label) = label {
                out.write(&format!("**{label}.** "));
            }
            out.runs(text);
        });
    }

    fn labeled_item(&mut self, label: &[Run], body: &[Block]) {
        // The quote keeps continuation paragraphs aligned with the first.
        self.blockquote(None, |out| {
            let value = plain_runs(label).replace(['\n', '\r'], " ");
            let fence = fence(&value, '`', 1);
            let source = label
                .first()
                .zip(label.last())
                .map_or(0..0, |(first, last)| first.source.start..last.source.end);
            out.mapped(
                &format!("{fence} {ITEM_LABEL_PREFIX}{value} {fence}"),
                source,
                false,
            );
            if body.first().is_some_and(|block| !matches!(block.value, Flow::Paragraph(_))) {
                out.write("\n\n");
            }
            out.blocks(body);
        });
    }

    fn bibliography(&mut self, items: &[super::Item]) {
        self.write("## ");
        self.write(self.references_heading);
        if items.is_empty() {
            self.write("\n\n");
            self.write(self.references_empty);
        }
        for item in items {
            self.write("\n\n");
            if let Some(label) = &item.label {
                self.labeled_item(label, &item.body);
            } else {
                self.blocks(&item.body);
            }
        }
    }

    fn table(&mut self, table: &table::Table) {
        for caption in &table.captions {
            if self.manuscript {
                self.caption(Some("Table"), caption);
            } else {
                self.runs(caption);
            }
            self.write("\n\n");
        }
        for (index, row) in table.rows.iter().enumerate() {
            if index != 0 {
                self.write("\n");
            }
            self.write("|");
            self.in_table = true;
            let mut columns = 0;
            for (index, cell) in row.cells.iter().enumerate() {
                self.write(" ");
                if cell.span > 1 || index == 0 && row.rule_above {
                    self.write(&format!("<!--gpui-cell:{}:{}-->", cell.span, u8::from(index == 0 && row.rule_above)));
                }
                self.runs(&cell.content);
                self.write(" |");
                for _ in 1..cell.span {
                    self.write(" |");
                }
                columns += cell.span;
            }
            for _ in columns..table.columns.len() {
                self.write(" |");
            }
            self.in_table = false;
            if index == 0 {
                self.write("\n|");
                for align in &table.columns {
                    self.write(match align {
                        table::Align::Left => " :--- |",
                        table::Align::Center => " :---: |",
                        table::Align::Right => " ---: |",
                    });
                }
            }
        }
    }

    fn raw_tex(&mut self, source: Range<usize>) {
        self.unreadable = true;
        let raw = &self.tex[source.clone()];
        let fence = fence(raw, '`', 3);
        self.write(&format!("{fence}tex\n"));
        let mut start = source.start;
        for line in raw.split_inclusive('\n') {
            let end = start + line.len();
            self.mapped(line, start..end, true);
            start = end;
        }
        if !raw.ends_with('\n') {
            self.write("\n");
        }
        self.write(&fence);
    }

    fn blockquote(&mut self, surface: Option<&str>, body: impl FnOnce(&mut Self)) {
        let old = self.prefix.len();
        if !self.output.markdown.is_empty() && !self.output.markdown.ends_with('\n') {
            self.write("> ");
        }
        self.prefix.push_str("> ");
        // GPUI surfaces keep their children in the selectable document.
        if let Some(surface) = surface.filter(|_| old == 0) {
            self.write(&format!("[!{surface}]\n"));
        }
        body(self);
        self.prefix.truncate(old);
    }
}

/// Serialize a formula as standalone Markdown, even when it was parsed inside
/// a list or blockquote. Use a fence longer than any dollar run in the TeX.
pub fn math_markdown(latex: &str, display: bool) -> String {
    let fence = fence(latex, '$', if display { 2 } else { 1 });
    let pad = if display {
        "\n"
    } else if fence.len() > 1 {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{latex}{pad}{fence}")
}

fn table_math(math: &str) -> String {
    let mut output = String::with_capacity(math.len());
    let mut rest = math;
    while let Some(index) = rest.find(['\\', '|', '\n', '\r']) {
        output.push_str(&rest[..index]);
        rest = &rest[index..];
        let delimiter = match rest.as_bytes()[0] {
            b'\\' if rest.starts_with(r"\|") => {
                rest = &rest[2..];
                output.push_str(r"\Vert ");
                continue;
            }
            b'\\' => {
                let len = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                output.push_str(&rest[..len]);
                rest = &rest[len..];
                continue;
            }
            b'|' => r"\vert ",
            _ => " ",
        };
        output.push_str(delimiter);
        rest = &rest[1..];
    }
    output.push_str(rest);
    output
}

fn fence(value: &str, delimiter: char, minimum: usize) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in value.chars() {
        run = if c == delimiter { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    delimiter.to_string().repeat(minimum.max(longest + 1))
}

pub(super) fn serialize(tex: &str, blocks: &[Block]) -> TexMarkdown {
    serialize_blocks(tex, blocks, false, None, false).0
}

pub(super) fn serialize_manuscript(
    tex: &str, blocks: &[Block], text: Option<ManuscriptText<'_>>, graphics: bool,
) -> (TexMarkdown, bool, Vec<String>) {
    serialize_blocks(tex, blocks, true, text, graphics)
}

fn serialize_blocks(
    tex: &str, blocks: &[Block], manuscript: bool, text: Option<ManuscriptText<'_>>, graphics: bool,
) -> (TexMarkdown, bool, Vec<String>) {
    let mut markdown = Markdown {
        tex,
        output: TexMarkdown::default(),
        prefix: String::new(),
        manuscript,
        unreadable: false,
        in_table: false,
        graphics: graphics.then(Vec::new),
        references_heading: text.map_or("References", |text| text.references_heading),
        references_empty: text.map_or("No bibliography entries available.", |text| text.references_empty),
    };
    markdown.blocks(blocks);
    (markdown.output, markdown.unreadable, markdown.graphics.unwrap_or_default())
}
