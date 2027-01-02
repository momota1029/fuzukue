//! Source-backed object editing. Only direct calls validated against the current
//! renderer map participate. Coordinates are paper points, never device pixels.
use super::{engine::Page, mapping::original_offset, placement::target};
use std::ops::Range;
pub mod formatting;
use formatting::{Change, Content};
pub mod compact;
pub mod office;
use fuzukue_v3::math::figures::{self, Args, Figure};
pub type Span = Range<usize>;
pub type Patch = (Span, String);

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct BoxPt {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl BoxPt {
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
    pub fn encloses(self, r: Self) -> bool {
        r.x >= self.x
            && r.y >= self.y
            && r.x + r.w <= self.x + self.w
            && r.y + r.h <= self.y + self.h
    }
    pub fn rect(a: (i32, i32), b: (i32, i32)) -> Self {
        Self {
            x: a.0.min(b.0),
            y: a.1.min(b.1),
            w: (a.0 - b.0).abs(),
            h: (a.1 - b.1).abs(),
        }
    }
    pub fn edges(self, axis: usize) -> [i32; 3] {
        let (a, d) = if axis == 0 {
            (self.x, self.w)
        } else {
            (self.y, self.h)
        };
        [a, a + d / 2, a + d]
    }
    pub fn shift(self, x: i32, y: i32) -> Self {
        Self {
            x: self.x + x,
            y: self.y + y,
            ..self
        }
    }
    pub fn handles(self) -> impl Iterator<Item = (i32, i32, i32, i32)> {
        (0..9).filter(|&i| i != 4).map(move |i| {
            (
                self.edges(0)[i % 3],
                self.edges(1)[i / 3],
                (i % 3) as i32 - 1,
                (i / 3) as i32 - 1,
            )
        })
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Meta {
    id: u64,
    group: u64,
    ends: [u64; 2],
    style: u64,
    angle: u64,
    crop: u64,
    sizing: u64, // 0 legacy, 1 text, 2 width, 3 exact
    locked: u64,
}
impl Meta {
    fn read(line: &str) -> Option<Self> {
        let raw = line.trim().strip_prefix("// fz-object ")?;
        if raw.contains('=') {
            let mut m = Self::default();
            for item in raw.split_whitespace() {
                let (key, value) = item.split_once('=')?;
                let n = value.parse::<u64>().ok()?;
                match key {
                    "id" => m.id = n,
                    "group" => m.group = n,
                    "from" => m.ends[0] = n,
                    "to" => m.ends[1] = n,
                    "style" => m.style = n,
                    "angle" if n < 360 => m.angle = n,
                    "crop" if n <= 45 => m.crop = n,
                    "fit" if n <= 3 => m.sizing = n,
                    "locked" if n <= 1 => m.locked = n,
                    _ => return None,
                }
            }
            return Some(m);
        }
        let v = raw
            .split_whitespace()
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let [id, group, a, b, style, ref rest @ ..] = v[..] else {
            return None;
        };
        let (rest, sizing, locked) = match rest {
            [a, c, mode, l] if *mode <= 3 && *l <= 1 => (&rest[..2], *mode, *l),
            _ => (rest, 0, 0),
        };
        let (angle, crop) = match rest {
            [] => (0, 0),
            [a, c] if *a < 360 && *c <= 45 => (*a, *c),
            _ => return None,
        };
        Some(Self {
            id,
            group,
            ends: [a, b],
            style,
            angle,
            crop,
            sizing,
            locked,
        })
    }
    fn write(&self, nl: &str) -> String {
        if self == &Self::default() {
            return String::new();
        }
        let items = [
            ("id", self.id),
            ("group", self.group),
            ("from", self.ends[0]),
            ("to", self.ends[1]),
            ("style", self.style),
            ("angle", self.angle),
            ("crop", self.crop),
            ("fit", self.sizing),
            ("locked", self.locked),
        ];
        let opts = items
            .into_iter()
            .filter(|(_, n)| *n != 0)
            .map(|(k, n)| format!("{k}={n}"))
            .collect::<Vec<_>>()
            .join(" ");
        format!("// fz-object {opts}{nl}")
    }
}
#[derive(Clone, Debug)]
pub struct Object {
    pub fig: Option<Figure>,
    pub rect: BoxPt,
    pub call: Span,
    pub body: Span,
    full: Span,
    fields: [Span; 4],
    meta: Meta,
    pub ink: Option<BoxPt>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Connector,
    Table,
    Picture,
    Shape,
    Math,
    Text,
}

impl ObjectKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connector => tr!("deck-connector"),
            Self::Table => tr!("deck-table"),
            Self::Picture => tr!("deck-picture-format"),
            Self::Shape => tr!("deck-shape-format"),
            Self::Math => tr!("deck-math"),
            Self::Text => tr!("deck-text-format"),
        }
    }
}

impl Object {
    fn parse(s: &str, call: Span, rect: BoxPt) -> Option<Self> {
        let raw = s.get(call.clone())?;
        let (head, part) = raw.split_once('(')?;
        if !matches!(head, "\\place" | "\\overlay") {
            return None;
        }
        let (args, tail) = part.split_once(')')?;
        let inner = tail.trim_start().strip_prefix('{')?.strip_suffix('}')?;
        let body = call.end - 1 - inner.len()..call.end - 1;
        let mut fields = [None, None, None, None];
        let mut at = call.start + head.len() + 1;
        for piece in args.split(',') {
            if let Some((k, v)) = piece.split_once('=') {
                if let Some(i) = ["x", "y", "width", "height"]
                    .iter()
                    .position(|&x| x == k.trim())
                {
                    let start = at + k.len() + 1 + v.len() - v.trim_start().len();
                    let n = v.trim();
                    if n.parse::<i32>().ok() != Some([rect.x, rect.y, rect.w, rect.h][i])
                        || fields[i].is_some()
                        || !n.bytes().all(|b| b.is_ascii_digit())
                    {
                        return None;
                    }
                    fields[i] = Some(start..start + n.len());
                }
            }
            at += piece.len() + 1;
        }
        let [Some(x), Some(y), Some(w), Some(h)] = fields else {
            return None;
        };
        let mut full = call.clone();
        let mut meta = Meta::default();
        if let Some(prev) = s[..call.start]
            .trim_end_matches([' ', '\t'])
            .strip_suffix('\n')
        {
            let from = prev.rfind('\n').map_or(0, |n| n + 1);
            if let Some(m) = Meta::read(&prev[from..]) {
                full.start = from;
                meta = m;
            }
        }
        Some(Self {
            fig: None,
            rect,
            call,
            body,
            full,
            fields: [x, y, w, h],
            meta,
            ink: None,
        })
    }
    pub fn content<'a>(&self, s: &'a str) -> &'a str {
        &s[self.body.clone()]
    }
    pub fn locked(&self) -> bool {
        self.meta.locked == 1
    }
    pub fn visible(&self) -> BoxPt {
        if self.meta.sizing == 3 {
            self.rect
        } else if let Some(mut b) = self.ink {
            if self.meta.sizing == 2 {
                b.w = self.rect.w
            }
            b
        } else {
            self.rect
        }
    }
    pub fn hit(&self, x: i32, y: i32) -> bool {
        if let Some(w) = self.wire() {
            let [(a, b), (u, v)] = w.points;
            let (dx, dy) = ((u - a) as f32, (v - b) as f32);
            let (i, j) = ((x - a) as f32, (y - b) as f32);
            let t = ((i * dx + j * dy) / (dx * dx + dy * dy).max(1.)).clamp(0., 1.);
            return !self.locked() && (i - t * dx).hypot(j - t * dy) <= 6.;
        }
        !self.locked() && self.ink.unwrap_or(self.rect).contains(x, y)
    }
    pub fn sizing(&self) -> u64 {
        self.meta.sizing
    }
    pub fn kind(&self, s: &str) -> ObjectKind {
        if self.wire().is_some() {
            return ObjectKind::Connector;
        }
        if self.grid().is_some() {
            return ObjectKind::Table;
        }
        if self.fig.as_ref().is_some_and(|f| {
            !f.shape.is_empty() || f.paint.fill.is_some() || f.paint.stroke.is_some()
        }) {
            return ObjectKind::Shape;
        }
        let b = self.content(s);
        if self.meta.ends != [0, 0] || simple_arrow(b) {
            ObjectKind::Connector
        } else if b.starts_with("\\image(") {
            ObjectKind::Picture
        } else if b.starts_with("\\drawing(") {
            ObjectKind::Shape
        } else if Content::parse(s, b).cells.len() > 1 {
            ObjectKind::Table
        } else if b.trim().starts_with('$') {
            ObjectKind::Math
        } else {
            ObjectKind::Text
        }
    }
    pub fn angle(&self) -> i32 {
        self.meta.angle as i32
    }
    pub fn crop(&self) -> i32 {
        self.meta.crop as i32
    }
    pub fn rotatable(&self, s: &str) -> bool {
        self.fig.is_none()
            && !["\\link(", "\\jump(", "\\anchor(", "\\link_to("]
                .iter()
                .any(|q| self.content(s).contains(q))
            && self.meta.ends == [0, 0]
    }
    fn indent<'a>(&self, s: &'a str) -> Option<&'a str> {
        let prefix = s[..self.call.start].rsplit('\n').next()?;
        prefix.trim().is_empty().then_some(prefix)
    }
    fn rewrite(&self, s: &str, r: BoxPt, body: Option<&str>, m: &Meta) -> String {
        if let Some(f) = &self.fig {
            let mut edits = vec![];
            if let Some(v) = body {
                edits.push((self.body.clone(), v.to_string()))
            }
            if let Some(w) = &f.wire {
                for (j, (x, y)) in w.points.into_iter().enumerate() {
                    if r != self.rect {
                        let (dx, dy) = (r.x - self.rect.x, r.y - self.rect.y);
                        edits.push(
                            f.args
                                .edit(&j.to_string(), format!("pt({},{})", x + dx, y + dy)),
                        );
                    }
                }
            } else {
                for (k, (a, b)) in ["x", "y", "width", "height"]
                    .into_iter()
                    .zip(f.rect.into_iter().zip([r.x, r.y, r.w, r.h]))
                {
                    if a != b && (f.args.items.contains_key(k) || body.is_none()) {
                        edits.push(f.args.edit(k, b.to_string()))
                    }
                }
            }
            let mut raw = s[self.call.clone()].to_string();
            if let Some((range, v)) = combine(s, edits) {
                raw.replace_range(
                    range.start - self.call.start..range.end - self.call.start,
                    &v,
                )
            }
            if m == &self.meta {
                return format!("{}{raw}", &s[self.full.start..self.call.start]);
            }
            let indent = self.indent(s).unwrap_or("");
            return format!(
                "{}{}{}{}",
                if self.full.start != self.call.start {
                    indent
                } else {
                    ""
                },
                m.write(nl(s)),
                if *m == Meta::default() { "" } else { indent },
                raw
            );
        }
        let mut raw = s[self.call.clone()].to_string();
        if let Some(value) = body {
            raw.replace_range(
                self.body.start - self.call.start..self.body.end - self.call.start,
                value,
            );
        }
        let mut changes: Vec<_> = self.fields.iter().zip([r.x, r.y, r.w, r.h]).collect();
        changes.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, n) in changes {
            if s[range.clone()].parse::<i32>().ok() != Some(n) {
                raw.replace_range(
                    range.start - self.call.start..range.end - self.call.start,
                    &n.to_string(),
                );
            }
        }
        let indent = self.indent(s).unwrap_or("");
        let leading = if self.call.start > self.full.start {
            indent
        } else {
            ""
        };
        if *m == Meta::default() {
            return format!("{leading}{raw}");
        }
        format!("{leading}{}{indent}{raw}", m.write(nl(s)))
    }
}
pub fn nl(s: &str) -> &'static str {
    if s.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}
pub fn objects(p: &Page) -> Vec<Object> {
    let Some(a) = p.area.as_ref() else {
        return vec![];
    };
    if !p.features.place {
        return vec![];
    }
    let original = original_offset(&p.source);
    let mut figures = figures::figures(&p.source)
        .into_iter()
        .map(|f| (f.call.start, f))
        .collect::<std::collections::BTreeMap<_, _>>();
    a.panels
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            if f.page != p.index {
                return None;
            }
            let src = f.source.as_ref()?;
            if let Some(fig) = figures.remove(&original(src.command.start)?) {
                if fig.rect != [f.x as i32, f.y as i32, f.width as i32, f.height as i32] {
                    return None;
                }
                return Some(Object::from_figure(&p.source, fig));
            }
            if !matches!(
                src.resolve(&p.source, i, (f.x, f.y), (f.width, f.height)),
                Some(target::Hit::Move(_))
            ) {
                return None;
            }
            let mut o = Object::parse(
                &p.source,
                original(src.command.start)?..original(src.command.end)?,
                BoxPt {
                    x: f.x as _,
                    y: f.y as _,
                    w: f.width as _,
                    h: f.height as _,
                },
            )?;
            let body = o.content(&p.source);
            if !body.contains("\\image(")
                && !body.contains("\\drawing(")
                && !body.contains("\\colorbox(")
                && o.angle() == 0
                && Content::parse(&p.source, body).cells.is_empty()
            {
                let (mut right, mut bottom) = (0f32, 0f32);
                for site in p.sites.iter().filter(|a| {
                    a.range.start >= o.body.start
                        && a.range.end <= o.body.end
                        && !a.range.is_empty()
                }) {
                    right = right.max(site.right * p.width_pt);
                    bottom = bottom.max(site.bottom * p.height_pt);
                }
                let r = o.rect;
                if right > r.x as f32 && bottom > r.y as f32 {
                    o.ink = Some(BoxPt {
                        w: (right.ceil() as i32 - r.x + 3).min(r.w),
                        h: (bottom.ceil() as i32 - r.y + 2).min(r.h),
                        ..r
                    });
                }
            }
            Some(o)
        })
        .collect()
}
pub fn combine(s: &str, mut edits: Vec<Patch>) -> Option<Patch> {
    edits.retain(|(r, v)| s.get(r.clone()) != Some(v.as_str()));
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    let start = edits.first()?.0.start;
    let mut at = start;
    let mut out = String::new();
    for (r, v) in edits {
        s.get(r.clone())?;
        out.push_str(s.get(at..r.start)?);
        out.push_str(&v);
        at = r.end;
    }
    Some((start..at, out))
}
pub fn import(s: &str, library: &str) -> Option<Patch> {
    let imp = format!("use std::mark::{library}::*");
    if s.lines()
        .take_while(|l| l.trim() != "...")
        .any(|l| l.trim_start_matches('\u{feff}').trim() == imp)
    {
        return None;
    }
    let i = s.len() - s.trim_start_matches('\u{feff}').len();
    Some((i..i, imp + nl(s)))
}
pub fn bounds(all: &[Object], ids: &[usize]) -> Option<BoxPt> {
    let mut r = all.get(*ids.first()?)?.rect;
    for &i in ids {
        let b = all.get(i)?.rect;
        let (x, y) = (r.x.min(b.x), r.y.min(b.y));
        r = BoxPt {
            x,
            y,
            w: (b.x + b.w).max(r.x + r.w) - x,
            h: (b.y + b.h).max(r.y + r.h) - y,
        };
    }
    Some(r)
}
pub fn members(all: &[Object], i: usize) -> Vec<usize> {
    let g = all[i].meta.group;
    if g == 0 {
        vec![i]
    } else {
        (0..all.len()).filter(|&k| all[k].meta.group == g).collect()
    }
}
pub fn adjust(
    all: &[Object],
    ids: &[usize],
    r: BoxPt,
    delta: (i32, i32),
    handle: (i32, i32),
    paper: BoxPt,
    snap: i32,
) -> (BoxPt, [Option<i32>; 2]) {
    let mut guides = [None; 2];
    let mut out = r;
    for axis in 0..2 {
        let (d, h, a, len, max) = if axis == 0 {
            (delta.0, handle.0, r.x, r.w, paper.w)
        } else {
            (delta.1, handle.1, r.y, r.h, paper.h)
        };
        let moving = handle == (0, 0);
        if !moving && h == 0 {
            continue;
        }
        let mut shift = d;
        if snap > 0 && d != 0 {
            let mut best = snap + 1;
            for guide in std::iter::once(paper)
                .chain(
                    all.iter()
                        .enumerate()
                        .filter(|(k, _)| !ids.contains(k))
                        .map(|(_, o)| o.rect),
                )
                .flat_map(|b| b.edges(axis))
            {
                for (k, edge) in r.edges(axis).into_iter().enumerate() {
                    if !moving && k as i32 != h + 1 {
                        continue;
                    }
                    let diff = guide - edge - d;
                    if diff.abs() < best {
                        best = diff.abs();
                        shift = d + diff;
                        guides[axis] = Some(guide);
                    }
                }
            }
        }
        let min = 8.min(len);
        let (lo, hi) = if moving {
            (-a, max - a - len)
        } else if h < 0 {
            (-a, len - min)
        } else {
            (min - len, max - a - len)
        };
        let n = shift.clamp(lo, hi.max(lo));
        if shift != n {
            guides[axis] = None
        }
        let xy = a + if moving || h < 0 { n } else { 0 };
        let size = len + n * h;
        if axis == 0 {
            out.x = xy;
            out.w = size
        } else {
            out.y = xy;
            out.h = size
        }
    }
    (out, guides)
}
pub fn transform(b: BoxPt, from: BoxPt, to: BoxPt) -> BoxPt {
    let scale =
        |p: i32, len: i32, next: i32| ((p as f64 * next as f64) / len.max(1) as f64).round() as i32;
    BoxPt {
        x: to.x + scale(b.x - from.x, from.w, to.w),
        y: to.y + scale(b.y - from.y, from.h, to.h),
        w: scale(b.w, from.w, to.w).max(1),
        h: scale(b.h, from.h, to.h).max(1),
    }
}
#[derive(Clone, Copy, Debug)]
pub enum Command {
    Move(i32, i32),
    Draw(&'static str),
    Attribute(&'static str, &'static str),
    Scope(usize),
    RowHeight(i32),
    GridEdit(&'static str),
    Detach,
    Reverse,
    Format(Change),
    Fit(u64),
    Lock,
    Wire(u64),
    Select(usize),
    NewText,
    Column(i32),
    Resize(BoxPt),
    Align(usize, usize),
    Space(usize),
    Duplicate,
    Delete,
    Group(bool),
    Layer(bool),
    Rotate(i32),
    Crop(i32),
    Style(&'static str),
    Connect(u64),
    Step,
    Edit,
    Source,
    All,
    Grid,
    Snap,
}
fn new_id(s: &str) -> u64 {
    s.lines()
        .filter_map(Meta::read)
        .map(|m| m.id.max(m.group))
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}
fn simple_arrow(b: &str) -> bool {
    let mut t = b.trim();
    while let Some(a) = t.strip_prefix("\\strong[").or_else(|| {
        t.strip_prefix("\\size(")
            .and_then(|v| v.split_once(")[").map(|(_, v)| v))
    }) {
        let Some(inside) = a.strip_suffix(']') else {
            return false;
        };
        t = inside;
    }
    t == "→"
}
// An existing standalone arrow between two boxes is promoted only when
// both endpoints are unambiguous and one of them actually moves.
fn chain(all: &[Object], s: &str, i: usize) -> Option<(usize, usize)> {
    let r = all[i].rect;
    if !simple_arrow(all[i].content(s)) {
        return None;
    }
    let left = all
        .iter()
        .enumerate()
        .filter(|(_, o)| o.rect.y == r.y && (0..=6).contains(&(r.x - o.rect.x - o.rect.w)))
        .map(|(k, _)| k)
        .collect::<Vec<_>>();
    let right = all
        .iter()
        .enumerate()
        .filter(|(_, o)| o.rect.y == r.y && (0..=6).contains(&(o.rect.x - r.x - r.w)))
        .map(|(k, _)| k)
        .collect::<Vec<_>>();
    if let ([a], [b]) = (&left[..], &right[..]) {
        Some((*a, *b))
    } else {
        None
    }
}
pub fn endpoints(a: BoxPt, b: BoxPt) -> ((i32, i32), (i32, i32)) {
    let axis = |r: BoxPt| (r.x + r.w / 2, r.y + r.h / 2);
    let ((x, y), (u, v)) = (axis(a), axis(b));
    if (u - x).abs() >= ((a.w + b.w) / 2) || (v - y).abs() < (a.h + b.h) / 2 {
        if x <= u {
            ((a.x + a.w, y), (b.x, v))
        } else {
            ((a.x, y), (b.x + b.w, v))
        }
    } else if y <= v {
        ((x, a.y + a.h), (u, b.y))
    } else {
        ((x, a.y), (u, b.y + b.h))
    }
}
fn connector(a: BoxPt, b: BoxPt, style: u64, page: BoxPt) -> Option<(BoxPt, String)> {
    let ((x, y), (u, v)) = endpoints(a, b);
    let (dx, dy) = ((u - x) as f64, (v - y) as f64);
    let len = dx.hypot(dy);
    if len < 5. {
        return None;
    }
    let (dx, dy) = (dx / len, dy / len);
    let w = ((u - x).abs() + 6).max(16).min(page.w);
    let h = ((v - y).abs() + 6).max(22).min(page.h);
    let r = BoxPt {
        x: ((x + u - w) / 2).clamp(0, page.w - w),
        y: ((y + v - h) / 2).clamp(0, page.h - h),
        w,
        h,
    };
    let (width, height) = ((w - 2) as f64, (h - 4).max(12) as f64);
    let (cx, cy) = (width / 2., height / 2.);
    let steps = (len / 2. - 1.5).max(1.);
    let coord = |l: f64, off: f64| {
        let scale = 1000. / 18.;
        let x = (cx + l * dx - off * dy).clamp(1., width - 1.);
        let y = (cy + l * dy + off * dx).clamp(1., height - 1.);
        format!("pt({},{})", (x * scale) as i32, (y * scale) as i32)
    };
    let tip = coord(steps, 0.);
    let cap = (steps * 0.8).clamp(2., 5.);
    let mut paths = Vec::new();
    if style == 3 {
        let mut t = -steps;
        while t < steps {
            paths.push(format!(
                "draw(line({},{}))",
                coord(t, 0.),
                coord((t + 4.).min(steps), 0.)
            ));
            t += 7.;
        }
    } else {
        paths.push(format!("draw(line({},{}))", coord(-steps, 0.), tip));
    }
    let end = if style == 2 { steps } else { steps - cap };
    paths.push(format!(
        "draw(polyline([{},{},{}]))",
        coord(end, -3.),
        tip,
        coord(end, 3.)
    ));
    let body = format!(
        "\\drawing({}, {}, {{ {} }})",
        (width * 1000. / 18.) as i32,
        (height * 1000. / 18.) as i32,
        paths.join("; ")
    );
    Some((r, body))
}
pub fn balanced(t: &str) -> bool {
    let mut depth = Vec::new();
    for c in t.chars() {
        match c {
            '[' => depth.push(']'),
            '{' => depth.push('}'),
            ']' | '}' if depth.pop() != Some(c) => return false,
            _ => {}
        }
    }
    depth.is_empty()
}
pub fn links(all: &[Object], s: &str, i: usize) -> Option<(usize, usize)> {
    if let Some(w) = all[i].wire() {
        let [a, b] = w.names.each_ref().map(|v| {
            v.as_ref()
                .and_then(|n| all.iter().position(|x| x.name() == Some(n.as_str())))
        });
        return Some((a?, b?));
    }
    let m = &all[i].meta;
    if m.ends == [0, 0] {
        return chain(all, s, i);
    }
    let locate = |id| {
        let mut it = all
            .iter()
            .enumerate()
            .filter(|(_, o)| o.meta.id == id && id != 0);
        let n = it.next()?.0;
        it.next().is_none().then_some(n)
    };
    Some((locate(m.ends[0])?, locate(m.ends[1])?))
}
pub fn plan(s: &str, all: &[Object], ids: &[usize], page: BoxPt, cmd: Command) -> Option<Patch> {
    plan_text(s, all, ids, page, cmd, None, None)
}
pub fn plan_text(
    s: &str,
    all: &[Object],
    ids: &[usize],
    page: BoxPt,
    cmd: Command,
    part: Option<Span>,
    new_body: Option<&str>,
) -> Option<Patch> {
    use Command::*;
    if !matches!(cmd, Lock) && ids.iter().any(|&i| all.get(i).is_none_or(|o| o.locked())) {
        return None;
    }
    let area = bounds(all, ids)?;
    if matches!(
        cmd,
        Connect(_) | Detach | Reverse | Attribute(_, _) | Wire(_)
    ) {
        if let Some(edit) = compact::action(s, all, ids, cmd) {
            return Some(edit);
        }
        if ids.iter().any(|&i| all[i].wire().is_some()) {
            return None;
        }
    }
    if matches!(cmd, Format(_) | Style(_))
        && ids
            .iter()
            .any(|&i| all[i].grid().is_some() || all[i].wire().is_some())
    {
        return None;
    }
    if matches!(cmd, Duplicate) && ids.iter().any(|&i| all[i].fig.is_some()) {
        return compact::duplicate(s, all, ids, page);
    }
    let mut rects = all.iter().map(|o| o.rect).collect::<Vec<_>>();
    let mut meta = all.iter().map(|o| o.meta.clone()).collect::<Vec<_>>();
    let mut bodies = vec![None; all.len()];
    let mut changes = vec![];
    let n = nl(s);
    let mut next = new_id(s);
    let mut unique = || {
        let v = next;
        next = next.saturating_add(1);
        v
    };
    let mut connect = None;
    match cmd {
        Move(dx, dy) | Resize(BoxPt { x: dx, y: dy, .. }) => {
            let dest = if let Resize(r) = cmd {
                r
            } else {
                adjust(all, ids, area, (dx, dy), (0, 0), page, 0).0
            };
            if !page.encloses(dest) {
                return None;
            }
            for &i in ids {
                rects[i] = transform(rects[i], area, dest);
                if all[i].ink.is_some() && (dest.w != area.w || dest.h != area.h) {
                    meta[i].sizing = if dest.h == area.h { 2 } else { 3 };
                    if meta[i].sizing == 2 {
                        let parsed = Content::parse(s, all[i].content(s));
                        rects[i] = formatting::fit(&parsed, rects[i], page, true)?;
                    }
                }
            }
        }
        Align(axis, k) => {
            let to = if ids.len() == 1 { page } else { area }.edges(axis)[k];
            for &i in ids {
                let d = to - rects[i].edges(axis)[k];
                if axis == 0 {
                    rects[i].x += d
                } else {
                    rects[i].y += d
                }
            }
        }
        Space(axis) => {
            if ids.len() < 3 {
                return None;
            }
            let mut order = ids.to_vec();
            order.sort_by_key(|&i| rects[i].edges(axis)[0]);
            let span = |r: BoxPt| if axis == 0 { r.w } else { r.h };
            let space = span(area) - order.iter().map(|&i| span(rects[i])).sum::<i32>();
            if space < 0 {
                return None;
            }
            let mut at = area.edges(axis)[0];
            for (j, i) in order.into_iter().enumerate() {
                let pos = at + (space as f64 * j as f64 / (ids.len() - 1) as f64).round() as i32;
                if axis == 0 {
                    rects[i].x = pos
                } else {
                    rects[i].y = pos
                }
                at += span(rects[i]);
            }
        }
        Duplicate => {
            let offset = |pos, len, max| {
                if pos + len + 12 <= max {
                    12
                } else if pos >= 12 {
                    -12
                } else {
                    0
                }
            };
            let (dx, dy) = (
                offset(area.x, area.w, page.w),
                offset(area.y, area.h, page.h),
            );
            let mut out = String::new();
            let group = if ids.len() > 1 { unique() } else { 0 };
            let at = ids.iter().map(|&i| all[i].call.end).max()?;
            let mut copies = vec![Meta::default(); all.len()];
            let mut order = ids.to_vec();
            order.sort_by_key(|&i| all[i].call.start);
            for &i in &order {
                let m = &all[i].meta;
                copies[i] = Meta {
                    group,
                    crop: m.crop,
                    sizing: m.sizing,
                    angle: m.angle,
                    ..Default::default()
                };
                if m.id != 0 {
                    copies[i].id = unique()
                }
            }
            for &i in &order {
                let o = &all[i];
                if o.meta.ends != [0, 0] {
                    if let Some((a, b)) =
                        links(all, s, i).filter(|(a, b)| ids.contains(a) && ids.contains(b))
                    {
                        copies[i].ends = [copies[a].id, copies[b].id];
                        copies[i].style = o.meta.style;
                    }
                }
                if o.content(s).contains("\\anchor(") || o.content(s).contains("\\slide_label(") {
                    return None;
                }
                let b = o.rewrite(s, o.rect.shift(dx, dy), None, &copies[i]);
                let margin = if o.full.start == o.call.start {
                    o.indent(s).unwrap_or("")
                } else {
                    ""
                };
                out += &format!("{n}{n}{margin}{b}");
            }
            return Some((at..at, out));
        }
        Delete => {
            for (i, o) in all.iter().enumerate() {
                if ids.contains(&i)
                    || o.wire().is_some_and(|w| {
                        w.names
                            .iter()
                            .flatten()
                            .any(|n| ids.iter().any(|&j| all[j].name() == Some(n.as_str())))
                    })
                    || links(all, s, i).is_some_and(|(a, b)| ids.contains(&a) || ids.contains(&b))
                {
                    if o.content(s).contains("\\anchor(") || o.content(s).contains("\\slide_label(")
                    {
                        return None;
                    }
                    changes.push((o.full.clone(), String::new()));
                }
            }
            return combine(s, changes);
        }
        Group(enable) => {
            let g = if enable { unique() } else { 0 };
            for &i in ids {
                if all[i].indent(s).is_none() {
                    return None;
                }
                meta[i].group = g;
            }
        }
        Layer(front) => {
            let mut order: Vec<_> = (0..all.len()).collect();
            order.sort_by_key(|&i| ids.contains(&i) == front);
            for (a, j) in all.iter().zip(order) {
                let b = &all[j];
                if s[a.full.start.min(b.full.start)..a.full.end.max(b.full.end)]
                    .contains("\\pause()")
                {
                    return None;
                }
                changes.push((a.full.clone(), s[b.full.clone()].to_string()));
            }
            return combine(s, changes);
        }
        Rotate(d) | Crop(d) => {
            for &i in ids {
                if all[i].indent(s).is_none() {
                    return None;
                }
                if matches!(cmd, Crop(_)) {
                    if !all[i].content(s).starts_with("\\image(") {
                        return None;
                    }
                    meta[i].crop = (all[i].crop() + d).clamp(0, 45) as u64;
                } else {
                    if !all[i].rotatable(s) {
                        return None;
                    }
                    meta[i].angle = (all[i].angle() + d).rem_euclid(360) as u64;
                }
            }
        }
        Lock => {
            for &i in ids {
                all[i].indent(s)?;
                meta[i].locked = 1 - meta[i].locked
            }
        }
        Wire(kind) => {
            for &i in ids {
                links(all, s, i)?;
                meta[i].style = kind
            }
        }
        Fit(mode) => {
            for &i in ids {
                if let Some(ink) = all[i].ink {
                    all[i].indent(s)?;
                    meta[i].sizing = mode;
                    if mode == 1 {
                        rects[i] = ink
                    }
                    if mode == 2 {
                        rects[i].h = ink.h
                    }
                }
            }
        }
        Style(_) | Format(_) => {
            if new_body.is_none() {
                changes.extend(import(s, "print"))
            }
            for &i in ids {
                let o = &all[i];
                let raw = o.content(s);
                let op = match cmd {
                    Style(k) => Change::Toggle(k),
                    Format(v) => v,
                    _ => unreachable!(),
                };
                let value = if let Some(v) = new_body {
                    v.to_owned()
                } else {
                    formatting::change(s, raw, part.clone(), op, o.rect.w)?
                };
                let parsed = Content::parse(s, &value);
                if o.ink.is_some()
                    && meta[i].sizing != 3
                    && parsed.cells.is_empty()
                    && !parsed.unknown
                {
                    let prev = Content::parse(s, raw);
                    let (pw, ph) = prev.lines();
                    let (nw, nh) = parsed.lines();
                    if meta[i].sizing != 0 || nw > pw + 0.1 || nh > ph {
                        let fixed = meta[i].sizing == 2;
                        let mut size = formatting::fit(&parsed, o.rect, page, fixed)?;
                        if meta[i].sizing == 0 && !fixed {
                            size.w = size.w.max(o.rect.w);
                            size.h = size.h.max(o.rect.h);
                        }
                        rects[i] = size;
                    }
                }
                bodies[i] = Some(value);
            }
        }
        Connect(kind) if ids.len() == 2 => connect = Some((ids[0], ids[1], kind)),
        Step => {
            let at = ids.iter().map(|&i| all[i].full.start).min()?;
            let earlier = &s[..at];
            if let Some(p) = earlier.trim_end().strip_suffix("\\pause()") {
                return Some((p.len()..at, String::new()));
            }
            let prev = all
                .iter()
                .filter(|o| o.call.end <= at)
                .map(|o| o.call.end)
                .max()?;
            if s[prev..at].contains("\\pause()") {
                return None;
            }
            let indent = if earlier.ends_with('\n') {
                ""
            } else {
                earlier
                    .rsplit('\n')
                    .next()
                    .filter(|l| l.trim().is_empty())
                    .unwrap_or("")
            };
            let prefix = if earlier.ends_with('\n') {
                crate::indent::slide(s, at).map_or("", |(_, m)| m)
            } else {
                ""
            };
            return Some((at..at, format!("{prefix}\\pause(){n}{n}{indent}")));
        }
        _ => return None,
    }
    for &i in ids {
        let r = rects[i];
        let raw = all[i].content(s);
        if (all[i].rect.w != r.w || all[i].rect.h != r.h)
            && raw.starts_with("\\drawing(")
            && all[i].meta.ends == [0, 0]
        {
            bodies[i] =
                crate::view::fit_shape(raw, r.w, r.h, if page.w == 720 { 18. } else { 10. }, n);
        }
    }
    let mut draw = false;
    let mut wires = vec![];
    for i in 0..all.len() {
        if let Some(w) = all[i].wire() {
            if ids.contains(&i) && ids.len() > 1 {
                let o = &all[i];
                let mut patches = Vec::new();
                for (j, (x, y)) in w.points.into_iter().enumerate() {
                    if w.names[j]
                        .as_ref()
                        .is_some_and(|n| ids.iter().any(|&k| all[k].name() == Some(n.as_str())))
                    {
                        continue;
                    }
                    patches.push(o.fig.as_ref()?.args.edit(
                        &j.to_string(),
                        format!(
                            "pt({},{})",
                            x + rects[i].x - o.rect.x,
                            y + rects[i].y - o.rect.y
                        ),
                    ))
                }
                if rects[i] != o.rect {
                    changes.extend(patches);
                    rects[i] = o.rect
                }
            }
            continue;
        }
        if let Some((a, b)) = links(all, s, i) {
            if rects[a] != all[a].rect
                || rects[b] != all[b].rect
                || matches!(cmd, Wire(_)) && ids.contains(&i)
            {
                wires.push((Some(i), a, b, meta[i].style.max(1)))
            }
        }
    }
    if let Some((a, b, style)) = connect {
        wires.push((None, a, b, style))
    }
    for (wire, a, b, kind) in wires {
        let edge = |i: usize| {
            let to = rects[i];
            if to.w == all[i].rect.w && to.h == all[i].rect.h {
                BoxPt {
                    x: to.x,
                    y: to.y,
                    ..all[i].visible()
                }
            } else {
                to
            }
        };
        let Some((r, body)) = connector(edge(a), edge(b), kind, page) else {
            continue;
        };
        if [a, b]
            .iter()
            .chain(wire.iter())
            .any(|&i| all[i].indent(s).is_none())
        {
            continue;
        }
        for i in [a, b] {
            if meta[i].id == 0 {
                meta[i].id = unique()
            }
        }
        let ends = [meta[a].id, meta[b].id];
        if let Some(i) = wire {
            meta[i].ends = ends;
            meta[i].style = kind;
            rects[i] = r;
            bodies[i] = Some(body);
        } else {
            let at = all[a].call.end.max(all[b].call.end);
            let tag = Meta {
                ends,
                style: kind,
                ..Default::default()
            }
            .write(n);
            let indent = all[a].indent(s).unwrap_or("");
            let name = if s[all[a].call.clone()].starts_with("\\overlay") {
                "overlay"
            } else {
                "place"
            };
            changes.push((
                at..at,
                format!(
                    "{n}{n}{indent}{tag}{indent}\\{name}(x={}, y={}, width={}, height={}, wrap=false){{{body}}}",
                    r.x, r.y, r.w, r.h
                ),
            ));
        }
        draw = true;
    }
    if draw {
        changes.extend(import(s, "drawing"))
    }
    for (i, o) in all.iter().enumerate() {
        if o.rect != rects[i] || bodies[i].is_some() || meta[i] != o.meta {
            let new = o.rewrite(s, rects[i], bodies[i].as_deref(), &meta[i]);
            changes.push((o.full.clone(), new));
        }
    }
    combine(s, changes)
}

// Direct braced and indented slides. The compositor provides the end of
// each logical slide, including every pause. Never guess at generated frames.
#[derive(Clone, Debug)]
pub struct Slide {
    pub range: Span,
    pub title: Span,
    pub notes: Option<Span>,
    pub end: usize,
    pub first: usize,
    pub last: usize,
}
pub fn deck(p: &Page) -> Option<Vec<Slide>> {
    let mut lower = 0;
    let s = p.source.as_ref();
    let mut out = vec![];
    for r in p.slide_ranges() {
        let end = p.at_step(r.end - 1)?;
        let prefix = &s[lower..end];
        let i = prefix
            .rmatch_indices("\n\\slide[")
            .chain(prefix.rmatch_indices("\n\\frame["))
            .map(|(i, _)| lower + i + 1)
            .max()?;
        let a = i + 7;
        let b = matching(s, a - 1, '[', ']')?;
        let start = b + 1 + s[b + 1..].len() - s[b + 1..].trim_start().len();
        let after = if s[start..].starts_with(':') {
            crate::indent::slide(s, end)?;
            end
        } else {
            if matching(s, start, '{', '}')? != end {
                return None;
            }
            end + 1
        };
        let prev = s[..i].trim_end();
        let comment = prev.rfind('\n').map_or(0, |v| v + 1);
        let from = if prev[comment..].starts_with("// slide: ") {
            comment
        } else {
            i
        };
        let notes = if let Some(k) = s[start..end].rfind("\\speaker_notes{") {
            let n = start + k + "\\speaker_notes".len();
            let stop = matching(s, n, '{', '}')?;
            if stop >= end {
                return None;
            }
            Some(n + 1..stop)
        } else {
            None
        };
        out.push(Slide {
            range: from..after,
            title: a..b,
            notes,
            end,
            first: r.start,
            last: r.end - 1,
        });
        lower = after;
    }
    Some(out)
}
pub fn matching(s: &str, at: usize, open: char, close: char) -> Option<usize> {
    if !s.get(at..)?.starts_with(open) {
        return None;
    }
    let mut depth = 0;
    for (n, c) in s[at..].char_indices() {
        if c == open {
            depth += 1
        }
        if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(at + n);
            }
        }
    }
    None
}
pub fn duplicate_slide(s: &str, slide: &Slide) -> Option<Patch> {
    let mut body = s[slide.range.clone()].to_owned();
    let mut extra = 1;
    while s.contains(&format!("-copy{extra}")) {
        extra += 1
    }
    for marker in ["\\anchor(\"", "\\slide_label(\""] {
        let original = body.clone();
        for next in original.split(marker).skip(1) {
            let (label, _) = next.split_once("\")")?;
            for command in [marker, "\\jump(\"", "\\link_to(\""] {
                let prefix = format!("{command}{label}");
                body = body.replace(&format!("{prefix}\")"), &format!("{prefix}-copy{extra}\")"));
            }
        }
    }
    if body.starts_with("// slide: ") {
        let end = body.find(['\r', '\n'])?;
        body.insert_str(end, &format!("-copy{extra}"));
    }
    let n = nl(s);
    Some((slide.range.end..slide.range.end, format!("{n}{n}{body}")))
}
pub fn reorder(s: &str, slides: &[Slide], indices: &[usize], dest: usize) -> Option<Patch> {
    if dest > slides.len() || indices.is_empty() {
        return None;
    }
    let mut list = Vec::new();
    for i in 0..=slides.len() {
        if i == dest {
            list.extend((0..slides.len()).filter(|k| indices.contains(k)))
        }
        if i < slides.len() && !indices.contains(&i) {
            list.push(i)
        }
    }
    combine(
        s,
        slides
            .iter()
            .zip(list)
            .map(|(o, k)| (o.range.clone(), s[slides[k].range.clone()].to_string()))
            .collect(),
    )
}

pub(super) struct Effect {
    pub page: usize,
    pub rect: BoxPt,
    pub angle: f32,
    pub crop: f32,
}
// Non-destructive visual properties shared by editor, miniatures and presenter.
// Source coordinates and the raster cache stay in the compositor's coordinate system.
pub(super) fn effects(s: &str, book: &super::canvas::Book) -> Vec<Effect> {
    if !s.contains("// fz-object ") {
        return vec![];
    }
    let Some(area) = book.area.as_ref() else {
        return vec![];
    };
    let offset = original_offset(s);
    area.panels
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let call = &p.source.as_ref()?.command;
            let rect = BoxPt {
                x: p.x as _,
                y: p.y as _,
                w: p.width as _,
                h: p.height as _,
            };
            let o = Object::parse(s, offset(call.start)?..offset(call.end)?, rect)?;
            if o.angle() == 0 && o.crop() == 0 {
                return None;
            }
            let image = o.content(s).starts_with("\\image(");
            let overlap = area.panels.iter().enumerate().any(|(j, b)| {
                j != i
                    && b.page == p.page
                    && b.x < p.x.saturating_add(p.width)
                    && b.y < p.y.saturating_add(p.height)
                    && p.x < b.x.saturating_add(b.width)
                    && p.y < b.y.saturating_add(b.height)
            });
            if overlap || !o.rotatable(s) {
                return None;
            }
            Some(Effect {
                page: p.page,
                rect,
                angle: o.angle() as f32,
                crop: if image { o.crop() as f32 / 100. } else { 0. },
            })
        })
        .collect()
}

// A slide can refer to a whole range of ordinary manuscript paragraphs.
// Delimiters are comments. Build the presentation in memory from the
// current source every time. No second editable copy and no private notes.
pub fn paragraph_group(s: &str, r: Span) -> Option<Span> {
    if s.get(r.clone()).is_none() {
        return None;
    }
    let sep = nl(s).repeat(2);
    let from = s[..r.start].rfind(&sep)? + sep.len();
    let to = s[r.end..]
        .find(&sep)
        .map_or_else(|| s.trim_end().len(), |n| r.end + n);
    let body = s.get(from..to)?;
    if body.trim().is_empty()
        || !balanced(body)
        || body.lines().any(|l| {
            l.trim_start().starts_with(['#', '='])
                || l.contains("// fz-")
                || l.contains("\\speaker_notes")
        })
        || !s[..from].lines().any(|l| l.trim() == "...")
        || s[..from].matches("// fz-slide: ").count() != s[..from].matches("// fz-end").count()
    {
        return None;
    }
    Some(from..to)
}
pub fn linked_deck(s: &str) -> Option<String> {
    let mut out=String::from("use std::mark::format::*\nuse std::mark::typeset::*\nuse std::mark::slides::*\nuse std::mark::print::*\n");
    let mut body = String::new();
    let mut inside = false;
    let mut started = false;
    for line in s.lines() {
        if !started {
            started = line.trim() == "...";
            continue;
        }
        if let Some(title) = line.strip_prefix("// fz-slide: ") {
            if inside || title.contains(['[', ']', '\\']) {
                return None;
            }
            body += &format!("\\slide[{title}]{{\n");
            inside = true
        } else if line == "// fz-end" {
            if !inside {
                return None;
            }
            body += "}\n\n";
            inside = false
        } else if inside && !line.trim_start().starts_with("//") {
            if line.contains("\\speaker_notes") {
                return None;
            }
            body += line;
            body += "\n"
        }
    }
    if inside || body.is_empty() {
        return None;
    }
    if body.contains("\\drawing(") {
        out += "use std::mark::drawing::*\n"
    }
    if body.contains("\\table(") || body.contains("\\tabular(") {
        out += "use std::mark::table::*\n"
    }
    out += "\nwrite_presentation manuscript::get()\n\n...\n\n";
    Some(out + &body)
}

// A pasted grid uses standard Yumark inline boxes, so the compositor maps
// each cell independently and the entire grid remains editable as text.
pub fn table(s: &str, at: usize, size: (f32, f32), frames: bool, tsv: &str) -> Option<Patch> {
    let rows = tsv
        .lines()
        .map(|v| v.split('\t').map(str::trim).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let cols = rows.first()?.len();
    let (w, h) = (size.0 as i32, size.1 as i32);
    let row_h = 26;
    if cols < 1
        || cols > 12
        || rows.len() as i32 > (h - 76) / row_h
        || rows.iter().any(|row| row.len() != cols)
    {
        return None;
    }
    let cell = ((w - 68) / cols as i32).min(164);
    if cell < 40 {
        return None;
    }
    let width = cell * cols as i32 + 4;
    let x = (w - width) / 2;
    let y = ((h - rows.len() as i32 * row_h) / 2).max(54);
    let name = if frames { "overlay" } else { "place" };
    if !frames && s.contains("write_presentation") {
        if rows
            .iter()
            .flatten()
            .any(|t| t.contains(['&', '\\', '[', ']', '{', '}', '$', '\r']) || t.contains("//"))
        {
            return None;
        }
        let n = nl(s);
        let sp = crate::indent::panel(s, at, n);
        let pad = sp.indent;
        let mut code=format!("{}\\place(x={x}, y={y}, width={width}){{{n}{pad}  \\table(height=26, size=15)[{}]{{{n}",sp.before,vec!["c";cols].join(","));
        for row in rows {
            code += &format!("{pad}    \\row[{}]{n}", row.join(" & "))
        }
        code += &format!("{pad}  }}{n}{pad}}}{}", sp.after);
        return Some((at..at, code));
    }
    let gid = new_id(s);
    let n = nl(s);
    let spacing = crate::indent::panel(s, at, n);
    let indent = spacing.indent;
    let mut value = spacing.before;
    for (i, row) in rows.iter().enumerate() {
        let mut body = String::new();
        for &text in row {
            // Treat pasted spreadsheet data as literal text, never as markup.
            if text.contains(['\\', '[', ']', '{', '}', '$', '\r']) || text.contains("//") {
                return None;
            }
            let v = if text.is_empty() { "—" } else { text };
            body += &format!("\\inline_box(width={cell}.0)[{v}]")
        }
        let tag = Meta {
            group: gid,
            ..Default::default()
        }
        .write(n);
        let top = y + i as i32 * row_h;
        if i > 0 {
            value += &format!("{n}{n}{indent}")
        }
        value+=&format!("{tag}{indent}\\{name}(x={x}, y={top}, width={width}, height={row_h}, wrap=false){{\\size(15)[{body}]}}");
    }
    value += &spacing.after;
    let mut edits = vec![(at..at, value)];
    edits.extend(import(s, "print"));
    combine(s, edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PAPER: BoxPt = BoxPt {
        x: 0,
        y: 0,
        w: 720,
        h: 405,
    };
    const R: BoxPt = BoxPt {
        x: 10,
        y: 22,
        w: 80,
        h: 20,
    };
    const CALL: &str = r"\place(width=80, x=10, y=22, height=20, wrap=false){\strong[分子α]}";
    fn apply(s: &str, (r, v): Patch) -> String {
        let mut s = s.to_owned();
        s.replace_range(r, &v);
        s
    }
    fn literal(s: &str, r: BoxPt) -> Object {
        Object::parse(s, s.find("\\place").unwrap()..s.len(), r).unwrap()
    }
    #[test]
    fn validates_literal_coordinates_and_preserves_the_body() {
        let s = format!("はじめ\r\n{CALL}");
        assert!(Object::parse(&s, s.find("\\place").unwrap()..s.len(), R.shift(1, 0)).is_none());
        let a = literal(&s, R);
        let out = apply(
            &s,
            plan(&s, &[a], &[0], PAPER, Command::Move(18, 0)).unwrap(),
        );
        assert_eq!(out, s.replace("x=10", "x=28"));
        assert!(combine(&s, vec![(1..3, "?".into())]).is_none());
        assert!(combine(&s, vec![(0..6, "a".into()), (3..9, "b".into())]).is_none());
    }
    #[test]
    fn group_and_ungroup_preserve_indentation_and_windows_lines() {
        let s = format!("前\r\n   {CALL}");
        let a = literal(&s, R);
        let tagged = apply(
            &s,
            plan(&s, &[a], &[0], PAPER, Command::Group(true)).unwrap(),
        );
        assert!(!tagged.replace("\r\n", "").contains('\n'));
        let b = literal(&tagged, R);
        assert_ne!(b.meta.group, 0);
        assert_eq!(
            apply(
                &tagged,
                plan(&tagged, &[b], &[0], PAPER, Command::Group(false)).unwrap()
            ),
            s
        );
    }
    #[test]
    fn snaps_to_center_clamps_and_resizes() {
        let (r, g) = adjust(&[], &[], R, (308, 0), (0, 0), PAPER, 3);
        assert_eq!(r.x, 320);
        assert_eq!(g, [Some(360), None]);
        assert_eq!(
            adjust(&[], &[], R, (-99, 800), (0, 0), PAPER, 0).0,
            R.shift(-10, 363)
        );
        let (a, _) = adjust(&[], &[], R, (700, -40), (1, 1), PAPER, 0);
        assert_eq!((a.w, a.h), (710, 8));
        assert_eq!(R.handles().count(), 8);
    }
    #[test]
    fn grid_has_separate_cells_and_rejects_ragged_or_executable_input() {
        let s = "...\n\n";
        let make = |v| table(s, s.len(), (720., 405.), false, v);
        assert!(make("A\tB\nC").is_none());
        assert!(make(r"\pause()").is_none());
        let result = apply(s, make("A\tB\nC\t").unwrap());
        assert_eq!(result.matches(r"\place(").count(), 2);
        assert_eq!(result.matches(r"\inline_box(").count(), 4);
        assert_eq!(result.matches("// fz-object ").count(), 2);
        assert!(result.contains("[—]"));
    }
    #[test]
    fn linked_slides_are_derived_again_and_exclude_other_paragraphs() {
        let s = "...\n\n# 見出し\n\n// fz-slide: 要点\n一行目\n// fz-end\n\n他の文\n";
        assert!(paragraph_group(s, 6..6).is_none());
        let i = s.find("一行目").unwrap();
        assert!(paragraph_group(s, i..i).is_none());
        let r = linked_deck(&s.replace("一行目", "更新")).unwrap();
        assert!(r.contains("更新") && !r.contains("他の文"));
        assert!(linked_deck(&s.replace("一行目", r"\speaker_notes{メモ}")).is_none());
        assert!(linked_deck(&s.replace("// fz-end", "")).is_none());
    }
    #[test]
    fn duplicate_updates_internal_anchors_without_redirecting_external_links() {
        let s = r#"\slide[表]{\slide_label("a") \jump("a")[自分] \jump("b")[別]}"#;
        let slide = Slide {
            range: 0..s.len(),
            title: 7..10,
            notes: None,
            end: s.len() - 1,
            first: 0,
            last: 0,
        };
        let (_, copy) = duplicate_slide(s, &slide).unwrap();
        assert_eq!(copy.matches("a-copy1").count(), 2);
        assert!(copy.contains(r#"\jump("b")"#));
    }
}
