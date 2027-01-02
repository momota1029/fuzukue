//! Compact source for fixed panels. Expand only literal calls, only in memory.
//! All offsets are UTF-8 byte offsets in the author's file.
use std::{collections::BTreeMap, ops::Range};
pub type Span = Range<usize>;
pub type Pt = (i32, i32);
pub type Rect = [i32; 4];

#[derive(Clone, Debug, Default)]
pub struct Args {
    pub items: BTreeMap<String, Span>,
    pub end: usize,
}
impl Args {
    pub fn parse(s: &str, at: usize) -> Option<Self> {
        let end = close(s, at)?;
        let mut a = Self {
            end,
            ..Default::default()
        };
        for (i, r) in split(s, at + 1..end, b',')?.into_iter().enumerate() {
            let (key, value) = if let Some((k, _)) = s[r.clone()].split_once('=') {
                (k.trim().to_string(), trim(s, r.start + k.len() + 1..r.end))
            } else {
                (i.to_string(), r)
            };
            if a.items.insert(key, value).is_some() {
                return None;
            }
        }
        Some(a)
    }
    pub fn val<'a>(&self, s: &'a str, k: &str) -> Option<&'a str> {
        let v = s.get(self.items.get(k)?.clone())?;
        Some(
            v.strip_prefix('"')
                .and_then(|x| x.strip_suffix('"'))
                .unwrap_or(v),
        )
    }
    pub fn num(&self, s: &str, k: &str) -> Option<i32> {
        self.val(s, k)?
            .parse::<i32>()
            .ok()
            .filter(|x| (0..=32768).contains(x))
    }
    pub fn edit(&self, k: &str, v: String) -> (Span, String) {
        if let Some(r) = self.items.get(k) {
            (r.clone(), v)
        } else {
            (self.end..self.end, format!(", {k}={v}"))
        }
    }
}
fn trim(s: &str, r: Span) -> Span {
    let a = &s[r.clone()];
    let start = r.end - a.trim_start().len();
    start..start + a.trim().len()
}
pub fn close(s: &str, start: usize) -> Option<usize> {
    let (a, b) = match s.as_bytes().get(start)? {
        b'(' => (b'(', b')'),
        b'[' => (b'[', b']'),
        b'{' => (b'{', b'}'),
        _ => return None,
    };
    let mut n = 0;
    let mut quote = false;
    for (j, c) in s.as_bytes()[start..].iter().copied().enumerate() {
        if a == b'(' && c == b'"' {
            quote = !quote
        }
        if quote {
            continue;
        }
        if c == a {
            n += 1
        } else if c == b {
            n -= 1;
            if n == 0 {
                return Some(start + j);
            }
        }
    }
    None
}
fn split(s: &str, r: Span, delim: u8) -> Option<Vec<Span>> {
    let mut v = vec![];
    let mut start = r.start;
    let mut at = start;
    let mut quoted = false;
    while at < r.end {
        let c = s.as_bytes()[at];
        if c == b'"' && delim == b',' {
            quoted = !quoted
        } else if !quoted {
            if matches!(c, b'[' | b'{' | b'(') {
                at = close(s, at)?;
                if at >= r.end {
                    return None;
                }
            } else if c == delim {
                v.push(trim(s, start..at));
                start = at + 1
            }
        }
        at += 1
    }
    v.push(trim(s, start..r.end));
    Some(v)
}
pub fn color(t: &str) -> Option<u32> {
    Some(match t {
        "teal" => 0x006666,
        "navy" => 0x173755,
        "white" => 0xffffff,
        "black" => 0,
        "gray" => 0x595959,
        "paper" => 0xf2f2f2,
        "mint" => 0xeaf4f3,
        "up" => 0xc00000,
        "down" => 0x0070c0,
        _ => {
            let hex = t.trim_start_matches('#');
            if hex.len() != 6 {
                return None;
            }
            u32::from_str_radix(hex, 16).ok()?
        }
    })
}
#[derive(Clone, Debug, Default)]
pub struct Paint {
    pub fill: Option<u32>,
    pub stroke: Option<u32>,
    pub line: i32,
    pub dash: bool,
    pub ink: Option<u32>,
    pub size: i32,
    pub bold: bool,
    pub above: bool,
}
impl Paint {
    fn apply(&mut self, s: &str, a: &Args) {
        for (k, v) in [
            ("fill", &mut self.fill),
            ("stroke", &mut self.stroke),
            ("color", &mut self.ink),
        ] {
            if let Some(t) = a.val(s, k) {
                *v = color(t)
            }
        }
        if let Some(n) = a.num(s, "line") {
            self.line = n.min(12)
        }
        if let Some(n) = a.num(s, "size") {
            self.size = n.clamp(6, 96)
        }
        if let Some(t) = a.val(s, "dash") {
            self.dash = t == "true"
        }
        if let Some(t) = a.val(s, "bold") {
            self.bold = t == "true"
        }
        if let Some(t) = a.val(s, "above") {
            self.above = t == "line"
        }
    }
}
#[derive(Clone, Debug)]
pub struct Cell {
    pub text: Span,
    pub paint: Paint,
    pub span: usize,
}
#[derive(Clone, Debug)]
pub struct Row {
    pub range: Span,
    pub cells: Vec<Cell>,
}
#[derive(Clone, Debug)]
pub struct Rule {
    pub range: Span,
    pub args: Args,
    pub scope: String,
    pub rect: [usize; 4],
}
#[derive(Clone, Debug)]
pub struct Table {
    pub args: Args,
    pub cols: Span,
    pub align: Vec<String>,
    pub widths: Vec<i32>,
    pub heights: Vec<i32>,
    pub rows: Vec<Row>,
    pub rules: Vec<Rule>,
    pub insert: usize,
}
pub fn scaled(values: &[i32], total: i32) -> Vec<i32> {
    let sum = values.iter().sum::<i32>().max(1) as i64;
    let mut p = 0i64;
    let mut prev = 0;
    values
        .iter()
        .map(|&v| {
            p += v as i64;
            let to = ((p * total as i64 + sum / 2) / sum) as i32;
            let w = to - prev;
            prev = to;
            w
        })
        .collect()
}
impl Table {
    pub fn cell(&self, x: i32, y: i32) -> (usize, usize) {
        let index = |list: &[i32], v| {
            let mut r = 0;
            list.iter()
                .position(|n| {
                    r += n;
                    v < r
                })
                .unwrap_or(list.len() - 1)
        };
        let row = index(&self.heights, y);
        let mut col = index(&self.widths, x);
        while col > 0 && self.rows[row].cells[col].span == 0 {
            col -= 1
        }
        (row, col)
    }
    pub fn bounds(&self, r: usize, c: usize) -> Rect {
        let span = self.rows[r].cells[c].span.max(1);
        [
            self.widths[..c].iter().sum(),
            self.heights[..r].iter().sum(),
            self.widths[c..c + span].iter().sum(),
            self.heights[r],
        ]
    }
    fn parse(s: &str, body: Span, rect: &mut Rect) -> Option<Self> {
        let src = &s[body.clone()];
        let start = body.end - src.trim_start().len();
        let a = Args::parse(s, start + 6)?;
        let l = a.end + 1;
        let z = close(s, l)?;
        if !s[l..].starts_with('[') {
            return None;
        }
        let cols = l + 1..z;
        let align: Vec<_> = s[cols.clone()]
            .split(',')
            .map(|x| x.trim().to_string())
            .collect();
        let n = align.len();
        if n > 32 || align.iter().any(|x| !matches!(&**x, "l" | "c" | "r")) {
            return None;
        }
        let first = z + 1;
        if !s[first..].starts_with('{') || close(s, first)? + 1 != trim(s, body.clone()).end {
            return None;
        }
        let mut rows = vec![];
        let mut rules = vec![];
        let mut at = first + 1;
        let deg = a.val(s, "style") == Some("deg");
        for line in s[first + 1..trim(s, body).end - 1].split_inclusive('\n') {
            let range = trim(s, at..at + line.len());
            at += line.len();
            let l = &s[range.clone()];
            if l.is_empty() || l.starts_with("//") {
                continue;
            }
            let len = l.find(['(', '['])?;
            let name = &l[..len];
            let p = range.start + len;
            let opts = if s[p..].starts_with('(') {
                Args::parse(s, p)?
            } else {
                Args {
                    end: p - 1,
                    ..Default::default()
                }
            };
            if name == "\\row" {
                let open = opts.end + 1;
                if !s[open..].starts_with('[') || close(s, open)? + 1 != range.end {
                    return None;
                }
                let texts = split(s, open + 1..range.end - 1, b'&')?;
                if texts.len() != n || rows.len() >= 128 {
                    return None;
                }
                let r = rows.len();
                let cells = texts
                    .into_iter()
                    .enumerate()
                    .map(|(c, text)| {
                        let mut paint = Paint {
                            size: 16,
                            line: 1,
                            stroke: Some(0xcdd9df),
                            ..Default::default()
                        };
                        if deg {
                            if r == 0 {
                                paint.size = 18;
                                paint.bold = true;
                                if c >= 2 {
                                    paint.fill = Some(if c < 5 { 0x006666 } else { 0x173755 });
                                    paint.ink = Some(0xffffff)
                                }
                            } else if r == 1 {
                                paint.fill = Some(0xf2f2f2);
                                paint.size = 14;
                                paint.bold = true
                            } else if c == 0 {
                                paint.size = 18;
                                paint.bold = true;
                                paint.ink = Some(if r < 5 { 0x006666 } else { 0x173755 })
                            } else if c == 2 || c == 5 {
                                paint.fill = Some(0xeaf4f3);
                                match &s[text.clone()] {
                                    "低下" | "↓" => paint.ink = Some(0x0070c0),
                                    "上昇" | "↑" => paint.ink = Some(0xc00000),
                                    _ => {}
                                }
                            } else if &s[text.clone()] == "—" {
                                paint.fill = Some(0xf7f7f7);
                                paint.ink = Some(0x595959)
                            }
                        }
                        paint.apply(s, &a);
                        paint.apply(s, &opts);
                        Cell {
                            text,
                            paint,
                            span: 1,
                        }
                    })
                    .collect();
                rows.push(Row { range, cells });
            } else {
                let idx = |k: &str| opts.num(s, k)?.checked_sub(1).map(|v| v as usize);
                let rect = match name {
                    "\\row_style" => [idx("0")?, 0, idx("0")?, n - 1],
                    "\\column_style" => [0, idx("0")?, usize::MAX, idx("0")?],
                    "\\cell_style" => [idx("0")?, idx("1")?, idx("0")?, idx("1")?],
                    "\\range_style" | "\\merge" => [idx("0")?, idx("1")?, idx("2")?, idx("3")?],
                    _ => return None,
                };
                if rules.len() > 1024 || opts.end + 1 != range.end {
                    return None;
                }
                rules.push(Rule {
                    range,
                    args: opts,
                    scope: name.to_string(),
                    rect,
                });
            }
        }
        let m = rows.len();
        if m == 0 || m * n > 1024 {
            return None;
        }
        for rule in &mut rules {
            let [r, c, mut y, x] = rule.rect;
            if y == usize::MAX {
                y = m - 1;
                rule.rect[2] = y
            }
            if y >= m || x >= n || c > x || r > y {
                return None;
            }
            if rule.scope == "\\merge" {
                if r != y
                    || rows[r].cells[c..=x].iter().any(|v| v.span != 1)
                    || rows[r].cells[c + 1..=x].iter().any(|v| !v.text.is_empty())
                {
                    return None;
                }
                rows[r].cells[c].span = x - c + 1;
                for k in c + 1..=x {
                    rows[r].cells[k].span = 0
                }
            } else {
                for row in &mut rows[r..=y] {
                    for cell in &mut row.cells[c..=x] {
                        cell.paint.apply(s, &rule.args)
                    }
                }
            }
        }
        let sizes = |k, count, default| -> Option<Vec<i32>> {
            let Some(t) = a.val(s, k) else {
                return Some(vec![default; count]);
            };
            let v = t
                .split(',')
                .map(|s| s.trim().parse::<i32>().ok())
                .collect::<Option<Vec<_>>>()?;
            (v.len() == count && v.iter().all(|x| (1..=32768).contains(x))).then_some(v)
        };
        let widths = sizes("widths", n, 80)?;
        let heights = sizes("heights", m, a.num(s, "height").unwrap_or(28))?;
        if rect[2] == 0 {
            rect[2] = widths.iter().sum()
        }
        if rect[3] == 0 {
            rect[3] = heights.iter().sum()
        }
        let widths = scaled(&widths, rect[2]);
        let heights = scaled(&heights, rect[3]);
        if widths.iter().any(|&v| v < 6) || heights.iter().any(|&v| v < 8) {
            return None;
        }
        Some(Self {
            args: a,
            cols,
            align,
            widths,
            heights,
            insert: rows[0].range.start,
            rows,
            rules,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Wire {
    pub points: [Pt; 2],
    pub names: [Option<String>; 2],
    pub heads: [String; 2],
}
#[derive(Clone, Debug)]
pub struct Figure {
    pub call: Span,
    pub body: Span,
    pub rect: Rect,
    pub args: Args,
    pub id: Option<String>,
    pub shape: String,
    pub paint: Paint,
    pub wire: Option<Wire>,
    pub table: Option<Table>,
    pub slide: usize,
}
fn valid(t: &str) -> bool {
    !t.is_empty()
        && t.len() < 96
        && t.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}
fn parse(s: &str, at: usize, slide: usize) -> Option<Figure> {
    let wire = s[at..].starts_with("\\wire(");
    let args = Args::parse(s, at + if wire { 5 } else { 6 })?;
    let mut paint = Paint {
        line: 1,
        size: 18,
        ..Default::default()
    };
    let mut rect = [0; 4];
    let mut end = args.end + 1;
    let mut body = end..end;
    let mut shape = String::new();
    let mut table = None;
    let id = args.val(s, "id").filter(|t| valid(t)).map(str::to_owned);
    let wire = if wire {
        if args.items.keys().any(|k| {
            !matches!(
                k.as_str(),
                "0" | "1" | "start" | "end" | "line" | "stroke" | "dash"
            )
        }) {
            return None;
        }
        let mut names = [None, None];
        let mut points = [(0, 0); 2];
        for k in 0..2 {
            let v = args.val(s, &k.to_string())?;
            if let Some(pt) = v.strip_prefix("pt(").and_then(|v| v.strip_suffix(')')) {
                let (x, y) = pt.split_once(',')?;
                let pair = (x.trim().parse().ok()?, y.trim().parse().ok()?);
                if !(0..=32768).contains(&pair.0) || !(0..=32768).contains(&pair.1) {
                    return None;
                }
                points[k] = pair
            } else if valid(v) {
                names[k] = Some(v.to_owned())
            } else {
                return None;
            }
        }
        paint.stroke = Some(0x173755);
        paint.line = 2;
        Some(Wire {
            points,
            names,
            heads: [
                args.val(s, "start").unwrap_or("none").into(),
                args.val(s, "end").unwrap_or("arrow").into(),
            ],
        })
    } else {
        let open = s.len() - s[end..].trim_start().len();
        if !s[open..].starts_with('{') {
            return None;
        }
        end = close(s, open)? + 1;
        body = open + 1..end - 1;
        for (i, k) in ["x", "y", "width", "height"].into_iter().enumerate() {
            rect[i] = if i > 1 && !args.items.contains_key(k) {
                0
            } else {
                args.num(s, k)?
            }
        }
        let style = args.val(s, "style");
        let molecule = style == Some("molecule");
        if let Some(role) = style.filter(|_| !molecule) {
            let (pt, rgb, bold) = match role {
                "title" => (30, 0x173755, true),
                "conclusion" => (26, 0x006666, true),
                "key" => (22, 0x006666, true),
                "heading" => (20, 0x173755, true),
                "item" => (18, 0x173755, true),
                "body" => (17, 0x232f3a, false),
                "value" => (16, 0x232f3a, false),
                "note" => (13, 0x595959, false),
                "reference" => (11, 0x595959, false),
                _ => return None,
            };
            paint.size = pt;
            paint.ink = Some(rgb);
            paint.bold = bold
        }
        shape = args
            .val(s, "shape")
            .unwrap_or(if molecule { "round" } else { "" })
            .to_string();
        if !matches!(
            shape.as_str(),
            "" | "rect" | "round" | "triangle" | "circle" | "ellipse" | "arrow"
        ) {
            return None;
        }
        if !shape.is_empty() {
            paint.stroke = Some(0x006666)
        }
        if molecule {
            paint.fill = Some(0xeaf4f3);
            paint.bold = true;
            paint.size = 20
        }
        if s[body.clone()].trim_start().starts_with("\\table(") {
            table = Some(Table::parse(s, body.clone(), &mut rect)?);
        } else {
            if rect[2] > 0
                && rect[3] > 0
                && style.is_none()
                && !args.items.contains_key("size")
                && !args.items.contains_key("bold")
                && !args.items.contains_key("color")
                && id.is_none()
                && shape.is_empty()
                && !args.items.contains_key("fill")
                && !args.items.contains_key("stroke")
            {
                return None;
            }
            if args.items.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "x" | "y"
                        | "width"
                        | "height"
                        | "wrap"
                        | "shape"
                        | "style"
                        | "id"
                        | "fill"
                        | "stroke"
                        | "line"
                        | "size"
                        | "color"
                        | "bold"
                        | "radius"
                        | "dash"
                )
            }) {
                return None;
            }
            let text = &s[body.clone()];
            let nested = text
                .split("\\size(")
                .skip(1)
                .filter_map(|v| v.split_once(')')?.0.parse::<i32>().ok())
                .max()
                .unwrap_or(0);
            let size = args
                .num(s, "size")
                .unwrap_or(paint.size)
                .max(nested)
                .clamp(6, 96);
            let mut width = 0;
            let mut rows = 1;
            let mut skip = false;
            let text = text.replace("\\newline()", "\n");
            let mut longest = 0;
            for ch in text.chars() {
                if ch == '\n' {
                    rows += 1;
                    longest = width.max(longest);
                    width = 0;
                    continue;
                }
                if ch == '\\' {
                    skip = true;
                    continue;
                }
                if skip {
                    if ch == '[' {
                        skip = false
                    }
                    continue;
                }
                if ch != ']' {
                    width += if ch.is_ascii() {
                        (size * 6 + 9) / 10
                    } else {
                        size + 1
                    }
                }
            }
            width = width.max(longest);
            if rect[2] == 0 {
                rect[2] = (width + 12).clamp(36, (720 - rect[0]).max(36))
            }
            if rect[3] == 0 {
                rows += (width - 1).max(0) / (rect[2] - 6).max(1);
                rect[3] = (rows * (size + 6) + 8).max(28)
            }
        }
        None
    };
    paint.apply(s, &args);
    if wire.is_none()
        && args
            .items
            .keys()
            .any(|k| matches!(k.as_str(), "line" | "size" | "radius") && args.num(s, k).is_none())
    {
        return None;
    }
    if rect[2] > 32768 || rect[3] > 32768 || wire.is_none() && (rect[2] < 6 || rect[3] < 8) {
        return None;
    }
    Some(Figure {
        call: at..end,
        body,
        rect,
        args,
        id,
        shape,
        paint,
        wire,
        table,
        slide,
    })
}
pub fn endpoint([x, y, w, h]: Rect, (u, v): Pt) -> Pt {
    let (a, b) = (x + w / 2, y + h / 2);
    let dx = u - a;
    let dy = v - b;
    if i64::from(dx.abs()) * i64::from(h) >= i64::from(dy.abs()) * i64::from(w) {
        (if dx >= 0 { x + w } else { x }, b)
    } else {
        (a, if dy >= 0 { y + h } else { y })
    }
}
pub fn figures(s: &str) -> Vec<Figure> {
    let mut out = vec![];
    let mut slide = 0;
    let mut end = 0;
    let mut at = 0;
    let mut code = crate::layout::CodeFence::default();
    let mut comment = false;
    for line in s.split_inclusive('\n') {
        let l = line.trim_start();
        let start = at + line.len() - l.len();
        at += line.len();
        if start < end {
            continue;
        }
        if !comment && code.skip(l) {
            continue;
        }
        if l.starts_with("/*") {
            comment = true
        }
        if comment {
            if line.contains("*/") {
                comment = false
            }
            continue;
        }
        if l.starts_with("\\slide[")
            || l.starts_with("\\slide(")
            || l.starts_with("\\frame[")
            || l.starts_with("\\frame(")
        {
            slide += 1;
            continue;
        }
        if !(l.starts_with("\\place(") || l.starts_with("\\wire(")) {
            continue;
        }
        if let Some(f) = parse(s, start, slide) {
            end = f.call.end;
            out.push(f);
            if out.len() > 4096 {
                return vec![];
            }
        }
    }
    let mut ids = BTreeMap::new();
    for f in &out {
        if let Some(id) = &f.id {
            let key = (f.slide, id.clone());
            if ids.insert(key, Some(f.rect)).is_some() {
                ids.insert((f.slide, id.clone()), None);
            }
        }
    }
    out.retain_mut(|f| {
        if let Some(w) = &mut f.wire {
            let mut boxes = [None; 2];
            let mut centers = w.points;
            for j in 0..2 {
                if let Some(id) = &w.names[j] {
                    let Some(&Some([x, y, a, b])) = ids.get(&(f.slide, id.clone())) else {
                        return false;
                    };
                    boxes[j] = Some([x, y, a, b]);
                    centers[j] = (x + a / 2, y + b / 2)
                }
            }
            for j in 0..2 {
                if let Some(r) = boxes[j] {
                    w.points[j] = endpoint(r, centers[1 - j])
                }
            }
            let [(x, y), (u, v)] = w.points;
            let a = (x.min(u) - 8).max(0);
            let b = (y.min(v) - 11).max(0);
            f.rect = [
                a,
                b,
                (x.max(u) - a + 8).max(18).min((720 - a).max(18)),
                (y.max(v) - b + 11).max(22).min((405 - b).max(22)),
            ]
        }
        true
    });
    out
}

#[derive(Default)]
pub(super) struct Map {
    copies: Vec<(Span, Span)>,
}
impl Map {
    pub fn get(&self, n: usize, back: bool) -> Option<usize> {
        if self.copies.is_empty() {
            return Some(n);
        }
        let i = self
            .copies
            .partition_point(|(a, b)| if back { a.start <= n } else { b.start <= n });
        let (a, b) = self.copies.get(i.checked_sub(1)?)?;
        let (a, b) = if back { (a, b) } else { (b, a) };
        (n <= a.end).then(|| b.start + (n - a.start))
    }
    fn copy(&mut self, buf: &mut String, s: &str, r: Span) {
        let at = buf.len();
        buf.push_str(&s[r.clone()]);
        self.copies.push((at..buf.len(), r))
    }
}
fn ink(c: u32) -> String {
    format!("ink({},{},{})", c >> 16, (c >> 8) & 255, c & 255)
}
fn pen(p: &Paint, shape: String) -> String {
    let fill = p
        .fill
        .map(|c| format!("fill=just {}, ", ink(c)))
        .unwrap_or_default();
    let line = if p.stroke.is_some() {
        p.line * 1000 / 18
    } else {
        0
    };
    format!(
        "paint(pen(width={line}, {fill}{}), {shape})",
        ink(p.stroke.unwrap_or_default())
    )
}
fn unit(n: i32) -> i32 {
    (n * 1000 + 9) / 18
}
fn drawing_parts(f: &Figure, s: &str) -> Option<(i32, i32, String)> {
    let [x, y, w, h] = f.rect;
    let (u, v) = (unit(w - 2), unit(h - 4));
    let mut paths = vec![];
    let p = &f.paint;
    if let Some(t) = &f.table {
        let mut tops = vec![];
        for (i, row) in t.rows.iter().enumerate() {
            for (j, c) in row.cells.iter().enumerate() {
                if c.span == 0 {
                    continue;
                }
                let [l, a, width, height] = t.bounds(i, j);
                let pad = (c.paint.line * 28 + 3).max(60);
                let (l, r, top, b) = (
                    unit(l).max(pad),
                    unit(l + width).min(u - pad),
                    unit(a).max(pad),
                    unit(a + height).min(v - pad),
                );
                let mut brush = c.paint.clone();
                brush.ink = None;
                if brush.fill.is_some() || brush.stroke.is_some() && brush.line > 0 {
                    paths.push(pen(&brush, format!("rect(pt({l},{top}),pt({r},{b}))")))
                }
                if brush.above {
                    brush.line = 2;
                    brush.stroke = Some(0x173755);
                    brush.fill = None;
                    tops.push(pen(&brush, format!("line(pt({l},{top}),pt({r},{top}))")))
                }
            }
        }
        paths.extend(tops)
    } else if let Some(wire) = &f.wire {
        let [a, b] = wire.points.map(|(i, j)| ((i - x) as f64, (j - y) as f64));
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let len = dx.hypot(dy).max(1.);
        let point = |t: f64, z: f64| {
            let i = ((a.0 + (dx * t - dy * z) / len) * 1000. / 18.) as i32;
            let j = ((a.1 + (dy * t + dx * z) / len) * 1000. / 18.) as i32;
            let pad = (p.line * 28 + 2).min(u / 2).min(v / 2);
            format!("pt({},{})", i.clamp(pad, u - pad), j.clamp(pad, v - pad))
        };
        let mut at = 0.;
        while at < len {
            let end = if p.dash { (at + 5.0_f64).min(len) } else { len };
            paths.push(pen(
                p,
                format!("line({},{})", point(at, 0.), point(end, 0.)),
            ));
            at = end + 3.;
        }
        for (i, head) in wire.heads.iter().enumerate() {
            let (t, k) = if i == 0 { (0., 1.) } else { (len, -1.) };
            let d = if head == "bar" {
                0.
            } else if head == "arrow" {
                k * 6f64.min(len * 0.45)
            } else {
                continue;
            };
            paths.push(pen(
                p,
                format!(
                    "polyline([{},{},{}])",
                    point(t + d, -4.),
                    point(t, 0.),
                    point(t + d, 4.)
                ),
            ))
        }
    } else {
        let k = (p.line * 28 + 2).max(4);
        let (r, b) = (u - k, v - k);
        let (a, c) = (u / 2, v / 2);
        let polygon = |pts: Vec<Pt>| {
            format!(
                "polygon([{}])",
                pts.into_iter()
                    .map(|(x, y)| format!("pt({x},{y})"))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        };
        let shape = match f.shape.as_str() {
            "circle" | "ellipse" => format!("ellipse(pt({a},{c}),{},{})", a - k, c - k),
            "triangle" => polygon(vec![(a, k), (r, b), (k, b)]),
            "arrow" => polygon(vec![
                (k, c / 2),
                (r - a / 2, c / 2),
                (r - a / 2, k),
                (r, c),
                (r - a / 2, b),
                (r - a / 2, c + c / 2),
                (k, c + c / 2),
            ]),
            "round" => {
                let radius = unit(f.args.num(s, "radius").unwrap_or(7))
                    .min((a - k).max(0))
                    .min((c - k).max(0));
                let mut list = vec![];
                for (j, (x, y)) in [
                    (r - radius, b - radius),
                    (k + radius, b - radius),
                    (k + radius, k + radius),
                    (r - radius, k + radius),
                ]
                .into_iter()
                .enumerate()
                {
                    for i in 0..=4 {
                        let t = (j * 4 + i) as f64 * std::f64::consts::PI / 8.;
                        list.push((
                            x + (radius as f64 * t.cos()) as i32,
                            y + (radius as f64 * t.sin()) as i32,
                        ))
                    }
                }
                polygon(list)
            }
            _ => format!("rect(pt({k},{k}),pt({r},{b}))"),
        };
        paths.push(pen(p, shape))
    }
    if paths.is_empty()
        || f.table.is_none() && p.fill.is_none() && (p.stroke.is_none() || p.line == 0)
    {
        return None;
    }
    Some((u, v, paths.join("; ")))
}
fn paths(f: &Figure, s: &str) -> String {
    match drawing_parts(f, s) {
        Some((u, v, parts)) => format!("\\drawing({u}, {v}, {{ {parts} }})"),
        None => "\\size(6)[　]".into(),
    }
}
pub fn wrap(p: &Paint) -> (String, String) {
    let mut open = format!("\\size({})[", p.size);
    let mut end = String::from("]");
    if let Some(c) = p.ink {
        open += &format!("\\textcolor({},{},{})[", c >> 16, (c >> 8) & 255, c & 255);
        end += "]"
    }
    if p.bold {
        open += "\\strong[";
        end += "]"
    }
    (open, end)
}
fn render(f: &Figure, s: &str, buf: &mut String, map: &mut Map) {
    let [x, y, w, h] = f.rect;
    let panel = |x, y, w, h| format!("\\place(x={x}, y={y}, width={w}, height={h}, wrap=false){{");
    let indent = s[..f.call.start].rsplit('\n').next().unwrap_or("");
    let line = format!("\n\n{indent}");
    let graphic = f.table.is_some()
        || f.wire.is_some()
        || !f.shape.is_empty()
        || f.paint.fill.is_some()
        || f.paint.stroke.is_some();
    if graphic {
        *buf += &panel(x, y, w, h);
        *buf += &paths(f, s);
        *buf += "}"
    }
    if let Some(t) = &f.table {
        let mut top = y;
        for (i, row) in t.rows.iter().enumerate() {
            let size = row.cells.iter().map(|c| c.paint.size).max().unwrap_or(16);
            let dy = ((t.heights[i] - size - 2) / 2).max(0);

            for (j, c) in row.cells.iter().enumerate() {
                if c.span == 0 {
                    continue;
                }
                let align = match t.align[j].as_str() {
                    "l" => "left",
                    "r" => "right",
                    _ => "center",
                };
                let [left, _, cw, _] = t.bounds(i, j);
                if c.text.is_empty() {
                    continue;
                }
                let pad = (if c.span > 1 { 15 } else { 5 }).min((cw - 1) / 2);
                let width = (cw - 2 * pad).max(1);
                *buf += &line;
                *buf += &panel(x + left + pad, top + dy, cw - pad, t.heights[i] - dy);
                let (a, b) = wrap(&c.paint);
                *buf += &format!("\\inline_box(width={width}.0,align=\"{align}\")[{a}");
                map.copy(buf, s, c.text.clone());
                *buf += &b;
                *buf += "]}";
            }
            top += t.heights[i];
        }
    } else if f.wire.is_none() && (!graphic || !s[f.body.clone()].trim().is_empty()) {
        let decorate = graphic && !f.shape.is_empty();
        if graphic {
            *buf += &line
        }
        let dy = if decorate {
            ((h - f.paint.size - 2) / 2).max(0)
        } else {
            0
        };
        *buf += &panel(x, y + dy, w, h - dy);
        if decorate {
            *buf += &format!("\\inline_box(width={}.0)[", w - 2)
        }
        let (open, end) = wrap(&f.paint);
        let styled = decorate
            || f.args.items.contains_key("style")
            || f.args.items.contains_key("size")
            || f.args.items.contains_key("color")
            || f.args.items.contains_key("bold");
        if styled {
            *buf += &open
        }
        if f.body.is_empty() {
            *buf += "　"
        } else {
            map.copy(buf, s, f.body.clone())
        }
        if styled {
            *buf += &end
        }
        if decorate {
            *buf += "]"
        }
        *buf += "}"
    }
}
// Article flow has no slide canvas. A contiguous set of literal placements
// occupies one paragraph drawing, with the bounding box as its local origin.
fn article_picture(group: &[Figure], s: &str, buf: &mut String, map: &mut Map) -> Option<()> {
    let x0 = group.iter().map(|f| f.rect[0]).min()?;
    let y0 = group.iter().map(|f| f.rect[1]).min()?;
    let width = group.iter().map(|f| f.rect[0] + f.rect[2]).max()? - x0;
    let height = group.iter().map(|f| f.rect[1] + f.rect[3]).max()? - y0;
    *buf += &format!("\\drawing({},{},{{ ", unit(width + 4), unit(height + 4));
    let mut first = true;
    for f in group {
        if let Some(w) = &f.wire {
            for id in w.names.iter().flatten() {
                group.iter().find(|v| v.id.as_ref() == Some(id))?;
            }
        }
        let [x, y, w, h] = f.rect;
        let mut sep = || {
            let result = if first { "" } else { "; " };
            first = false;
            result
        };
        if f.table.is_some()
            || f.wire.is_some()
            || !f.shape.is_empty()
            || f.paint.fill.is_some()
            || f.paint.stroke.is_some()
        {
            if let Some((_, _, parts)) = drawing_parts(f, s) {
                *buf += &format!(
                    "{}scope(translate({},{}),{{ {} }})",
                    sep(),
                    unit(x - x0 + 2),
                    unit(y - y0 + 2),
                    parts
                );
            }
        }
        let mut label = |r: Span, p: &Paint, [l, t, a, b]: Rect, align: &str| -> Option<()> {
            if r.is_empty() {
                return Some(());
            }
            // These labels become string literals. Never interpolate source expressions.
            if s[r.clone()]
                .chars()
                .any(|ch| ch.is_control() || matches!(ch, '\\' | '"' | '$' | '{' | '}' | '[' | ']'))
            {
                return None;
            }
            let (left, anchor) = match align {
                "l" => (5, "start"),
                "r" => (a - 5, "end"),
                _ => (a / 2, "center"),
            };
            *buf += &format!(
                "{}text_at(size={}, ink={}, align=\"{anchor}\",pt({},{}),\"",
                sep(),
                unit(p.size),
                ink(p.ink.unwrap_or(0x232f3a)),
                unit(x - x0 + l + left + 2),
                unit(y - y0 + t + b / 2 + p.size / 3 + 2)
            );
            map.copy(buf, s, r);
            *buf += "\")";
            Some(())
        };
        if let Some(t) = &f.table {
            for (i, row) in t.rows.iter().enumerate() {
                for (j, c) in row.cells.iter().enumerate() {
                    if c.span > 0 {
                        label(c.text.clone(), &c.paint, t.bounds(i, j), &t.align[j])?
                    }
                }
            }
        } else if f.wire.is_none() {
            label(f.body.clone(), &f.paint, [0, 0, w, h], "c")?
        }
    }
    if first {
        return None;
    }
    *buf += " })";
    Some(())
}

pub(super) fn expand(s: &str) -> Option<(String, Map)> {
    if !s.contains("\\wire(") && !s.contains("\\place(") {
        return None;
    }
    let all = figures(s);
    if all.is_empty() {
        return None;
    }
    let mut buf = String::new();
    let mut map = Map::default();
    let mut from = 0;
    let before = if s.starts_with("...\n") {
        ""
    } else {
        s.split_once("\n...").map(|t| t.0)?
    };
    for k in ["drawing", "print"] {
        let stmt = format!("use std::mark::{k}::*");
        if !before.lines().any(|l| l.trim() == stmt) {
            buf += &stmt;
            buf += "\n"
        }
    }
    if before
        .lines()
        .any(|line| line.trim_start().starts_with("write_japanese"))
        && all.iter().all(|v| v.slide == 0)
    {
        let mut i = 0;
        while i < all.len() {
            map.copy(&mut buf, s, from..all[i].call.start);
            let mut j = i + 1;
            while j < all.len() && s[all[j - 1].call.end..all[j].call.start].trim().is_empty() {
                j += 1
            }
            article_picture(&all[i..j], s, &mut buf, &mut map)?;
            if buf.len() > 16 * 1024 * 1024 {
                return None;
            }
            from = all[j - 1].call.end;
            i = j;
        }
        map.copy(&mut buf, s, from..s.len());
        return Some((buf, map));
    }
    for f in &all {
        map.copy(&mut buf, s, from..f.call.start);
        render(f, s, &mut buf, &mut map);
        from = f.call.end;
        if s[from..].starts_with('\n') && !s[from..].starts_with("\n\n") {
            buf.push('\n')
        }
        if buf.len() > 16 * 1024 * 1024 {
            return None;
        }
    }
    map.copy(&mut buf, s, from..s.len());
    Some((buf, map))
}
