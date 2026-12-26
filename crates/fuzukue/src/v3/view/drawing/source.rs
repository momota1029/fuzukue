//! Editable drawings are ordinary Yulang. Read only complete direct calls in
//! the supported subset. Never execute expressions or discard unknown code.
use super::{editing::Selection, geometry::*};
use std::fmt::{self, Write};
use std::ops::Range;
#[path = "graph/source.rs"]
mod plots;

impl fmt::Display for Pt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pt({}, {})", self.0, self.1)
    }
}

fn ink(color: u32) -> String {
    format!(
        "ink({}, {}, {})",
        color >> 16,
        (color >> 8) & 255,
        color & 255
    )
}

fn quote(label: &str) -> String {
    let mut value = String::new();
    for c in label.chars() {
        match c {
            '"' | '\\' | '%' | '$' | '{' | '}' | '\u{e000}' | '\u{e001}' => {
                let _ = write!(value, "\\u{{{:x}}}", c as u32);
            }
            _ => value.push(c),
        }
    }
    value
}

impl Object {
    fn command(&self) -> String {
        if let Some(graph) = self.graph.as_ref() {
            return graph.command(self);
        }
        let a = self.points[0];
        let color = ink(self.style.color);
        let width = self.style.width;
        if self.tool == Tool::Text {
            let text = quote(&self.text);
            return format!(r#"text_at(size={width}, ink={color}, {a}, "{text}")"#);
        }
        let b = self.points[1];
        let shape = match self.tool {
            Tool::Rect => format!("rect({a}, {b})"),
            Tool::Line => format!("line({a}, {b})"),
            Tool::Oval => {
                let (lo, hi) = self.corners();
                let (x, y) = ((hi.0 - lo.0) / 2, (hi.1 - lo.1) / 2);
                let center = lo + Pt(x, y);
                if x == y {
                    format!("circle({center}, {x})")
                } else {
                    format!("ellipse({center}, {x}, {y})")
                }
            }
            Tool::Curve if self.points.len() == 3 => {
                format!("quadratic({a}, {b}, {})", self.points[2])
            }
            Tool::Curve => format!("bezier({a}, {b}, {}, {})", self.points[2], self.points[3]),
            Tool::Arrow | Tool::Pen | Tool::Polygon | Tool::Through { .. } => {
                let arrow;
                let points = if self.tool == Tool::Arrow {
                    arrow = self.arrow();
                    &arrow[..]
                } else {
                    &self.points
                };
                let list = points
                    .iter()
                    .map(Pt::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                match self.tool {
                    Tool::Polygon => format!("polygon([{list}])"),
                    Tool::Through { closed, tension } => {
                        let mut args = String::new();
                        if closed {
                            args.push_str("closed=true, ");
                        }
                        if tension != 0 {
                            let _ =
                                write!(args, "tension={}.{:02}, ", tension / 100, tension % 100);
                        }
                        if !self.sharp.is_empty() {
                            let sharp = self
                                .sharp
                                .iter()
                                .map(usize::to_string)
                                .collect::<Vec<_>>()
                                .join(", ");
                            let _ = write!(args, "corners=[{sharp}], ");
                        }
                        format!("through({args}[{list}])")
                    }
                    _ => format!("polyline([{list}])"),
                }
            }
            Tool::Select | Tool::Text | Tool::Graph => unreachable!(),
        };
        if self.style.color == 0 && self.style.fill.is_none() && width == 60 {
            return format!("draw({shape})");
        }
        let fill = self
            .style
            .fill
            .map(|c| format!("fill=just {}, ", ink(c)))
            .unwrap_or_default();
        format!("paint(pen(width={width}, {fill}{color}), {shape})")
    }
}

impl Drawing {
    pub fn code(&self, nl: &str) -> String {
        let Pt(w, h) = self.size;
        let mut code = format!(r"\drawing({w}, {h}, {{");
        for object in &self.objects {
            code.push_str(nl);
            code.push_str("    ");
            code.push_str(&object.command().replace('\n', nl));
        }
        code.push_str(nl);
        code.push_str("})");
        code
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let scene = Self::read(raw).ok()?;
        (!scene.objects.is_empty()).then_some(scene)
    }

    // The draft may be empty while editing. Report the line at which the
    // recognizer stopped, without forwarding arbitrary code to the host.
    pub fn read(raw: &str) -> Result<Self, usize> {
        Self::mapped(raw).map(|(drawing, _)| drawing)
    }

    pub(super) fn mapped(raw: &str) -> Result<(Self, CodeMap), usize> {
        let mut reader = Reader(raw);
        reader.drawing().ok_or_else(|| {
            let at = raw.len() - reader.0.trim_start().len();
            raw[..at].bytes().filter(|&c| c == b'\n').count() + 1
        })
    }
}

/// Byte ranges come from the same grammar that validated the scene. A
/// label containing "pt(" must not be mistaken for a knot.
#[derive(Default)]
pub(super) struct CodeMap {
    calls: Vec<Call>,
}

struct Call {
    range: Range<usize>,
    knots: Vec<(usize, Range<usize>)>,
    plot: Vec<Range<usize>>,
}

impl CodeMap {
    pub fn command(&self, object: usize) -> Option<Range<usize>> {
        Some(self.calls.get(object)?.range.clone())
    }

    pub fn series(&self, object: usize, row: usize) -> Option<Range<usize>> {
        self.calls
            .get(object)?
            .plot
            .get(plots::SERIES_START..)?
            .get(row)
            .cloned()
    }

    pub fn selection_at(&self, range: Range<usize>) -> Option<Selection> {
        self.point_at(range.clone()).or_else(|| {
            self.calls
                .iter()
                .position(|c| c.range.start <= range.start && range.end <= c.range.end)
                .map(Selection::whole)
        })
    }

    pub fn range(&self, pick: &Selection) -> Option<Range<usize>> {
        let call = self.calls.get(pick.object?)?;
        let knot = pick.single()?;
        call.knots
            .iter()
            .find(|(k, _)| *k == knot)
            .map(|(_, r)| r.clone())
    }

    pub fn point_at(&self, range: Range<usize>) -> Option<Selection> {
        let (i, call) = self
            .calls
            .iter()
            .enumerate()
            .find(|(_, call)| call.range.contains(&range.start))?;
        let (k, _) = call
            .knots
            .iter()
            .find(|(_, r)| r.start <= range.start && range.end <= r.end)?;
        Some(Selection::knot(i, *k))
    }
}

/// A local code editor is a view into a validated drawing. Validate the
/// splice against the same grammar as the board, including its exact span.
/// Pasting a second command or changing an adjacent knot isn't a local edit.
pub(super) struct Fragment {
    pub pick: Selection,
    pub row: Option<usize>,
    pub range: Range<usize>,
    aliases: Vec<Range<usize>>,
    source: String,
    count: usize,
    vertices: usize,
}

impl Fragment {
    pub fn new(source: String, scene: &Drawing, map: &CodeMap, pick: &Selection) -> Option<Self> {
        let index = pick.object?;
        let call = map.calls.get(index)?;
        let (pick, range, aliases) = if let Some(k) = pick.single() {
            let mut spans = call
                .knots
                .iter()
                .filter(|(i, _)| *i == k)
                .map(|(_, r)| r.clone());
            (pick.clone(), spans.next()?, spans.collect())
        } else {
            (Selection::whole(index), map.command(index)?, vec![])
        };
        Some(Self {
            pick,
            row: None,
            range,
            aliases,
            source,
            count: scene.objects.len(),
            vertices: scene.objects[index].points.len(),
        })
    }

    pub fn series(
        source: String,
        scene: &Drawing,
        map: &CodeMap,
        index: usize,
        row: usize,
    ) -> Option<Self> {
        let mut part = Self::new(source, scene, map, &Selection::whole(index))?;
        part.range = map.series(index, row)?;
        part.row = Some(row);
        Some(part)
    }

    pub fn text(&self) -> &str {
        &self.source[self.range.clone()]
    }

    pub fn local(&self, range: Range<usize>, len: usize) -> Option<Range<usize>> {
        let start = self.range.start;
        (range.start >= start && range.end <= start + len)
            .then(|| range.start - start..range.end - start)
    }

    pub fn splice(&self, raw: &str) -> Result<(String, Drawing, CodeMap), usize> {
        let mut full = self.source.clone();
        let start = self.range.start;
        let visible = raw.trim();
        if visible.is_empty() {
            return Err(1);
        }
        // A closing vertex or adjacent duplicate denotes the same point.
        // Reject pasted lists before repeating a fragment for any aliases.
        if !self.aliases.is_empty() {
            let mut reader = Reader(visible);
            let new = reader.pt().ok_or(1usize)?;
            if !reader.0.is_empty() {
                return Err(1);
            }
            let old = Reader(self.text()).pt().ok_or(1usize)?;
            for span in self.aliases.iter().rev() {
                for (part, from, to) in coordinates(&self.source, span.clone(), old, new)
                    .into_iter()
                    .rev()
                {
                    if from != to {
                        full.replace_range(part, &to.to_string());
                    }
                }
            }
        }
        full.replace_range(self.range.clone(), raw);
        let lines_before = full[..start].matches('\n').count();
        let (scene, map) = Drawing::mapped(&full).map_err(|n| {
            n.saturating_sub(lines_before)
                .clamp(1, raw.lines().count().max(1))
        })?;
        let index = self.pick.object.unwrap();
        let from = start + raw.len() - raw.trim_start().len();
        let expected = from..from + visible.len();
        if scene.objects.len() != self.count {
            return Err(1);
        }
        let accepted = if let Some(row) = self.row {
            map.series(index, row) == Some(expected)
        } else if self.pick.single().is_some() {
            scene.objects[index].points.len() == self.vertices
                && map.range(&self.pick) == Some(expected)
        } else {
            map.command(index) == Some(expected)
        };
        accepted.then_some((full, scene, map)).ok_or(1)
    }
}

fn coordinates(raw: &str, r: Range<usize>, old: Pt, new: Pt) -> [(Range<usize>, i32, i32); 2] {
    // The parser admitted exactly two unsigned integers.
    let number = |start| {
        let rest = &raw[start..r.end];
        let lo = start + rest.find(|c: char| c.is_ascii_digit()).unwrap();
        let hi = lo
            + raw[lo..r.end]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
        lo..hi
    };
    let x = number(r.start);
    let y = number(x.end);
    [(x, old.0, new.0), (y, old.1, new.1)]
}

impl Drawing {
    /// Keep the surrounding command, literal spacing and other calls intact
    /// when editing coordinates in an existing drawing. The caller provides
    /// the enclosing indentation for a structural rewrite.
    pub fn rewrite(&self, raw: &str, nl: &str) -> String {
        let Ok((original, map)) = Self::mapped(raw) else {
            return self.code(nl);
        };
        if original.size != self.size || original.objects.len() != self.objects.len() {
            return self.code(nl);
        }
        let mut out = String::with_capacity(raw.len());
        let mut at = 0;
        for ((a, b), call) in original.objects.iter().zip(&self.objects).zip(map.calls) {
            if a == b {
                continue;
            }
            if let (Some(from), Some(to)) = (&a.graph, &b.graph) {
                for (range, new) in plots::edits(raw, &call.plot, &from.parts(a), &to.parts(b)) {
                    out.push_str(&raw[at..range.start]);
                    out.push_str(&new);
                    at = range.end;
                }
                continue;
            }
            if a.tool.through()
                && a.tool == b.tool
                && a.style == b.style
                && a.sharp == b.sharp
                && a.points.len() == b.points.len()
            {
                for (k, r) in call.knots {
                    let (old, new) = (a.points[k], b.points[k]);
                    if old == new {
                        continue;
                    }
                    for (span, from, to) in coordinates(raw, r, old, new) {
                        if from != to {
                            out.push_str(&raw[at..span.start]);
                            let _ = write!(out, "{to}");
                            at = span.end;
                        }
                    }
                }
            } else {
                out.push_str(&raw[at..call.range.start]);
                out.push_str(&b.command().replace('\n', nl));
                at = call.range.end;
            }
        }
        out.push_str(&raw[at..]);
        out
    }
}

struct Reader<'a>(&'a str);
impl Reader<'_> {
    fn drawing(&mut self) -> Option<(Drawing, CodeMap)> {
        let len = self.0.len();
        let mut map = CodeMap::default();
        self.take(r"\drawing(")?;
        let w = self.number(2000..=100_000)?;
        self.take(",")?;
        let size = Pt(w, self.number(1000..=100_000)?);
        self.take(",")?;
        self.take("{")?;
        let mut objects = vec![];
        while self.take("}").is_none() {
            if objects.len() == LIMIT {
                return None;
            }
            let start = len - self.0.trim_start().len();
            let mut knots = Vec::new();
            let mut plot = Vec::new();
            let object = if self.take("scope(").is_some() {
                self.plot(len, &mut plot)?
            } else {
                self.object(len, &mut knots)?
            };
            map.calls.push(Call {
                range: start..len - self.0.len(),
                knots,
                plot,
            });
            if !object.valid(size) {
                return None;
            }
            objects.push(object);
        }
        self.take(")")?;
        self.0
            .trim()
            .is_empty()
            .then_some((Drawing { size, objects }, map))
    }

    fn take(&mut self, expected: &str) -> Option<()> {
        self.0 = self.0.trim_start().strip_prefix(expected)?;
        Some(())
    }

    fn number(&mut self, allowed: std::ops::RangeInclusive<i32>) -> Option<i32> {
        let raw = self.0.trim_start();
        let end = raw.find(|c: char| !c.is_ascii_digit()).unwrap_or(raw.len());
        let n = raw[..end].parse().ok()?;
        self.0 = &raw[end..];
        allowed.contains(&n).then_some(n)
    }

    fn pt(&mut self) -> Option<Pt> {
        self.take("pt(")?;
        let x = self.number(0..=100_000)?;
        self.take(",")?;
        let y = self.number(0..=100_000)?;
        self.take(")")?;
        Some(Pt(x, y))
    }

    // Keep only literals the board can represent exactly. Other expressions
    // and higher precision stay in the source editor.
    fn through_options(&mut self, sharp: &mut Vec<usize>) -> Option<Tool> {
        let (mut closed, mut tension) = (None, None);
        let mut corners = false;
        loop {
            if closed.is_none() && self.take("closed").is_some() {
                self.take("=")?;
                closed = Some(if self.take("true").is_some() {
                    true
                } else {
                    self.take("false")?;
                    false
                });
            } else if tension.is_none() && self.take("tension").is_some() {
                self.take("=")?;
                let whole = self.number(0..=1)?;
                let mut value = whole * 100;
                if let Some(rest) = self.0.strip_prefix('.') {
                    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                    if !(1..=2).contains(&digits) {
                        return None;
                    }
                    value += rest[..digits].parse::<i32>().ok()? * if digits == 1 { 10 } else { 1 };
                    self.0 = &rest[digits..];
                }
                if value > 100 {
                    return None;
                }
                tension = Some(value as u8);
            } else if !corners && self.take("corners").is_some() {
                corners = true;
                self.take("=")?;
                self.take("[")?;
                if self.take("]").is_none() {
                    loop {
                        if sharp.len() >= MAX_VERTICES {
                            return None;
                        }
                        sharp.push(self.number(0..=MAX_VERTICES as i32 - 1)? as usize);
                        if self.take(",").is_none() {
                            break;
                        }
                    }
                    self.take("]")?;
                    sharp.sort_unstable();
                    sharp.dedup();
                }
            } else {
                break;
            }
            self.take(",")?;
        }
        Some(Tool::Through {
            closed: closed.unwrap_or_default(),
            tension: tension.unwrap_or_default(),
        })
    }

    fn ink(&mut self) -> Option<u32> {
        self.take("ink(")?;
        let r = self.number(0..=255)? as u32;
        self.take(",")?;
        let g = self.number(0..=255)? as u32;
        self.take(",")?;
        let b = self.number(0..=255)? as u32;
        self.take(")")?;
        Some(r << 16 | g << 8 | b)
    }

    fn label(&mut self) -> Option<String> {
        self.take("\"")?;
        let mut text = String::new();
        loop {
            let c = self.0.chars().next()?;
            self.0 = &self.0[c.len_utf8()..];
            match c {
                '"' => return Some(text),
                '\\' => {
                    let hex = self.0.strip_prefix("u{")?;
                    let (code, tail) = hex.split_once('}')?;
                    if code.len() > 6 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return None;
                    }
                    text.push(char::from_u32(u32::from_str_radix(code, 16).ok()?)?);
                    self.0 = tail;
                }
                '%' | '$' => return None,
                _ => text.push(c),
            }
            if text.len() > 1024 {
                return None;
            }
        }
    }

    fn object(&mut self, len: usize, knots: &mut Vec<(usize, Range<usize>)>) -> Option<Object> {
        if self.take("text_at(").is_some() {
            // Defaults match std::mark::drawing::text_at. Unknown options
            // (including non-centred alignment) belong to the full editor.
            let width = if self.take("size").is_some() {
                self.take("=")?;
                let size = self.number(100..=5000)?;
                self.take(",")?;
                size
            } else {
                LABEL_SIZE
            };
            let color = if self.take("ink").is_some() {
                self.take("=")?;
                let ink = self.ink()?;
                self.take(",")?;
                ink
            } else {
                0
            };
            let at = self.pt()?;
            self.take(",")?;
            let text = self.label()?;
            self.take(")")?;
            return Some(Object {
                tool: Tool::Text,
                graph: None,
                points: vec![at],
                sharp: vec![],
                style: Style {
                    color,
                    width,
                    fill: None,
                },
                text,
            });
        }
        let style = if self.take("draw(").is_some() {
            Style {
                color: 0,
                width: 60,
                fill: None,
            }
        } else {
            self.take("paint(")?;
            self.take("pen(")?;
            let width = if self.take("width").is_some() {
                self.take("=")?;
                let width = self.number(1..=1000)?;
                self.take(",")?;
                width
            } else {
                60
            };
            let fill = if self.take("fill").is_some() {
                self.take("=")?;
                self.take("just ")?;
                let c = self.ink()?;
                self.take(",")?;
                Some(c)
            } else {
                None
            };
            let color = self.ink()?;
            self.take(")")?;
            self.take(",")?;
            Style { color, width, fill }
        };
        let mut object = Object::new(Tool::Pen, Pt(0, 0), style, String::new());
        let polygon = self.take("polygon(").is_some();
        let through = !polygon && self.take("through(").is_some();
        if polygon || through || self.take("polyline(").is_some() {
            if through {
                object.tool = self.through_options(&mut object.sharp)?;
            }
            self.take("[")?;
            object.points.clear();
            loop {
                if knots.len().max(object.points.len()) >= MAX_VERTICES {
                    return None;
                }
                let start = len - self.0.trim_start().len();
                let p = self.pt()?;
                if !through || object.points.last() != Some(&p) {
                    object.points.push(p);
                }
                if through {
                    knots.push((object.points.len() - 1, start..len - self.0.len()));
                }
                if self.take(",").is_none() {
                    break;
                }
            }
            self.take("]")?;
            if through {
                if object.closed()
                    && object.points.len() > 1
                    && object.points.first() == object.points.last()
                {
                    object.points.pop();
                    // Repeated closing vertices denote the same point as the start.
                    for (k, _) in knots
                        .iter_mut()
                        .rev()
                        .take_while(|(k, _)| *k == object.points.len())
                    {
                        *k = 0;
                    }
                }
            } else if polygon {
                object.tool = Tool::Polygon;
            } else if object.points.len() == 5 && object.points == object.arrow() {
                object.tool = Tool::Arrow;
                object.points.truncate(2);
            }
        } else if self.0.trim_start().starts_with(['q', 'b']) {
            let quadratic = self.take("quadratic(").is_some();
            if !quadratic {
                self.take("bezier(")?;
            }
            object.tool = Tool::Curve;
            object.points = vec![self.pt()?];
            for _ in 0..if quadratic { 2 } else { 3 } {
                self.take(",")?;
                object.points.push(self.pt()?);
            }
        } else if self.0.trim_start().starts_with(['r', 'l']) {
            object.tool = if self.take("rect(").is_some() {
                Tool::Rect
            } else {
                self.take("line(")?;
                Tool::Line
            };
            let a = self.pt()?;
            self.take(",")?;
            object.points = vec![a, self.pt()?];
        } else {
            let circle = self.take("circle(").is_some();
            if !circle {
                self.take("ellipse(")?;
            }
            let center = self.pt()?;
            self.take(",")?;
            let x = self.number(1..=50_000)?;
            let y = if circle {
                x
            } else {
                self.take(",")?;
                self.number(1..=50_000)?
            };
            object.tool = Tool::Oval;
            object.points = vec![center - Pt(x, y), center + Pt(x, y)];
        }
        self.take(")")?;
        self.take(")")?;
        if !object.closed() && style.fill.is_some() {
            return None;
        }
        object.style = style;
        Some(object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_slide_presets_and_new_direct_calls_reopen_without_hidden_data() {
        for shape in [
            "rect(pt(100, 100), pt(7500, 4100))",
            "circle(pt(3800, 2100), 2000)",
            "line(pt(100, 2100), pt(7500, 2100))",
        ] {
            let raw = format!(r"\drawing(7600, 4200, {{ draw({shape}) }})");
            let doc = Drawing::parse(&raw).unwrap();
            let code = doc.code("\r\n");
            assert!(code.contains(&format!("draw({shape})")));
            assert_eq!(Drawing::parse(&code).unwrap(), doc);
        }
    }

    #[test]
    fn handwritten_labels_and_pens_use_the_library_defaults() {
        let source = r#"\drawing(9000, 5000, {
    text_at(pt(2000, 2000), "左")
    text_at(ink=ink(32, 49, 56),pt(7000, 2000), "右")
    paint(pen(ink(2, 3, 4)), line(pt(3000, 2000),pt(6000, 2000)))
})"#;
        let doc = Drawing::parse(source).unwrap();
        assert_eq!(doc.objects[0].style.width, 1000);
        assert_eq!(doc.objects[0].style.color, 0);
        assert_eq!(doc.objects[1].style.color, 0x203138);
        assert_eq!(doc.objects[2].style.width, 60);
        assert_eq!(Drawing::parse(&doc.code("\n")).unwrap(), doc);
    }

    #[test]
    fn every_spline_example_reopens_in_the_graphical_editor() {
        let source = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/tex-layout/through-example.yu"
        ));
        let mut count = 0;
        for body in source.split("\n\n").filter(|s| s.starts_with(r"\drawing(")) {
            let drawing = Drawing::parse(body).unwrap_or_else(|| panic!("{body}"));
            assert_eq!(Drawing::parse(&drawing.code("\n")), Some(drawing));
            count += 1;
        }
        assert_eq!(count, 4);
    }

    #[test]
    fn through_options_are_lossless_and_unknown_expressions_stay_in_source() {
        let raw = r"\drawing(9000, 5000, {
    draw(through(tension=0.5, closed=true, [pt(2000,2500),pt(4000,1000),pt(6000,2500),pt(2000,2500)]))
    draw(through(closed=false, tension=0.08, [pt(2000,3000),pt(2000,3000),pt(6000,3000)]))
})";
        let drawing = Drawing::parse(raw).unwrap();
        assert_eq!(drawing.objects[0].points.len(), 3);
        assert_eq!(drawing.objects[1].points.len(), 2);
        let code = drawing.code("\n");
        assert!(code.contains("through(closed=true, tension=0.50, ["));
        assert!(code.contains("through(tension=0.08, ["));
        assert_eq!(Drawing::parse(&code), Some(drawing));
        for value in [
            "1.01",
            "-0.1",
            "0.001",
            "k",
            "0.8, tension=0.7",
            "0.7, smooth=true",
        ] {
            assert!(Drawing::parse(&raw.replace("0.5,", &format!("{value},"))).is_none());
        }
        assert!(Drawing::parse(&raw.replace("closed=false", "closed=true")).is_none());
    }

    #[test]
    fn corners_are_indexed_after_duplicate_removal_and_round_trip() {
        let raw = r"\drawing(9000, 6500,{
    draw(through(corners=[2, 1, 1], closed=true, tension=0.35,
         [pt(1200,3400), pt(1200,3400), pt(2300,1200), pt(5700,3500), pt(3800,5100), pt(1200,3400)]))
})";
        let mut scene = Drawing::parse(raw).unwrap();
        assert_eq!(scene.objects[0].sharp, [1, 2]);
        assert_eq!(scene.objects[0].points.len(), 4);
        assert_eq!(Drawing::parse(&scene.code("\n")), Some(scene.clone()));
        scene.objects[0].toggle_corners(&[1]);
        assert!(scene.rewrite(raw, "\n").contains("corners=[2]"));
        for invalid in ["[4]", "[1, -1]", "[1.2]", "xs", "[], corners=[1]"] {
            assert!(Drawing::parse(&raw.replace("[2, 1, 1]", invalid)).is_none());
        }
    }

    #[test]
    fn mapping_collapsed_knots_and_rewriting_only_changed_literals() {
        let raw = r#"\drawing(18000, 9000,{
  text_at(pt(9000, 1550), "図 pt(3750,2500)")
  draw( through( tension = 0.5, closed = true, [
      pt( 3750 , 4500 ), pt(3750,4500),
      pt(6200,3200),pt( 8100, 5100 ),pt(3750,4500)
  ] ))
  draw(line(pt(2000,6500), pt(12000,6500)))
})"#
        .replace('\n', "\r\n");
        let (mut scene, map) = Drawing::mapped(&raw).unwrap();
        let pick = Selection::knot(1, 0);
        let a = map.range(&pick).unwrap();
        assert_eq!(&raw[a.clone()], "pt( 3750 , 4500 )");
        assert_eq!(map.point_at(a), Some(pick.clone()));
        let label = raw.find("3750").unwrap();
        assert_eq!(map.point_at(label..label), None);
        let end = raw.rfind("4500").unwrap();
        assert_eq!(map.point_at(end..end + 3), Some(pick));
        let last = map.range(&Selection::knot(1, 2)).unwrap();
        assert_eq!(&raw[last], "pt( 8100, 5100 )");
        scene.objects[1].points[0].1 = 4400;
        scene.objects[1].points[2].0 = 7800;
        let changed = scene.rewrite(&raw, "\r\n");
        assert_eq!(changed, raw.replace("4500", "4400").replace("8100", "7800"));
        assert_eq!(Drawing::parse(&changed), Some(scene.clone()));
        scene.objects[1].points.push(Pt(5000, 5900));
        let added = scene.rewrite(&changed, "\r\n");
        assert!(added.contains("pt(9000, 1550), \"図 pt(3750,2500)\""));
        assert!(added.contains("draw(line(pt(2000,6500), pt(12000,6500)))"));
        assert_eq!(Drawing::parse(&added), Some(scene));
    }

    #[test]
    fn local_code_edits_keep_neighbours_and_repeated_knots_in_sync() {
        let raw = r#"\drawing(10000,5000, {
    text_at(size=500, ink=ink(0,0,0), pt(5000,500), "あ pt(1,2)")
    draw( through(closed=true, tension=1.0, [pt( 900, 800 ),pt(900,800),pt(2000,4500),pt(6500,3500),pt(900 , 800)]) )
    draw(line(pt(200,1500), pt(1200,1500)))
})"#.replace('\n', "\r\n");
        let (scene, map) = Drawing::mapped(&raw).unwrap();
        let knot = Selection::knot(1, 0);
        let point = Fragment::new(raw.clone(), &scene, &map, &knot).unwrap();
        assert_eq!(point.text(), "pt( 900, 800 )");
        assert_eq!(point.splice(point.text()).unwrap().0, raw);
        assert_eq!(
            point.local(point.range.clone(), point.text().len()),
            Some(0..point.text().len())
        );
        assert_eq!(
            point.local(map.command(0).unwrap(), point.text().len()),
            None
        );
        for invalid in [
            "",
            "pt(900,",
            "pt(2000,4500)",
            "pt(900,800),pt(500,600)",
            "pt(12000,1)",
        ] {
            assert!(point.splice(invalid).is_err(), "{invalid}");
        }
        let (edited, _, positions) = point.splice("pt(1250, 320)").unwrap();
        assert_eq!(
            edited,
            raw.replace("pt( 900, 800 )", "pt(1250, 320)")
                .replace("900", "1250")
                .replace("800", "320")
        );
        assert_eq!(
            positions.selection_at(positions.range(&knot).unwrap()),
            Some(knot)
        );
        let whole = Fragment::new(raw.clone(), &scene, &map, &Selection::whole(1)).unwrap();
        assert!(whole
            .splice("draw(circle(pt(500,500),200)) draw(circle(pt(800,800),200))")
            .is_err());
        assert_eq!(
            whole.splice("draw(\n circle(pt(500,?),200))").err(),
            Some(2)
        );
        let new = " draw(circle(pt(500,500),200)) ";
        let (result, _, positions) = whole.splice(new).unwrap();
        assert_eq!(result, raw.replace(whole.text(), new));
        assert_eq!(
            positions.selection_at(positions.command(1).unwrap()),
            Some(Selection::whole(1))
        );
    }

    #[test]
    fn incomplete_code_reports_the_line_and_can_be_repaired_without_a_new_drawing() {
        let code = r"\drawing(7600, 4200, {
    paint( pen(width = 60, fill = just ink(30, 40, 50), ink(0,0,0)), circle(pt(800,900),500))
    draw(line(pt(500,500), pt(6500,4000)))
})";
        let drawing = Drawing::read(code).unwrap();
        assert_eq!(drawing.objects.len(), 2);
        assert_eq!(Drawing::read(&code[..code.len() - 1]), Err(4));
        assert_eq!(Drawing::read(&code.replace("pt(6500", "pt(?")), Err(3));
        assert_eq!(Drawing::read(&format!("{code}\nmore()")), Err(5));
        assert_eq!(Drawing::parse(&drawing.code("\n")).unwrap(), drawing);
        assert!(Drawing::read(r"\drawing(7600,4200,{})")
            .unwrap()
            .objects
            .is_empty());
        assert!(Drawing::parse(r"\drawing(7600,4200,{})").is_none());
    }

    #[test]
    fn never_discard_programs_or_unrecognized_trailing_source() {
        for body in [
            "my p = pt(400,400)\n    draw(circle(p,50))",
            "draw(line(pt(80,80),pt(800,800))) // keep",
            "draw(circle(pt(1,1), 2000))",
            "draw(polyline([pt(500,500)]))",
            "draw(rect(pt(8800000000,30), pt(400, 440)))",
            "draw(line(pt(500,500),pt(500,500)))",
        ] {
            assert!(Drawing::parse(&format!(r"\drawing(10000,5000,{{ {body} }})")).is_none());
        }
    }
}
