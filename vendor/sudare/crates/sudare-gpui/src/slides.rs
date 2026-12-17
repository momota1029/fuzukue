//! Literal, line-oriented Beamer subset. All ranges refer to the original UTF-8
//! manuscript. Unknown structure falls back to the ordinary mixed view.
use crate::{SourceEdit, SourceRange as Span};

/// Literal Beamer paper geometry and localized editing controls supplied by the host.
#[derive(Clone, PartialEq)]
pub struct Beamer {
    pub width_mm: f32,
    pub height_mm: f32,
    pub absolute: bool,
    pub convert: String,
    pub hint: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Position {
    pub width: f32,
    pub x: f32,
    pub y: f32,
    pub coordinates: Span,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    Frame,
    Title,
    Paragraph,
    Item(usize),
    Block,
    Free(Position),
}

#[derive(Clone, Debug)]
pub(crate) struct Unit {
    pub kind: Kind,
    pub span: Span,
    pub title: Option<Span>,
    pub body: Option<Span>,
    pub group: usize,
    pub column: (f32, f32),
    in_column: bool,
}

impl Unit {
    pub fn visible(&self) -> impl Iterator<Item = Span> {
        self.title.into_iter().chain(self.body)
    }
    pub fn can_float(&self) -> bool {
        !self.in_column && matches!(self.kind, Kind::Paragraph | Kind::Block)
    }

    pub fn compatible(&self, other: &Self) -> bool {
        self.group == other.group
            && match (self.kind, other.kind) {
                (Kind::Frame, Kind::Frame) | (Kind::Item(_), Kind::Item(_)) => true,
                (Kind::Paragraph | Kind::Block, Kind::Paragraph | Kind::Block) => true,
                _ => false,
            }
    }
}

#[derive(Default, Clone)]
pub(crate) struct Deck(pub Vec<Unit>);

fn code(line: &str) -> &str {
    let mut escape = false;
    for (i, c) in line.char_indices() {
        if c == '%' && !escape {
            return line[..i].trim();
        }
        escape = c == '\\' && !escape;
    }
    line.trim()
}

fn balanced(line: &str) -> bool {
    let mut depth = 0;
    let mut escaped = false;
    let mut math = false;
    for c in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            '$' => math = !math,
            _ => {}
        }
    }
    depth == 0
        && !math
        && !escaped
        && ![
            "\\begin",
            "\\end",
            "\\verb",
            "\\input",
            "\\include",
            "\\def",
            "\\newcommand",
            "\\if",
            "\\else",
            "\\fi",
            "\\catcode",
            "\\pause",
            "\\onslide",
            "\\frame",
            "\\section",
            "\\subsection",
            "\\setlength",
            "\\renewcommand",
            "\\let",
            "\\global",
            "\\textblockorigin",
            "\\column",
            "\\item",
            "\\frametitle",
            "\\par ",
            "\\[",
            "\\]",
        ]
        .iter()
        .any(|s| line.contains(s))
        && line.matches("\\(").count() == line.matches("\\)").count()
}

fn options(mut s: &str) -> Option<&str> {
    s = s.trim_start();
    while let Some(end) = match s.chars().next() {
        Some('<') => Some('>'),
        Some('[') => Some(']'),
        _ => None,
    } {
        let (opt, rest) = s.split_once(end)?;
        if opt.contains("fragile") || opt.contains('{') {
            return None;
        }
        s = rest.trim_start();
    }
    Some(s)
}

fn dimension(s: &str) -> Option<f32> {
    let s = s.trim();
    if !s
        .strip_suffix("mm")
        .or_else(|| s.strip_suffix("cm"))?
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    let n = if let Some(v) = s.strip_suffix("mm") {
        v.parse::<f32>().ok()?
    } else {
        s.strip_suffix("cm")?.parse::<f32>().ok()? * 10.
    };
    ((0.0..=160.).contains(&n)).then_some(n)
}

fn position(s: &str, offset: usize) -> Option<Position> {
    let (w, rest) = s.strip_prefix('{')?.split_once('}')?;
    let width = dimension(w)?;
    let coords = rest.trim().strip_prefix('(')?.strip_suffix(')')?;
    let (x, y) = coords.split_once(',')?;
    let start = offset + s.len() - coords.len() - 1;
    (width > 0.).then_some(Position {
        width,
        x: dimension(x)?,
        y: dimension(y)?,
        coordinates: Span::new(start, start + coords.len()),
    })
}

fn title(arg: &str, end: usize) -> Option<Span> {
    let t = arg.strip_prefix('{')?.strip_suffix('}')?;
    if !balanced(t) || t.contains("}{") {
        return None;
    }
    Some(Span::new(end - 1 - t.len(), end - 1))
}

impl Deck {
    fn for_paper(source: &str, range: Span, cfg: &Beamer) -> Option<Self> {
        let deck = Self::parse(source, range)?;
        for unit in &deck.0 {
            if let Kind::Free(p) = unit.kind
                && (!cfg.absolute || p.x + p.width > cfg.width_mm || p.y >= cfg.height_mm)
            {
                return None;
            }
        }
        Some(deck)
    }
    pub fn parse(source: &str, range: Span) -> Option<Self> {
        let mut lines = Vec::new();
        let mut offset = range.start;
        for raw in range.slice(source)?.split_inclusive('\n') {
            let text = code(raw);
            let start = offset + raw.len() - raw.trim_start().len();
            if !text.is_empty() {
                lines.push((
                    offset,
                    start,
                    text,
                    offset + raw.trim_end_matches(['\r', '\n']).len(),
                ));
            }
            offset += raw.len();
        }
        let mut units: Vec<Unit> = Vec::new();
        let mut frame = None;
        let mut group = 0;
        let mut list = None;
        let mut columns = false;
        let mut column = (0., 1.);
        let mut col_env = false;
        let mut closed_column = false;
        let mut i = 0;
        while i < lines.len() {
            let (lo, start, line, hi) = lines[i];
            i += 1;
            let mut unit = Unit {
                kind: Kind::Paragraph,
                span: Span::new(lo, hi),
                title: None,
                body: None,
                group,
                column,
                in_column: columns,
            };
            if frame.is_none() {
                let arg = options(line.strip_prefix("\\begin{frame}")?)?;
                frame = Some(units.len());
                unit.kind = Kind::Frame;
                unit.group = 0;
                if !arg.is_empty() {
                    unit.title = Some(title(arg, start + line.len())?);
                }
                group += 1;
            } else if let Some((env, n)) = list {
                if line == format!("\\end{{{env}}}") {
                    list = None;
                    group += 1;
                    continue;
                }
                let body = options(line.strip_prefix("\\item")?)?;
                if body.is_empty() || !balanced(body) || line[5..].starts_with(char::is_alphabetic) {
                    return None;
                }
                unit.kind = Kind::Item(n);
                unit.body = Some(Span::new(start + line.len() - body.len(), start + line.len()));
                list = Some((env, if n == 0 { 0 } else { n + 1 }));
            } else if line == "\\end{frame}" && !columns {
                units[frame.take()?].span.end = hi;
                continue;
            } else if line.starts_with("\\begin{columns}") && !columns {
                if !options(line.strip_prefix("\\begin{columns}")?)?.is_empty() {
                    return None;
                }
                columns = true;
                column = (0., 0.);
                group += 1;
                continue;
            } else if columns && !col_env && line == "\\end{columns}" {
                columns = false;
                column = (0., 1.);
                group += 1;
                continue;
            } else if columns && col_env && line == "\\end{column}" {
                col_env = false;
                closed_column = true;
                continue;
            } else if columns
                && !col_env
                && (line.starts_with("\\column") || line.starts_with("\\begin{column}"))
            {
                closed_column = false;
                col_env = line.starts_with("\\begin");
                let arg = options(
                    line.strip_prefix("\\column")
                        .or_else(|| line.strip_prefix("\\begin{column}"))?,
                )?;
                let w = arg
                    .strip_prefix('{')?
                    .strip_suffix("\\textwidth}")?
                    .parse::<f32>()
                    .ok()?;
                column = (column.0 + column.1, w);
                if !(w >= 0.2 && column.0 + w <= 1.001) {
                    return None;
                }
                group += 1;
                continue;
            } else if columns && (column.1 == 0. || closed_column) {
                return None;
            } else if let Some(arg) = line.strip_prefix("\\frametitle") {
                unit.kind = Kind::Title;
                unit.title = Some(title(options(arg)?, start + line.len())?);
                group += 1;
            } else if let Some(arg) = line.strip_prefix("\\begin{") {
                let (env, tail) = arg.split_once('}')?;
                if matches!(env, "itemize" | "enumerate") && options(tail)?.is_empty() {
                    list = Some((env, usize::from(env == "enumerate")));
                    group += 1;
                    continue;
                }
                unit.kind = match env {
                    "block" | "exampleblock" | "alertblock" => {
                        unit.title = Some(title(options(tail)?, start + line.len())?);
                        Kind::Block
                    }
                    "textblock*" if !columns => Kind::Free(position(tail, start + line.len() - tail.len())?),
                    _ => return None,
                };
                // A converted block stays intact inside textblock*. Accept
                // one complete block with no siblings in the wrapper.
                let mut inner = env;
                if matches!(unit.kind, Kind::Free(_)) {
                    let (_, s, line, _) = *lines.get(i)?;
                    if let Some(begin) = line.strip_prefix("\\begin{") {
                        let (name, tail) = begin.split_once('}')?;
                        if !matches!(name, "block" | "exampleblock" | "alertblock") {
                            return None;
                        }
                        unit.title = Some(title(options(tail)?, s + line.len())?);
                        inner = name;
                        i += 1;
                    }
                }
                let close = format!("\\end{{{inner}}}");
                let first = lines.get(i)?.1;
                while lines.get(i)?.2 != close {
                    let (_, s, t, _) = lines[i];
                    if !balanced(t) {
                        return None;
                    }
                    unit.body = Some(Span::new(first, s + t.len()));
                    i += 1;
                }
                unit.body?;
                if inner != env {
                    i += 1;
                    if lines.get(i)?.2 != "\\end{textblock*}" {
                        return None;
                    }
                }
                unit.span.end = lines[i].3;
                i += 1;
            } else {
                if !balanced(line) {
                    return None;
                }
                let mut end = start + line.len();
                while let Some(&(next, s, t, h)) = lines.get(i) {
                    if !balanced(t) || source[unit.span.end..next].matches('\n').count() != 1 {
                        break;
                    }
                    end = s + t.len();
                    unit.span.end = h;
                    i += 1;
                }
                unit.body = Some(Span::new(start, end));
            }
            units.push(unit);
        }
        (frame.is_none() && units.iter().any(|u| u.visible().next().is_some())).then_some(Self(units))
    }

    pub fn reorder(&self, source: &str, a: usize, b: usize, swap: bool) -> Option<SourceEdit> {
        let from = self.0.get(a)?;
        if a == b || !from.compatible(self.0.get(b)?) {
            return None;
        }
        let spans: Vec<_> = self.0[a.min(b)..=a.max(b)]
            .iter()
            .filter(|u| from.compatible(u))
            .map(|u| u.span)
            .collect();
        let range = Span::new(spans.first()?.start, spans.last()?.end);
        let mut chunks = spans
            .iter()
            .map(|s| s.slice(source))
            .collect::<Option<Vec<_>>>()?;
        let last = chunks.len() - 1;
        if swap {
            chunks.swap(0, last)
        } else if a < b {
            chunks.rotate_left(1)
        } else {
            chunks.rotate_right(1)
        }
        let mut replacement = String::new();
        let mut cursor = range.start;
        for (slot, value) in spans.iter().zip(chunks) {
            replacement.push_str(source.get(cursor..slot.start)?);
            replacement.push_str(value);
            cursor = slot.end;
        }
        Some(SourceEdit { range, replacement })
    }
}

use crate::{
    SudaRe,
    projection::{self, Part, PartKind, TextStyle},
};
use gpui_kit::{Context, Pixels, Point, px};
use std::rc::Rc;

impl SudaRe {
    pub fn beamer(&self) -> Option<&Beamer> {
        self.beamer.as_ref()
    }

    /// Enable slide projection on the supplied manuscript range.
    pub fn with_beamer(mut self, config: Option<Beamer>) -> Self {
        self.beamer = config;
        self.invalidate_layout();
        self.refresh_deck();
        if let Some(first) = self
            .deck
            .as_ref()
            .and_then(|deck| deck.0.iter().flat_map(Unit::visible).next())
        {
            self.selection = crate::collapsed(crate::SourcePoint::new(first.start, crate::Affinity::After));
        }
        self
    }
    pub(crate) fn refresh_deck(&mut self) {
        self.drag = None;
        self.selected_unit = None;
        self.deck = self
            .beamer
            .as_ref()
            .and_then(|cfg| Deck::for_paper(self.source(), self.visible(), cfg))
            .map(Rc::new);
        if let Some(deck) = &self.deck {
            let mut masked = self.source().as_bytes().to_vec();
            let mut cursor = self.visible().start;
            for span in deck.0.iter().flat_map(Unit::visible) {
                mask(&mut masked[cursor..span.start]);
                cursor = span.end;
            }
            mask(&mut masked[cursor..self.visible().end]);
            self.slide_snapshot = Some(sudare_core::Snapshot::parse(String::from_utf8(masked).unwrap()));
        } else {
            self.slide_snapshot = None
        }
    }
    pub(crate) fn slide_parts(&self) -> Option<(Vec<Part>, (Rc<Deck>, Beamer))> {
        let snapshot = self.slide_snapshot.as_ref()?;
        let mut deck = self.deck.clone()?;
        let mut raw = projection::project(snapshot, true, self.options.math_preview, |span| {
            Some(span) == self.open_formula
        });
        if let Some(mark) = &self.composition {
            projection::splice(&mut raw, mark, self.selection.head.affinity);
            let delta = mark.visible_range.end as isize - mark.source_range.end as isize;
            for u in &mut Rc::make_mut(&mut deck).0 {
                for s in u.title.iter_mut().chain(u.body.iter_mut()) {
                    if s.start > mark.source_range.start {
                        s.start = s.start.saturating_add_signed(delta)
                    }
                    if s.end >= mark.source_range.end {
                        s.end = s.end.saturating_add_signed(delta)
                    }
                }
            }
        }
        let mut parts = Vec::new();
        for u in &deck.0 {
            for span in u.visible() {
                let start = raw.partition_point(|p| p.span.end <= span.start);
                for part in raw[start..].iter().take_while(|p| p.span.start < span.end) {
                    let s = Span::new(span.start.max(part.span.start), span.end.min(part.span.end));
                    let kind = match &part.kind {
                        PartKind::Math { spans, body, .. } if s == part.span => PartKind::Math {
                            spans: *spans,
                            body: body.clone(),
                            number: None,
                            align: None,
                        },
                        _ if Some(s) == self.open_formula => PartKind::Text(TextStyle::Source),
                        _ if u.title == Some(span) => {
                            PartKind::Text(TextStyle::Heading(sudare_core::HeadingLevel::Subsection))
                        }
                        _ => PartKind::Text(TextStyle::Prose),
                    };
                    parts.push(Part {
                        span: s,
                        text: s.slice(self.input_text())?.into(),
                        kind,
                        block: part.block,
                    });
                }
            }
        }
        Some((parts, (deck, self.beamer.clone()?)))
    }
    pub(crate) fn start_slide(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        if self.read_only || self.composition.is_some() {
            return false;
        }
        let Some(g) = &self.geometry else {
            return false;
        };
        let start = p - g.bounds.origin;
        let Some(index) = self
            .painted_layout()
            .and_then(|l| l.board())
            .and_then(|b| b.hit(start))
        else {
            self.selected_unit = None;
            return false;
        };
        self.selected_unit = Some(index);
        self.drag = Some(crate::layout::Drag {
            index,
            start,
            now: start,
        });
        cx.notify();
        true
    }
    pub(crate) fn finish_slide(&mut self, p: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(mut d) = self.drag.take() else {
            return false;
        };
        cx.notify();
        if let Some(g) = &self.geometry {
            d.now = p - g.bounds.origin;
            let diff = d.now - d.start;
            if diff.x.abs().max(diff.y.abs()) >= px(5.)
                && let Some(edit) = self
                    .painted_layout()
                    .and_then(|l| l.board())
                    .and_then(|b| b.edit(d, self.source()))
            {
                self.apply_slide(edit, cx);
            }
        }
        true
    }
    pub(crate) fn conversion(&self) -> Option<SourceEdit> {
        self.painted_layout()?
            .board()?
            .convert(self.selected_unit?, self.source())
    }
    pub(crate) fn apply_slide(&mut self, edit: SourceEdit, cx: &mut Context<Self>) {
        if self.composition.is_some() {
            return;
        }
        let mut next = self.source().to_owned();
        next.replace_range(edit.range.start..edit.range.end, &edit.replacement);
        let end = self.visible().end + edit.replacement.len() - (edit.range.end - edit.range.start);
        // Refuse a permutation that would accidentally join adjacent paragraphs.
        if let Some(cfg) = &self.beamer
            && let Some(parsed) = Deck::for_paper(&next, Span::new(self.visible().start, end), cfg)
            && self
                .deck
                .as_ref()
                .is_some_and(|old| old.0.len() == parsed.0.len())
        {
            self.structural = true;
            let _ = self.replace_range(edit.range, edit.replacement, cx);
            self.structural = false;
        }
    }
}

fn mask(bytes: &mut [u8]) {
    for b in bytes {
        if !matches!(*b, b'\r' | b'\n') {
            *b = b' '
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Option<Deck> {
        Deck::parse(s, Span::new(0, s.len()))
    }

    #[test]
    fn move_and_swap_preserve_trivia_overlays_and_unicode() {
        let src = "\\begin{frame}<2->{題}\r\n\\begin{enumerate}\r\n\\item<1-> 猫 % first\r\n% divider\r\n\\item 犬\r\n\\item 鳥\r\n\\end{enumerate}\r\n\\end{frame}";
        let deck = parse(src).unwrap();
        assert_eq!(deck.0[0].title.unwrap().slice(src), Some("題"));
        let moved = deck.reorder(src, 1, 3, false).unwrap();
        assert_eq!(
            moved.replacement,
            "\\item 犬\r\n% divider\r\n\\item 鳥\r\n\\item<1-> 猫 % first"
        );
        let swapped = deck.reorder(src, 1, 3, true).unwrap();
        assert_eq!(
            swapped.replacement,
            "\\item 鳥\r\n% divider\r\n\\item 犬\r\n\\item<1-> 猫 % first"
        );
        assert!(deck.reorder(src, 0, 1, false).is_none());
    }

    #[test]
    fn reject_unbalanced_and_dynamic_placement() {
        for body in [
            "\\begin{frame}",
            "{open",
            "\\item orphan",
            "$open",
            "\\begin{verbatim}\na\n\\end{verbatim}",
            "\\begin{textblock*}{3cm}(\\x,2cm)\nX\n\\end{textblock*}",
        ] {
            assert!(
                parse(&format!("\\begin{{frame}}\n{body}\n\\end{{frame}}")).is_none(),
                "{body}"
            );
        }
    }

    #[test]
    fn coordinates_exclude_width_body_and_comments() {
        let src =
            "\\begin{frame}\n\\begin{textblock*}{2cm}(1.5cm, 3mm) % AI\n例\n\\end{textblock*}\n\\end{frame}";
        let deck = parse(src).unwrap();
        let Kind::Free(p) = deck.0[1].kind else { panic!() };
        assert_eq!(p.coordinates.slice(src), Some("1.5cm, 3mm"));
        assert_eq!((p.x, p.y, p.width), (15., 3., 20.));
    }

    #[test]
    fn no_exchange_across_columns_or_frames() {
        let s = "\\begin{frame}\n\\begin{columns}\n\\column{.5\\textwidth}\nA\n\\column{.5\\textwidth}\nB\n\\end{columns}\n\\end{frame}\n% separator\n\\begin{frame}\nC\n\\end{frame}";
        let deck = parse(s).unwrap();
        assert!(deck.reorder(s, 1, 2, true).is_none());
        assert!(deck.reorder(s, 2, 4, false).is_none());
        let edit = deck.reorder(s, 0, 3, false).unwrap();
        assert!(
            edit.replacement
                .starts_with("\\begin{frame}\nC\n\\end{frame}\n% separator\n")
        );
    }
}
